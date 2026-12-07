use std::collections::{HashMap, HashSet};

use drawille::Canvas;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};

use crate::camera::Camera;
use crate::signals;
use crate::world::{GreenKind, World};

/// Road colour by real OSM highway class, matching MapSCII's own convention
/// of colouring streets by class rather than one flat tone, user feedback,
/// 2026-09-17, sharing an actual MapSCII screenshot as the target look.
fn road_color(class: &str, drivable: bool) -> (u8, u8, u8) {
    match class {
        "motorway" | "trunk" => (235, 120, 70),
        "primary" => (235, 175, 70),
        "secondary" | "tertiary" => (215, 205, 90),
        "residential" | "unclassified" | "living_street" => (185, 185, 190),
        "service" => (120, 120, 125),
        "footway" | "path" | "pedestrian" | "cycleway" | "steps" => (100, 175, 110),
        "track" => (150, 130, 90),
        _ => {
            if drivable {
                (150, 150, 155)
            } else {
                (110, 105, 95)
            }
        }
    }
}

/// A full-screen, north-up overview of the *entire* loaded city at once (not
/// just a local radius like the minimap), toggled with `M`. User request,
/// 2026-09-17: "a switch over to a full map overview a la mapscii... at a
/// high resolution."
///
/// Braille dot resolution (2x4 sub-cell dots per terminal character) for real
/// map detail, matching MapSCII's own technique and reusing the exact
/// `drawille` dependency `terminal-orbit` already proved out for wireframe
/// rendering, this is the moment CLAUDE.md's open item ("add drawille when
/// street/edge wireframe overlays are actually needed") arrives.
///
/// `drawille::Canvas` only tracks on/off dots, no colour, so a parallel
/// per-character-cell colour map is kept alongside it (last write per cell
/// wins, acceptable for an overview, not meant to be pixel-perfect).
pub fn render_map_view(
    buf: &mut Buffer,
    area: Rect,
    camera: &Camera,
    world: &World,
    now_secs: f64,
    zoom_m: Option<f64>,
) {
    if area.width < 4 || area.height < 4 {
        return;
    }
    let w_dots = area.width as u32 * 2;
    let h_dots = area.height as u32 * 4;
    let mut canvas = Canvas::new(w_dots, h_dots);
    let mut colors: HashMap<(u16, u16), (u8, u8, u8)> = HashMap::new();

    let (center_x, center_z, metres_per_dot) = compute_view(camera, world, zoom_m, w_dots, h_dots);

    let to_dot = |wx: f64, wz: f64| -> (i64, i64) {
        let dx = (wx - center_x) / metres_per_dot;
        let dz = (wz - center_z) / metres_per_dot;
        (
            (w_dots as f64 / 2.0 + dx).round() as i64,
            (h_dots as f64 / 2.0 - dz).round() as i64, // north (+z) is up
        )
    };

    // Green areas first (background layer): filled, every-other-dot so they
    // read as a filled patch without the cost of setting every single dot.
    for g in &world.green_areas {
        let color = match g.kind {
            GreenKind::Park => (60, 110, 55),
            GreenKind::Forest => (35, 75, 40),
            GreenKind::Water => (45, 95, 150),
        };
        let (x0, y0) = to_dot(g.min_x, g.min_z);
        let (x1, y1) = to_dot(g.max_x, g.max_z);
        let (xlo, xhi) = (x0.min(x1).max(0), x0.max(x1).min(w_dots as i64));
        let (ylo, yhi) = (y0.min(y1).max(0), y0.max(y1).min(h_dots as i64));
        let mut yy = ylo;
        while yy <= yhi {
            let mut xx = xlo;
            while xx <= xhi {
                let wx = center_x + (xx as f64 - w_dots as f64 / 2.0) * metres_per_dot;
                let wz = center_z - (yy as f64 - h_dots as f64 / 2.0) * metres_per_dot;
                if g.contains(wx, wz) {
                    set_dot(&mut canvas, &mut colors, w_dots, h_dots, xx, yy, color);
                }
                xx += 2;
            }
            yy += 2;
        }
    }

    // Roads as connected lines along the real polyline, not just points, 
    // this and the building outlines below are what makes it read as an
    // actual map rather than a scatter plot. Coloured by real highway class.
    for r in &world.roads {
        let color = road_color(&r.class, r.drivable);
        for seg in r.pts.windows(2) {
            let (x1, y1) = to_dot(seg[0].0, seg[0].1);
            let (x2, y2) = to_dot(seg[1].0, seg[1].1);
            plot_line(&mut canvas, &mut colors, w_dots, h_dots, x1, y1, x2, y2, color);
        }
    }

    // Buildings as real footprint-bbox outlines, not single dots, matches
    // the same box simplification used everywhere else in this project. One
    // flat muted tone, not each building's real material colour: several
    // real MapSCII screenshots the user shared all use a single uniform
    // building tone even at close zoom, per-building colour variety turned
    // the whole-city view into a distracting multicoloured blob, and the
    // corrected direction (confirmed against the references) is that colour
    // is reserved for roads/water/parks/labels, not building fill.
    const BUILDING_COLOR: (u8, u8, u8) = (200, 180, 130);
    for b in &world.buildings {
        for ring in &b.rings {
            for i in 0..ring.len() {
                let (ax, az) = ring[i];
                let (bx, bz) = ring[(i + 1) % ring.len()];
                let (x0, y0) = to_dot(ax, az);
                let (x1, y1) = to_dot(bx, bz);
                plot_line(&mut canvas, &mut colors, w_dots, h_dots, x0, y0, x1, y1, BUILDING_COLOR);
            }
        }
    }

    // Signal junctions, coloured by their real live phase.
    for jn in &world.road_graph.signal_junctions {
        let (x, y) = to_dot(jn.x, jn.z);
        if let Some(a) = jn.approaches.first() {
            let phase = signals::signal_state(now_secs, a.group, jn.offset);
            set_dot(&mut canvas, &mut colors, w_dots, h_dots, x, y, phase.color());
        }
    }

    // Player marker plus a short heading tick, since the map is north-up
    // (not heading-up), same reasoning as the minimap's own arrow.
    let (px, py) = to_dot(camera.pos.x, camera.pos.z);
    let hx = px + (camera.yaw.cos() * 6.0).round() as i64;
    let hy = py - (camera.yaw.sin() * 6.0).round() as i64;
    plot_line(&mut canvas, &mut colors, w_dots, h_dots, px, py, hx, hy, (255, 220, 120));
    set_dot(&mut canvas, &mut colors, w_dots, h_dots, px, py, (255, 255, 255));

    for (cy, row) in canvas.rows().into_iter().enumerate() {
        if cy as u16 >= area.height {
            break;
        }
        for (cx, ch) in row.chars().enumerate() {
            if cx as u16 >= area.width {
                break;
            }
            if ch == '\u{2800}' {
                continue; // blank braille pattern, nothing set in this cell
            }
            let color = colors.get(&(cx as u16, cy as u16)).copied().unwrap_or((140, 140, 140));
            if let Some(cell) = buf.cell_mut(Position { x: area.x + cx as u16, y: area.y + cy as u16 }) {
                cell.set_char(ch);
                cell.set_fg(Color::Rgb(color.0, color.1, color.2));
                cell.set_bg(Color::Rgb(8, 9, 12));
            }
        }
    }

    // Street/place labels, matching MapSCII's own look (it labels streets
    // directly on the map, e.g. "Häggvik" in the reference screenshot the
    // user shared). Only at an actual zoomed-in level, at whole-city scale
    // this would be hundreds of overlapping names, not a readable map.
    if zoom_m.is_some() {
        let label_color = Style::default().fg(Color::Rgb(225, 195, 130));
        let mut seen_names: HashSet<&str> = HashSet::new();
        for r in &world.roads {
            let Some(name) = &r.name else { continue };
            if seen_names.contains(name.as_str()) {
                continue;
            }
            let Some((cell_x, cell_y)) = r
                .pts
                .iter()
                .find_map(|&(x, z)| on_screen_cell(to_dot(x, z), w_dots, h_dots))
            else {
                continue;
            };
            seen_names.insert(name.as_str());
            let start_x = cell_x.saturating_sub((name.chars().count() / 2) as u16);
            if start_x < area.width && cell_y < area.height {
                buf.set_string(area.x + start_x, area.y + cell_y, name, label_color);
            }
        }
        for b in &world.buildings {
            let Some(name) = &b.name else { continue };
            let centroid = to_dot((b.min.x + b.max.x) * 0.5, (b.min.z + b.max.z) * 0.5);
            let Some((cell_x, cell_y)) = on_screen_cell(centroid, w_dots, h_dots) else {
                continue;
            };
            let start_x = cell_x.saturating_sub((name.chars().count() / 2) as u16);
            if start_x < area.width && cell_y < area.height {
                buf.set_string(area.x + start_x, area.y + cell_y, name, label_color);
            }
        }
    }

    // Place names (suburb/town/village/neighbourhood), shown at *every* zoom
    // level, unlike street names above. User feedback with a real MapSCII
    // screenshot: a place name printed on the map ("Häggvik") is the actual
    // thing that makes an overview recognizable ("this I can orientate by"),
    // not the street pattern alone, a real place is worth the clutter risk
    // that street names don't justify at whole-city scale.
    let place_color = Style::default().fg(Color::Rgb(230, 120, 110));
    for p in &world.places {
        let Some((cell_x, cell_y)) = on_screen_cell(to_dot(p.x, p.z), w_dots, h_dots) else {
            continue;
        };
        let start_x = cell_x.saturating_sub((p.name.chars().count() / 2) as u16);
        if start_x < area.width && cell_y < area.height {
            buf.set_string(area.x + start_x, area.y + cell_y, &p.name, place_color);
        }
    }

    if let Some(cell) = buf.cell_mut(Position { x: area.x + area.width / 2, y: area.y }) {
        cell.set_char('N');
        cell.set_fg(Color::Rgb(230, 230, 200));
    }
}

