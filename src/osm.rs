use std::collections::HashMap;
use std::time::Duration;

use log::{debug, warn};
use serde::Deserialize;

use crate::math::Vec3;
use crate::roadgraph::{self, RoadGraph};
use crate::world::{Building, Material, Road, StreetLamp};

/// Same fallback list `overpass.js` ships (see CLAUDE.md "Key source files"),
/// minus its localStorage-backed health tracking, a one-shot startup fetch
/// doesn't need to remember which mirror was slow across a reload.
const ENDPOINTS: &[&str] = &[
    "https://overpass-api.de/api/interpreter",
    "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
    "https://overpass.osm.jp/api/interpreter",
    "https://overpass.private.coffee/api/interpreter",
    "https://overpass.kumi.systems/api/interpreter",
];

const USER_AGENT: &str = concat!("terminal-vertex-city/", env!("CARGO_PKG_VERSION"), " (+https://github.com/theasciiverse/terminal-vertex-city)");

/// [south, west, north, east], same as upstream's `bbox` convention.
pub type Bbox = [f64; 4];

/// "Demo City (offline)" from `overpass.js` PRESETS, Midtown South
/// Manhattan, NYC: spans roughly the Flatiron District (SW corner, E 21st
/// St) up through NoMad and Koreatown to Murray Hill and Tudor City (NE
/// corner, E 43rd St). Confirmed against Nominatim reverse geocoding
/// (2026-09-17), not assumed from the bbox's rough numbers. Kept identical to
/// upstream's own demo box rather than picking a new one, so this is a
/// known-good, previously-exercised query shape.
pub const DEMO_BBOX: Bbox = [40.7400, -73.9900, 40.7520, -73.9750];

/// Named presets, same bboxes `overpass.js::PRESETS` ships (its own `demo`
/// entry is `DEMO_BBOX` above). ~1.2km a side, small enough for Overpass to
/// answer in a few seconds, big enough to walk around in.
const PRESETS: &[(&str, Bbox)] = &[
    ("manhattan", [40.7466, -73.9900, 40.7576, -73.9750]),
    ("tokyo", [35.6870, 139.6970, 35.6980, 139.7120]),
    ("london", [51.5100, -0.0920, 51.5210, -0.0760]),
    ("paris", [48.8580, 2.3300, 48.8690, 2.3460]),
    ("demo", DEMO_BBOX),
];

/// What to load, resolved from a CLI argument. `Procedural` is an explicit
/// choice (skip Overpass entirely, matching upstream's "Procedural City"
/// picker option), distinct from a fetch that was attempted and fell back.
pub enum CitySelection {
    Procedural,
    Bbox(Bbox, String),
}

/// Same span logic as `overpass.js::boxAround`/`DEFAULT_SPAN_DEG`: a box
/// built around a point, kept roughly square on the ground (not in degrees)
/// by widening the longitude half-span as latitude approaches the poles.
fn box_around(lat: f64, lon: f64) -> Bbox {
    const SPAN_DEG: f64 = 0.011;
    let half = SPAN_DEG / 2.0;
    let lon_half = half / (lat.to_radians().cos()).max(0.2);
    [lat - half, lon - lon_half, lat + half, lon + lon_half]
}

fn valid_bbox([s, w, n, e]: Bbox) -> bool {
    s.abs() <= 90.0 && n.abs() <= 90.0 && w.abs() <= 180.0 && e.abs() <= 180.0 && n > s && e > w
}

/// Resolve a `--city` CLI argument (a preset name, "lat,lon", or an explicit
/// "s,w,n,e" bbox) into what to load. `None` (no argument given) resolves to
/// `DEMO_BBOX`, the existing default, running with no arguments keeps
/// behaving exactly as before this feature existed.
pub fn resolve_city(arg: Option<&str>) -> CitySelection {
    let Some(arg) = arg else {
        return CitySelection::Bbox(DEMO_BBOX, "Midtown South Manhattan (default)".to_string());
    };
    let trimmed = arg.trim();

    if trimmed.eq_ignore_ascii_case("procedural") {
        return CitySelection::Procedural;
    }
    for &(name, bbox) in PRESETS {
        if trimmed.eq_ignore_ascii_case(name) {
            return CitySelection::Bbox(bbox, name.to_string());
        }
    }

    let nums: Vec<f64> = trimmed.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    if nums.len() == 4 {
        let bbox = [nums[0], nums[1], nums[2], nums[3]];
        if valid_bbox(bbox) {
            return CitySelection::Bbox(bbox, trimmed.to_string());
        }
    } else if nums.len() == 2 {
        let bbox = box_around(nums[0], nums[1]);
        if valid_bbox(bbox) {
            return CitySelection::Bbox(bbox, format!("{},{}", nums[0], nums[1]));
        }
    }

    warn!("osm: could not parse city argument {trimmed:?} (want a preset name, \"lat,lon\", or \"s,w,n,e\"), using the default");
    CitySelection::Bbox(DEMO_BBOX, "Midtown South Manhattan (default)".to_string())
}