/// The world (x, z) position under a clicked screen cell, using the same
/// view mapping `render_map_view` just drew with, for click-to-travel (user
/// request, 2026-09-17: "click here with a mouse, and I am dropped in the
/// place"). Must be called with the exact same `area`/`zoom_m` the last
/// `render_map_view` call used, or the click will map to the wrong spot.
pub fn screen_to_world(camera: &Camera, world: &World, zoom_m: Option<f64>, area: Rect, col: u16, row: u16) -> (f64, f64) {
    let w_dots = area.width as u32 * 2;
    let h_dots = area.height as u32 * 4;
    let (center_x, center_z, metres_per_dot) = compute_view(camera, world, zoom_m, w_dots, h_dots);
    // Inverse of `to_dot`, at the centre of the clicked character cell.
    let dx = (col as f64 * 2.0 + 1.0) - w_dots as f64 / 2.0;
    let dz = h_dots as f64 / 2.0 - (row as f64 * 4.0 + 2.0);
    (center_x + dx * metres_per_dot, center_z + dz * metres_per_dot)
}

/// Shared view-mapping math between rendering and `screen_to_world`, they
/// must agree exactly, or a click would land somewhere other than where it
/// visibly was on screen.
fn compute_view(camera: &Camera, world: &World, zoom_m: Option<f64>, w_dots: u32, h_dots: u32) -> (f64, f64, f64) {
    // `zoom_m` (set/cleared with `[`/`]`, see App::on_key) is a local radius
    // around the camera, the whole-extent overview alone turned out not to
    // be "recognizable on a house orientation basis" (real user feedback,
    // 2026-09-17): at whole-city scale, an individual house is a dot or two,
    // not a shape you could match to real life. `None` keeps the original
    // whole-extent behaviour. The procedural world has no finite extent
    // either way, so it always uses a fixed local scale.
    if let Some(radius) = zoom_m {
        let span = (radius * 2.0).max(20.0);
        let mpd = (span / (w_dots as f64 * 0.92)).max(span / (h_dots as f64 * 0.92));
        (camera.pos.x, camera.pos.z, mpd.max(0.05))
    } else {
        let extent = if world.procedural { None } else { world_extent(world) };
        match extent {
            Some((min_x, max_x, min_z, max_z)) => {
                let cx = (min_x + max_x) * 0.5;
                let cz = (min_z + max_z) * 0.5;
                let span_x = (max_x - min_x).max(20.0);
                let span_z = (max_z - min_z).max(20.0);
                // Braille dots are square (2 wide x 4 tall dots inside a cell
                // that's ~1 wide x 2 tall) so one scale serves both axes,
                // taking whichever axis needs more zoom-out to fit its span.
                let mpd = (span_x / (w_dots as f64 * 0.92)).max(span_z / (h_dots as f64 * 0.92));
                (cx, cz, mpd.max(0.05))
            }
            None => (camera.pos.x, camera.pos.z, 0.7),
        }
    }
}