#[derive(Deserialize)]
struct OverpassResponse {
    #[serde(default)]
    elements: Vec<OverpassElement>,
}

#[derive(Deserialize)]
struct LatLon {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize)]
struct OverpassElement {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    id: u64,
    #[serde(default)]
    tags: HashMap<String, String>,
    #[serde(default)]
    geometry: Vec<LatLon>,
    /// OSM node ids along a way, parallel to `geometry`, the road graph's
    /// junction identity depends on these (see `roadgraph`'s module doc).
    #[serde(default)]
    nodes: Vec<u64>,
    /// Present on standalone nodes (e.g. a `traffic_signals` node), absent on
    /// ways (which carry `geometry` instead).
    lat: Option<f64>,
    lon: Option<f64>,
    /// Members of a relation, each with its own inlined geometry.
    #[serde(default)]
    members: Vec<Member>,
}

#[derive(Deserialize)]
struct Member {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    geometry: Vec<LatLon>,
}

/// Same core tag set as `overpass.js::buildQuery(bbox, 'core', ...)`
/// (buildings, streets, traffic-signal nodes), plus its separate "detail"
/// layer's tags (parks/forest/water, `natural=tree`) folded into this same
/// single request rather than a second best-effort one, added in response
/// to real user feedback (2026-09-17) that a vegetation-free area rendered as
/// one featureless pavement expanse. `out geom` inlines coordinates so
/// there's no separate node lookup pass, same reasoning upstream documents.
/// `place` nodes (suburb/town/village/neighbourhood names) were added after
/// user feedback that a real place name printed on the map, a la MapSCII's
/// "Häggvik", is the actual thing that makes a map overview recognizable;
/// a street/building pattern alone isn't, if you don't already know the
/// area's shape from memory.
fn build_query(bbox: Bbox, timeout_sec: u32) -> String {
    let [s, w, n, e] = bbox;
    format!(
        "[out:json][timeout:{timeout_sec}];\n\
         (\n\
         \u{20}\u{20}nwr[\"building\"]({s},{w},{n},{e});\n\
         \u{20}\u{20}way[\"highway\"]({s},{w},{n},{e});\n\
         \u{20}\u{20}node[\"highway\"=\"traffic_signals\"]({s},{w},{n},{e});\n\
         \u{20}\u{20}nwr[\"leisure\"~\"^(park|garden|pitch)$\"]({s},{w},{n},{e});\n\
         \u{20}\u{20}nwr[\"landuse\"~\"^(grass|forest|meadow|farmland|cemetery)$\"]({s},{w},{n},{e});\n\
         \u{20}\u{20}nwr[\"natural\"~\"^(wood|water)$\"]({s},{w},{n},{e});\n\
         \u{20}\u{20}node[\"natural\"=\"tree\"]({s},{w},{n},{e});\n\
         \u{20}\u{20}node[\"place\"][\"name\"]({s},{w},{n},{e});\n\
         );\n\
         out geom;"
    )
}

/// Fetch raw OSM elements for `bbox`, trying each mirror in turn. Blocking, 
/// this only ever runs once at startup, before the render loop begins, never
/// per-frame (see CLAUDE.md's "async network strategy" open question, which
/// this deliberately doesn't need to answer yet).
/// Where a fetched extract is kept, so a city loads at once the second
/// time and without a network.
fn cache_path(bbox: Bbox) -> Option<std::path::PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
    }?;
    let [s, w, n, e] = bbox;
    Some(base.join(env!("CARGO_PKG_NAME")).join(format!("osm-{s:.5}_{w:.5}_{n:.5}_{e:.5}.json")))
}

/// The extract for `bbox`: from the cache when there, else from Overpass
/// (and then cached). `refresh` skips the cache.
fn fetch_elements(bbox: Bbox, refresh: bool) -> Result<Vec<OverpassElement>, String> {
    let path = cache_path(bbox);
    if !refresh {
        if let Some(text) = path.as_ref().and_then(|p| std::fs::read(p).ok()) {
            match serde_json::from_slice::<OverpassResponse>(&text) {
                Ok(r) if !r.elements.is_empty() => {
                    debug!("osm: {} elements from the cache", r.elements.len());
                    return Ok(r.elements);
                }
                _ => warn!("osm: cached extract unreadable, fetching again"),
            }
        }
    }
    let text = fetch_text(bbox)?;
    let parsed: OverpassResponse = serde_json::from_str(&text).map_err(|e| format!("bad response ({e})"))?;
    if !parsed.elements.is_empty() {
        if let Some(p) = &path {
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            if let Err(e) = std::fs::write(p, &text) {
                warn!("osm: could not cache the extract ({e})");
            }
        }
    }
    Ok(parsed.elements)
}

fn fetch_text(bbox: Bbox) -> Result<String, String> {
    // Confirmed against the real mirrors (2026-09-17): overpass-api.de answers
    // in ~5-8s when healthy, including a 504. The other two mirrors in
    // ENDPOINTS didn't respond at all within 8s from this network, a dead
    // TCP/TLS handshake, not a slow query, so a short connect_timeout matters
    // more than the overall request timeout for falling back quickly rather
    // than hanging the whole startup on a mirror that was never going to answer.
    let query = build_query(bbox, 50);
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;

    let mut last_err = String::from("no endpoints tried");
    for &endpoint in ENDPOINTS {
        debug!("overpass: querying {endpoint}");
        let resp = client
            .post(endpoint)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "*/*")
            .form(&[("data", query.as_str())])
            .send();

        match resp {
            Ok(r) if r.status().is_success() => match r.text() {
                // A busy mirror can answer 200 with an HTML or XML error page.
                Ok(text) if text.trim_start().starts_with('{') && text.contains("\"elements\"") => return Ok(text),
                Ok(text) => {
                    last_err = format!("{endpoint}: not an extract ({})", text.chars().take(80).collect::<String>().replace('\n', " "));
                    warn!("overpass: {last_err}");
                }
                Err(e) => {
                    last_err = format!("{endpoint}: bad response ({e})");
                    warn!("overpass: {last_err}");
                }
            },
            Ok(r) => {
                last_err = format!("{endpoint}: HTTP {}", r.status());
                warn!("overpass: {last_err}");
            }
            Err(e) => {
                last_err = format!("{endpoint}: {e}");
                warn!("overpass: {last_err}");
            }
        }
    }
    Err(last_err)
}

/// Equirectangular projection about the bbox centre, in metres. Same formula
/// and constants as `osm.js::makeProjection` (M_PER_DEG_LAT / M_PER_DEG_LON),
/// minus its `METERS_PER_CELL` division, this world already uses metres
/// directly as its unit, there's no separate "cell" grid to convert into.
struct Projection {
    lat0: f64,
    lon0: f64,
    m_per_lon: f64,
}

const M_PER_DEG_LAT: f64 = 110_540.0;
const M_PER_DEG_LON: f64 = 111_320.0;

impl Projection {
    fn for_bbox(bbox: Bbox) -> Self {
        let [s, w, n, e] = bbox;
        let lat0 = (s + n) / 2.0;
        let lon0 = (w + e) / 2.0;
        Projection {
            lat0,
            lon0,
            m_per_lon: M_PER_DEG_LON * lat0.to_radians().cos(),
        }
    }

    /// Returns (x, z) metres, x east, z north, both relative to the bbox
    /// centre, matching this project's ground-plane axis convention.
    fn project(&self, lat: f64, lon: f64) -> (f64, f64) {
        let x = (lon - self.lon0) * self.m_per_lon;
        let z = (lat - self.lat0) * M_PER_DEG_LAT;
        (x, z)
    }
}