/// Dot coordinates -> character cell, `None` if outside the dot grid.
fn on_screen_cell((dx, dy): (i64, i64), w_dots: u32, h_dots: u32) -> Option<(u16, u16)> {
    if dx < 0 || dy < 0 || dx as u32 >= w_dots || dy as u32 >= h_dots {
        return None;
    }
    Some(((dx / 2) as u16, (dy / 4) as u16))
}

/// Bounding box of everything real in the world (buildings + road points), 
/// `None` for the procedural world, which has no finite extent.
fn world_extent(world: &World) -> Option<(f64, f64, f64, f64)> {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_z = f64::INFINITY;
    let mut max_z = f64::NEG_INFINITY;
    let mut any = false;

    for b in &world.buildings {
        min_x = min_x.min(b.min.x);
        max_x = max_x.max(b.max.x);
        min_z = min_z.min(b.min.z);
        max_z = max_z.max(b.max.z);
        any = true;
    }
    for r in &world.roads {
        for &(x, z) in &r.pts {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_z = min_z.min(z);
            max_z = max_z.max(z);
            any = true;
        }
    }

    any.then_some((min_x, max_x, min_z, max_z))
}

fn set_dot(
    canvas: &mut Canvas,
    colors: &mut HashMap<(u16, u16), (u8, u8, u8)>,
    w_dots: u32,
    h_dots: u32,
    x: i64,
    y: i64,
    color: (u8, u8, u8),
) {
    if x < 0 || y < 0 || x as u32 >= w_dots || y as u32 >= h_dots {
        return;
    }
    let (xu, yu) = (x as u32, y as u32);
    canvas.set(xu, yu);
    colors.insert(((xu / 2) as u16, (yu / 4) as u16), color);
}

/// Simple stepped-interpolation line (not Bresenham, but dense enough at dot
/// resolution), needed instead of `drawille::Canvas::line` because that
/// doesn't expose which dots it touched, and colour tracking needs exactly
/// that.
#[allow(clippy::too_many_arguments)]
fn plot_line(
    canvas: &mut Canvas,
    colors: &mut HashMap<(u16, u16), (u8, u8, u8)>,
    w_dots: u32,
    h_dots: u32,
    x1: i64,
    y1: i64,
    x2: i64,
    y2: i64,
    color: (u8, u8, u8),
) {
    let steps = ((x2 - x1).abs()).max((y2 - y1).abs()).max(1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let x = x1 as f64 + (x2 - x1) as f64 * t;
        let y = y1 as f64 + (y2 - y1) as f64 * t;
        set_dot(canvas, colors, w_dots, h_dots, x.round() as i64, y.round() as i64, color);
    }
}