/// Average metres per storey. Upstream's `FLOOR_H` (1.35) is a cells-per-storey
/// figure tuned to its facade texture's window pitch, this renderer has no
/// texture to align to, so a plain real-world storey height is used instead.
const METRES_PER_STOREY: f64 = 3.2;
const DEFAULT_STOREYS: f64 = 3.0;

/// Port of `osm.js::heightOfCells`, in metres instead of cells: explicit
/// `height`/`building:height` wins, then `building:levels` (+ `roof:levels`),
/// then a 3-storey default.
fn height_of_metres(tags: &HashMap<String, String>) -> f64 {
    if let Some(v) = tags.get("height").or_else(|| tags.get("building:height")) {
        if let Some(m) = parse_metres(v) {
            if m > 0.0 {
                return m;
            }
        }
    }
    if let Some(levels) = tags.get("building:levels").and_then(|v| v.parse::<f64>().ok()) {
        if levels > 0.0 {
            let roof = tags
                .get("roof:levels")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            return (levels + roof) * METRES_PER_STOREY;
        }
    }
    DEFAULT_STOREYS * METRES_PER_STOREY
}

/// Parse an OSM distance tag: "25", "25 m", "82'", "82 ft", same shape as
/// `osm.js::parseMetres`.
fn parse_metres(v: &str) -> Option<f64> {
    let s = v.trim();
    let split_at = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split_at);
    let n: f64 = num.parse().ok()?;
    let unit = unit.trim().to_lowercase();
    if unit.starts_with('\'') || unit.starts_with("ft") || unit.starts_with("feet") {
        Some(n * 0.3048)
    } else {
        Some(n)
    }
}

/// Port of `osm.js::materialOf`: the facade class from the building,
/// material and colour tags.
fn material_of(tags: &HashMap<String, String>) -> Material {
    let b = tags.get("building").map(|s| s.to_lowercase()).unwrap_or_default();
    let mat = tags.get("building:material").or_else(|| tags.get("material")).map(|s| s.to_lowercase()).unwrap_or_default();
    let wall = tags.get("building:colour").map(|s| s.to_lowercase()).unwrap_or_default();
    let combined = format!("{mat}{b}");
    let has = |needles: &[&str]| needles.iter().any(|n| combined.contains(n));
    if has(&["glass", "glaz", "curtain", "steel", "aluminium", "aluminum"]) {
        return Material::Glass;
    }
    if has(&["brick", "terracotta", "brownstone"]) {
        return Material::Brick;
    }
    if has(&["concrete", "cement", "precast", "brutalist"]) {
        return Material::Concrete;
    }
    if has(&["metal", "tin", "corrugat"]) {
        return Material::Metal;
    }
    if has(&["wood", "timber", "log", "clapboard"]) {
        return Material::Wood;
    }
    if has(&["tower", "office", "skyscraper", "commercial"]) {
        return Material::Glass;
    }
    if has(&["warehouse", "industrial", "factory", "shed", "garage"]) {
        return Material::Metal;
    }
    if has(&["house", "terrace", "residential", "detached", "semi", "apartments"]) {
        return Material::Brick;
    }
    if has(&["parking", "carriage"]) {
        return Material::Concrete;
    }
    if ["blue", "teal", "cyan", "silver"].iter().any(|c| wall.contains(c)) {
        return Material::Glass;
    }
    Material::Stone
}

/// A facade colour for a material; `seed` picks one of a few real tones
/// (limestone, sandstone, granite, brownstone ...) so a street of
/// untagged buildings is not all one colour.
pub fn material_tone_seeded(m: Material, seed: u64) -> (u8, u8, u8) {
    let tones: &[(u8, u8, u8)] = match m {
        Material::Glass => &[(120, 150, 185), (95, 125, 150), (140, 160, 170), (80, 110, 140)],
        Material::Brick => &[(160, 88, 64), (140, 70, 55), (175, 110, 80), (120, 72, 58)],
        Material::Concrete => &[(165, 160, 150), (180, 176, 168), (140, 138, 132)],
        Material::Metal => &[(150, 156, 166), (130, 136, 146)],
        Material::Wood => &[(165, 125, 80), (140, 105, 70)],
        Material::Stone => &[(205, 190, 160), (190, 180, 165), (175, 150, 120), (215, 205, 185), (150, 120, 95), (185, 175, 170)],
    };
    tones[(seed % tones.len() as u64) as usize]
}

pub fn material_tone(m: Material) -> (u8, u8, u8) {
    material_tone_seeded(m, 0)
}

/// A real `building:colour`, when it names a colour or gives one in hex.
fn tagged_colour(tags: &HashMap<String, String>) -> Option<(u8, u8, u8)> {
    let v = tags.get("building:colour")?.trim().to_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        if hex.len() == 6 {
            let n = u32::from_str_radix(hex, 16).ok()?;
            return Some(((n >> 16) as u8, (n >> 8) as u8, n as u8));
        }
    }
    Some(match v.as_str() {
        "white" => (225, 222, 214),
        "grey" | "gray" => (150, 150, 150),
        "black" => (55, 55, 58),
        "red" => (170, 70, 55),
        "brown" => (130, 90, 60),
        "beige" | "cream" => (215, 200, 165),
        "yellow" => (215, 190, 110),
        "blue" => (90, 120, 170),
        "green" => (100, 140, 100),
        "silver" => (180, 185, 192),
        _ => return None,
    })
}

/// Roof: a darker, greyer version of the walls.
pub fn roof_tone(c: (u8, u8, u8)) -> (u8, u8, u8) {
    let g = (c.0 as f64 + c.1 as f64 + c.2 as f64) / 3.0;
    let f = |v: u8| ((v as f64 * 0.35 + g * 0.65) * 0.62) as u8;
    (f(c.0), f(c.1), f(c.2))
}

/// Per-building brightness variation (+-12%), stable from its position.
pub fn tint(color: (u8, u8, u8), seed_x: f64, seed_z: f64) -> (u8, u8, u8) {
    let xi = (seed_x * 10.0) as i64;
    let zi = (seed_z * 10.0) as i64;
    let mut h = (xi as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ (zi as u64).wrapping_mul(0xC2B2AE3D27D4EB4F);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51AFD7ED558CCD);
    h ^= h >> 33;
    let factor = 0.88 + (h % 1000) as f64 / 1000.0 * 0.24;
    ((color.0 as f64 * factor).min(255.0) as u8, (color.1 as f64 * factor).min(255.0) as u8, (color.2 as f64 * factor).min(255.0) as u8)
}

/// Join a relation's member ways (outer and inner alike) into closed
/// rings: OSM splits a long ring over several ways, end to end.
fn assemble_rings(parts: Vec<Vec<(f64, f64)>>) -> Vec<Vec<(f64, f64)>> {
    let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05;
    let mut open: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut rings = Vec::new();
    for p in parts {
        if p.len() < 2 {
            continue;
        }
        if close(p[0], *p.last().unwrap()) && p.len() >= 4 {
            rings.push(p);
        } else {
            open.push(p);
        }
    }
    while let Some(mut cur) = open.pop() {
        loop {
            if cur.len() >= 4 && close(cur[0], *cur.last().unwrap()) {
                rings.push(cur);
                break;
            }
            let end = *cur.last().unwrap();
            let Some(k) = open.iter().position(|q| close(q[0], end) || close(*q.last().unwrap(), end)) else { break };
            let mut q = open.swap_remove(k);
            if !close(q[0], end) {
                q.reverse();
            }
            cur.extend(q.into_iter().skip(1));
        }
    }
    for r in &mut rings {
        if r.len() > 1 && close(r[0], *r.last().unwrap()) {
            r.pop();
        }
    }
    rings.retain(|r| r.len() >= 3);
    rings
}

/// The rings of an element: a closed way's one ring, or a multipolygon
/// relation's assembled rings.
fn rings_of(el: &OverpassElement, projection: &Projection) -> Vec<Vec<(f64, f64)>> {
    let proj = |g: &[LatLon]| g.iter().map(|p| projection.project(p.lat, p.lon)).collect::<Vec<_>>();
    if el.kind == "way" {
        let mut r = proj(&el.geometry);
        if r.len() > 1 && r[0] == *r.last().unwrap() {
            r.pop();
        }
        return if r.len() >= 3 { vec![r] } else { Vec::new() };
    }
    if el.kind == "relation" && el.tags.get("type").map(|s| s.as_str()) == Some("multipolygon") {
        let parts = el
            .members
            .iter()
            .filter(|m| m.kind == "way" && (m.role == "outer" || m.role == "inner" || m.role.is_empty()))
            .map(|m| proj(&m.geometry))
            .collect();
        return assemble_rings(parts);
    }
    Vec::new()
}

fn bounds(rings: &[Vec<(f64, f64)>]) -> (f64, f64, f64, f64) {
    let (mut x0, mut z0, mut x1, mut z1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for r in rings {
        for &(x, z) in r {
            x0 = x0.min(x);
            z0 = z0.min(z);
            x1 = x1.max(x);
            z1 = z1.max(z);
        }
    }
    (x0, z0, x1, z1)
}

/// Classify a green-area element by its tags, matching the tag set
/// `overpass.js`'s "detail" layer fetches (`leisure`/`landuse`/`natural`).
/// Added in response to real user feedback (2026-09-17): a sparse suburban
/// area with no vegetation data at all rendered as one huge, featureless
/// pavement expanse.
fn green_kind_of(tags: &HashMap<String, String>) -> Option<crate::world::GreenKind> {
    use crate::world::GreenKind;
    if let Some(leisure) = tags.get("leisure") {
        if matches!(leisure.as_str(), "park" | "garden" | "pitch") {
            return Some(GreenKind::Park);
        }
    }
    if let Some(landuse) = tags.get("landuse") {
        match landuse.as_str() {
            "forest" => return Some(GreenKind::Forest),
            "grass" | "meadow" | "farmland" | "cemetery" => return Some(GreenKind::Park),
            _ => {}
        }
    }
    if let Some(natural) = tags.get("natural") {
        match natural.as_str() {
            "wood" => return Some(GreenKind::Forest),
            "water" => return Some(GreenKind::Water),
            _ => {}
        }
    }
    None
}

/// Lower = more important, for a real OSM `place` tag value. Not used to
/// filter yet (kept for when zoom-dependent thinning is worth adding), see
/// `world::PlaceName`.
fn place_rank(place: &str) -> u8 {
    match place {
        "city" => 0,
        "town" => 1,
        "borough" | "suburb" => 2,
        "village" => 3,
        "neighbourhood" | "quarter" => 4,
        "hamlet" | "isolated_dwelling" | "locality" => 5,
        _ => 6,
    }
}

/// Road width in metres by highway class, same `ROAD_W` table `osm.js` uses.
fn road_width(class: &str) -> f64 {
    match class {
        "motorway" => 20.0,
        "trunk" => 18.0,
        "primary" => 16.0,
        "secondary" => 13.0,
        "tertiary" => 11.0,
        "residential" | "unclassified" => 9.0,
        "living_street" => 8.0,
        "service" => 5.0,
        "pedestrian" => 6.0,
        "footway" | "path" | "cycleway" | "steps" => 3.0,
        "track" => 4.0,
        _ => 6.0,
    }
}

/// Street lamps along every carriageway, every 26 m, alternating sides,
/// at the kerb. Not from OSM (the query fetches no street furniture).
fn place_lamps(roads: &[Road]) -> Vec<StreetLamp> {
    let mut lamps = Vec::new();
    for road in roads.iter().filter(|r| r.drivable && r.class != "service") {
        let mut run = 0.0;
        let mut side = 1.0;
        for w in road.pts.windows(2) {
            let (ax, az) = w[0];
            let (bx, bz) = w[1];
            let len = ((bx - ax).powi(2) + (bz - az).powi(2)).sqrt();
            if len < 1e-6 {
                continue;
            }
            let (ux, uz) = ((bx - ax) / len, (bz - az) / len);
            let mut t = 13.0 - run % 26.0;
            if t < 0.0 {
                t += 26.0;
            }
            while t < len {
                let off = road.width * 0.5 + 0.7;
                lamps.push(StreetLamp { x: ax + ux * t - uz * off * side, z: az + uz * t + ux * off * side });
                side = -side;
                t += 26.0;
            }
            run += len;
        }
    }
    lamps
}

pub struct DemoCity {
    pub buildings: Vec<Building>,
    pub roads: Vec<Road>,
    pub lamps: Vec<StreetLamp>,
    pub green_areas: Vec<crate::world::GreenArea>,
    pub trees: Vec<crate::world::Tree>,
    pub places: Vec<crate::world::PlaceName>,
    pub road_graph: RoadGraph,
    pub lat0: f64,
    pub lon0: f64,
}

/// Fetch a city (or read it from the cache) and turn it into geometry:
/// buildings with their real footprints, roads, green areas and water,
/// trees, place names, street lamps and the signal-junction graph.
pub fn load_city(bbox: Bbox, refresh: bool) -> Result<DemoCity, String> {
    let elements = fetch_elements(bbox, refresh)?;
    let projection = Projection::for_bbox(bbox);

    let mut buildings = Vec::new();
    let mut roads = Vec::new();
    let mut signal_node_ids = Vec::new();
    let mut signal_points = Vec::new();
    let mut green_areas = Vec::new();
    let mut trees = Vec::new();
    let mut places = Vec::new();

    for el in &elements {
        if el.kind == "node" && el.tags.get("highway").map(|s| s.as_str()) == Some("traffic_signals") {
            if let (Some(lat), Some(lon)) = (el.lat, el.lon) {
                signal_node_ids.push(el.id);
                signal_points.push(projection.project(lat, lon));
            }
            continue;
        }
        if el.kind == "node" && el.tags.get("natural").map(|s| s.as_str()) == Some("tree") {
            if let (Some(lat), Some(lon)) = (el.lat, el.lon) {
                let (x, z) = projection.project(lat, lon);
                let h = crate::world::hash2(el.id, 0, 0);
                trees.push(crate::world::Tree { x, z, radius: 2.0 + (h % 100) as f64 / 100.0 * 1.4, height: 6.0 + (h >> 8) as f64 % 4.0 });
            }
            continue;
        }
        if let Some(place) = el.tags.get("place") {
            if let (Some(name), Some(lat), Some(lon)) = (el.tags.get("name"), el.lat, el.lon) {
                let (x, z) = projection.project(lat, lon);
                places.push(crate::world::PlaceName { x, z, name: name.clone(), rank: place_rank(place) });
            }
            continue;
        }
        if !el.tags.contains_key("building") {
            if let Some(kind) = green_kind_of(&el.tags) {
                let rings = rings_of(el, &projection);
                if !rings.is_empty() {
                    let (min_x, min_z, max_x, max_z) = bounds(&rings);
                    green_areas.push(crate::world::GreenArea { rings, min_x, max_x, min_z, max_z, kind });
                }
                continue;
            }
        }
        if el.kind == "way" && el.tags.contains_key("highway") {
            if el.geometry.len() < 2 {
                continue;
            }
            let class = el.tags.get("highway").map(|s| s.as_str()).unwrap_or("");
            // Tunnels are under the street, not on it.
            if el.tags.get("tunnel").is_some_and(|v| v != "no") || el.tags.get("layer").is_some_and(|v| v.starts_with('-')) {
                continue;
            }
            let pts: Vec<(f64, f64)> = el.geometry.iter().map(|p| projection.project(p.lat, p.lon)).collect();
            let node_ids: Vec<Option<u64>> =
                if el.nodes.len() == pts.len() { el.nodes.iter().map(|&id| Some(id)).collect() } else { vec![None; pts.len()] };
            roads.push(Road {
                pts,
                node_ids,
                width: road_width(class),
                drivable: roadgraph::is_drivable(class, &el.tags),
                oneway: roadgraph::one_way(&el.tags),
                name: el.tags.get("name").cloned(),
                class: class.to_string(),
            });
            continue;
        }
        if !el.tags.contains_key("building") {
            continue;
        }
        let rings = rings_of(el, &projection);
        if rings.is_empty() {
            continue;
        }
        let (min_x, min_z, max_x, max_z) = bounds(&rings);
        if !min_x.is_finite() || max_x - min_x < 0.5 || max_z - min_z < 0.5 {
            continue;
        }
        let height = height_of_metres(&el.tags);
        let material = material_of(&el.tags);
        let color = tint(tagged_colour(&el.tags).unwrap_or_else(|| material_tone_seeded(material, crate::world::hash2(el.id, 5, 5))), min_x, min_z);
        let levels = el.tags.get("building:levels").and_then(|v| v.parse::<f64>().ok()).filter(|&l| l >= 1.0);
        let floor_h = levels.map(|l| (height / l).clamp(2.8, 5.0)).unwrap_or(METRES_PER_STOREY);
        buildings.push(Building {
            rings,
            min: Vec3::new(min_x, 0.0, min_z),
            max: Vec3::new(max_x, height, max_z),
            color,
            roof: roof_tone(color),
            material,
            floor_h,
            name: el.tags.get("name").cloned(),
            seed: crate::world::hash2(el.id, 1, 2) as u32,
            simulated: false,
        });
    }

    let road_graph = roadgraph::build(&roads, &signal_node_ids, &signal_points);
    let lamps = place_lamps(&roads);
    if trees.len() < 40 {
        plant_street_trees(&roads, &buildings, &mut trees);
    }

    debug!(
        "osm: {} elements -> {} buildings, {} roads, {} signal nodes, {} signal junctions, {} lamps, {} green areas, {} trees, {} places",
        elements.len(),
        buildings.len(),
        roads.len(),
        signal_node_ids.len(),
        road_graph.signal_junctions.len(),
        lamps.len(),
        green_areas.len(),
        trees.len(),
        places.len(),
    );

    let [s, w, n, e] = bbox;
    Ok(DemoCity { buildings, roads, lamps, green_areas, trees, places, road_graph, lat0: (s + n) / 2.0, lon0: (w + e) / 2.0 })
}

/// Where OSM maps few trees, line the residential and lesser streets with
/// some, on the sidewalk, clear of the buildings.
fn plant_street_trees(roads: &[Road], buildings: &[Building], trees: &mut Vec<crate::world::Tree>) {
    for (ri, r) in roads.iter().enumerate() {
        if !matches!(r.class.as_str(), "residential" | "tertiary" | "secondary" | "living_street") {
            continue;
        }
        let mut run = 0.0;
        for s in r.pts.windows(2) {
            let (ax, az) = s[0];
            let (bx, bz) = s[1];
            let len = ((bx - ax).powi(2) + (bz - az).powi(2)).sqrt();
            if len < 1e-6 {
                continue;
            }
            let (ux, uz) = ((bx - ax) / len, (bz - az) / len);
            let mut t = 9.0 - run % 9.0;
            while t < len {
                for side in [-1.0, 1.0] {
                    let off = r.width * 0.5 + 1.6;
                    let x = ax + ux * t - uz * off * side;
                    let z = az + uz * t + ux * off * side;
                    let h = crate::world::hash2(ri as u64, (x * 3.0) as i64, (z * 3.0) as i64);
                    if h % 5 == 0 {
                        continue;
                    }
                    let clear = !buildings.iter().any(|b| x > b.min.x - 3.0 && x < b.max.x + 3.0 && z > b.min.z - 3.0 && z < b.max.z + 3.0 && (b.contains(x, z) || b.edge_distance(x, z) < 2.6));
                    if clear {
                        trees.push(crate::world::Tree { x, z, radius: 1.8 + (h % 100) as f64 / 100.0, height: 5.5 + (h >> 9) as f64 % 3.0 });
                    }
                }
                t += 9.0;
            }
            run += len;
        }
    }
}

/// An open spot near the middle of the city, clear of every footprint by
/// `PLAYER_RADIUS`, spiralling out from the centre. Prefers a spot on a
/// street.
pub fn find_open_spawn(world: &crate::world::World) -> Vec3 {
    find_open_spawn_near(world, Vec3::new(0.0, 0.0, 0.0))
}

pub fn find_open_spawn_near(world: &crate::world::World, c: Vec3) -> Vec3 {
    let r = crate::world::PLAYER_RADIUS * 3.0;
    let on_street = |x: f64, z: f64| {
        world.ground.as_ref().and_then(|g| g.sample(x, z)).is_some_and(|(m, _, _)| m == crate::ground::G_ROAD || m == crate::ground::G_LANE)
    };
    for pass in 0..2 {
        const STEP: f64 = 3.0;
        for ring in 0..=80i64 {
            let rr = ring as f64 * STEP;
            let samples = (ring * 8).max(1);
            for i in 0..samples {
                let theta = (i as f64 / samples as f64) * std::f64::consts::TAU;
                let (x, z) = (c.x + rr * theta.cos(), c.z + rr * theta.sin());
                if !world.point_in_building(x, z, r) && (pass == 1 || on_street(x, z)) {
                    return Vec3::new(x, crate::camera::EYE_HEIGHT, z);
                }
            }
        }
    }
    warn!("osm: no open spawn point found, using the centre");
    Vec3::new(c.x, crate::camera::EYE_HEIGHT, c.z)
}
