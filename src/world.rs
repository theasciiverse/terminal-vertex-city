use crate::ground::GroundMap;
use crate::math::Vec3;

/// Minimum clearance to keep between the camera and any building footprint.
/// A zero-radius check let the camera walk flush against a wall (0.28m in
/// Phase 2 testing), which fills the whole view with one flat surface.
pub const PLAYER_RADIUS: f64 = 0.5;

/// Material class of a facade, from `osm::material_of` (a port of
/// `osm.js::materialOf`). Drives the colour, the window pattern and how much
/// sky a facade reflects.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Material {
    Stone,
    Glass,
    Brick,
    Concrete,
    Metal,
    Wood,
}

/// A building: its real footprint (outer ring plus any inner rings, from a
/// way or a multipolygon relation) extruded from the ground to `max.y`.
/// `min`/`max` are the footprint's bounding box, kept for the map, the
/// minimap and the broad-phase culls.
pub struct Building {
    pub rings: Vec<Vec<(f64, f64)>>,
    pub min: Vec3,
    pub max: Vec3,
    pub color: (u8, u8, u8),
    pub roof: (u8, u8, u8),
    pub material: Material,
    /// Storey height in metres, for the window rows.
    pub floor_h: f64,
    pub name: Option<String>,
    /// Stable per-building hash: window lights, small colour variation.
    pub seed: u32,
    /// Generated rather than surveyed (the substrate past the map's edge).
    #[allow(dead_code)]
    pub simulated: bool,
}

impl Building {
    /// Even-odd point-in-polygon over every ring, so courtyards (inner
    /// rings) come out as holes.
    pub fn contains(&self, x: f64, z: f64) -> bool {
        if x < self.min.x || x > self.max.x || z < self.min.z || z > self.max.z {
            return false;
        }
        let mut inside = false;
        for ring in &self.rings {
            let n = ring.len();
            let mut j = n - 1;
            for i in 0..n {
                let (xi, zi) = ring[i];
                let (xj, zj) = ring[j];
                if (zi > z) != (zj > z) && x < (xj - xi) * (z - zi) / (zj - zi) + xi {
                    inside = !inside;
                }
                j = i;
            }
        }
        inside
    }

    /// Distance from (x, z) to the nearest footprint edge.
    pub fn edge_distance(&self, x: f64, z: f64) -> f64 {
        let mut best = f64::INFINITY;
        for ring in &self.rings {
            let n = ring.len();
            for i in 0..n {
                let (ax, az) = ring[i];
                let (bx, bz) = ring[(i + 1) % n];
                best = best.min(dist_point_to_segment(x, z, ax, az, bx, bz));
            }
        }
        best
    }

    /// Rectangle footprint, for the procedural city and the substrate.
    pub fn rect(x0: f64, z0: f64, x1: f64, z1: f64, height: f64) -> Vec<Vec<(f64, f64)>> {
        let _ = height;
        vec![vec![(x0, z0), (x1, z0), (x1, z1), (x0, z1)]]
    }

    pub fn centre(&self) -> (f64, f64) {
        ((self.min.x + self.max.x) * 0.5, (self.min.z + self.max.z) * 0.5)
    }
}

/// One footprint edge, extruded into a wall. `u0` is the distance along the
/// ring to `a`, so the window pattern runs on round a corner instead of
/// restarting at every vertex.
pub struct Edge {
    pub ax: f64,
    pub az: f64,
    pub bx: f64,
    pub bz: f64,
    pub building: u32,
    pub u0: f64,
    pub len: f64,
}

pub struct Road {
    pub pts: Vec<(f64, f64)>,
    pub node_ids: Vec<Option<u64>>,
    pub width: f64,
    pub drivable: bool,
    pub oneway: i8,
    pub name: Option<String>,
    pub class: String,
}

pub struct StreetLamp {
    pub x: f64,
    pub z: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GreenKind {
    Park,
    Forest,
    Water,
}

/// A park, forest or water area, with its real polygon.
pub struct GreenArea {
    pub rings: Vec<Vec<(f64, f64)>>,
    pub min_x: f64,
    pub max_x: f64,
    pub min_z: f64,
    pub max_z: f64,
    pub kind: GreenKind,
}

impl GreenArea {
    pub fn contains(&self, x: f64, z: f64) -> bool {
        if x < self.min_x || x > self.max_x || z < self.min_z || z > self.max_z {
            return false;
        }
        let mut inside = false;
        for ring in &self.rings {
            let n = ring.len();
            let mut j = n - 1;
            for i in 0..n {
                let (xi, zi) = ring[i];
                let (xj, zj) = ring[j];
                if (zi > z) != (zj > z) && x < (xj - xi) * (z - zi) / (zj - zi) + xi {
                    inside = !inside;
                }
                j = i;
            }
        }
        inside
    }
}

/// A tree: a real OSM `natural=tree` node, or one planted along a street or
/// in a park. Drawn as a round canopy on a trunk.
pub struct Tree {
    pub x: f64,
    pub z: f64,
    pub radius: f64,
    pub height: f64,
}

pub struct PlaceName {
    pub x: f64,
    pub z: f64,
    pub name: String,
    #[allow(dead_code)]
    pub rank: u8,
}

/// Used for the procedural world's sun position; the same place as
/// `osm::DEMO_BBOX`'s centre.
const FALLBACK_LAT: f64 = 40.746;
const FALLBACK_LON: f64 = -73.9825;

/// Uniform grid over the ground plane: every cell lists the walls, roofs
/// and trees that touch it, and the tallest thing in it, so a ray only
/// tests what lies along its path (a 2D DDA) and skips cells it passes
/// above. This is what lets every pixel trace out to the horizon.
pub struct Grid {
    pub x0: f64,
    pub z0: f64,
    pub cell: f64,
    pub nx: usize,
    pub nz: usize,
    pub edges: Vec<Vec<u32>>,
    pub roofs: Vec<Vec<u32>>,
    pub trees: Vec<Vec<u32>>,
    pub top: Vec<f32>,
    pub max_top: f32,
}

impl Grid {
    fn empty() -> Self {
        Grid { x0: 0.0, z0: 0.0, cell: 8.0, nx: 0, nz: 0, edges: Vec::new(), roofs: Vec::new(), trees: Vec::new(), top: Vec::new(), max_top: 0.0 }
    }

    fn build(buildings: &[Building], edges: &[Edge], trees: &[Tree], cell: f64) -> Self {
        let mut min_x = f64::INFINITY;
        let mut min_z = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_z = f64::NEG_INFINITY;
        for b in buildings {
            min_x = min_x.min(b.min.x);
            min_z = min_z.min(b.min.z);
            max_x = max_x.max(b.max.x);
            max_z = max_z.max(b.max.z);
        }
        for t in trees {
            min_x = min_x.min(t.x - t.radius);
            min_z = min_z.min(t.z - t.radius);
            max_x = max_x.max(t.x + t.radius);
            max_z = max_z.max(t.z + t.radius);
        }
        if !min_x.is_finite() {
            return Grid::empty();
        }
        let x0 = min_x - cell;
        let z0 = min_z - cell;
        let nx = (((max_x - x0) / cell).ceil() as usize + 1).max(1);
        let nz = (((max_z - z0) / cell).ceil() as usize + 1).max(1);
        let mut g = Grid {
            x0,
            z0,
            cell,
            nx,
            nz,
            edges: vec![Vec::new(); nx * nz],
            roofs: vec![Vec::new(); nx * nz],
            trees: vec![Vec::new(); nx * nz],
            top: vec![0.0; nx * nz],
            max_top: 0.0,
        };
        let cells_of = |g: &Grid, ax: f64, az: f64, bx: f64, bz: f64| {
            let i0 = ((ax - g.x0) / g.cell).floor().max(0.0) as usize;
            let i1 = (((bx - g.x0) / g.cell).floor() as usize).min(g.nx - 1);
            let j0 = ((az - g.z0) / g.cell).floor().max(0.0) as usize;
            let j1 = (((bz - g.z0) / g.cell).floor() as usize).min(g.nz - 1);
            (i0, i1, j0, j1)
        };
        for (ei, e) in edges.iter().enumerate() {
            let h = buildings[e.building as usize].max.y as f32;
            // Walk the edge in small steps so a long diagonal edge only
            // lands in the cells it really crosses, not its whole bbox.
            let steps = ((e.len / (cell * 0.5)).ceil() as usize).max(1);
            let mut last = usize::MAX;
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let x = e.ax + (e.bx - e.ax) * t;
                let z = e.az + (e.bz - e.az) * t;
                let (i0, i1, j0, j1) = cells_of(&g, x - 0.05, z - 0.05, x + 0.05, z + 0.05);
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        let c = j * nx + i;
                        if c == last || g.edges[c].last() == Some(&(ei as u32)) {
                            continue;
                        }
                        if !g.edges[c].contains(&(ei as u32)) {
                            g.edges[c].push(ei as u32);
                        }
                        g.top[c] = g.top[c].max(h);
                        last = c;
                    }
                }
            }
        }
        for (bi, b) in buildings.iter().enumerate() {
            let (i0, i1, j0, j1) = cells_of(&g, b.min.x, b.min.z, b.max.x, b.max.z);
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let c = j * nx + i;
                    // Only cells the footprint actually reaches carry its roof.
                    let cx0 = g.x0 + i as f64 * cell;
                    let cz0 = g.z0 + j as f64 * cell;
                    let touches = b.contains(cx0 + cell * 0.5, cz0 + cell * 0.5)
                        || b.contains(cx0, cz0)
                        || b.contains(cx0 + cell, cz0)
                        || b.contains(cx0, cz0 + cell)
                        || b.contains(cx0 + cell, cz0 + cell)
                        || !g.edges[c].is_empty() && g.edges[c].iter().any(|&e| edges[e as usize].building == bi as u32);
                    if touches {
                        g.roofs[c].push(bi as u32);
                        g.top[c] = g.top[c].max(b.max.y as f32);
                    }
                }
            }
        }
        for (ti, t) in trees.iter().enumerate() {
            let (i0, i1, j0, j1) = cells_of(&g, t.x - t.radius, t.z - t.radius, t.x + t.radius, t.z + t.radius);
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let c = j * nx + i;
                    g.trees[c].push(ti as u32);
                    g.top[c] = g.top[c].max(t.height as f32);
                }
            }
        }
        g.max_top = g.top.iter().cloned().fold(0.0, f32::max);
        g
    }
}

pub struct World {
    pub buildings: Vec<Building>,
    pub edges: Vec<Edge>,
    pub roads: Vec<Road>,
    pub lamps: Vec<StreetLamp>,
    pub green_areas: Vec<GreenArea>,
    pub trees: Vec<Tree>,
    pub places: Vec<PlaceName>,
    pub road_graph: crate::roadgraph::RoadGraph,
    pub grid: Grid,
    pub ground: Option<GroundMap>,
    pub traffic: Option<crate::traffic::Traffic>,
    /// Generated city round the surveyed extract.
    pub substrate: Option<crate::substrate::Substrate>,
    pub lat0: f64,
    pub lon0: f64,
    pub block_size: f64,
    pub street_width: f64,
    /// True for the infinite hashed placeholder city.
    pub procedural: bool,
    /// Bumped whenever the geometry changes, so the renderer knows to
    /// start its accumulated picture over.
    pub generation: u64,
    seed: u64,
    centered_on: (i64, i64),
}

pub fn hash2(seed: u64, x: i64, z: i64) -> u64 {
    let mut h = seed ^ (x as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ (z as u64).wrapping_mul(0xC2B2AE3D27D4EB4F);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51AFD7ED558CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CEB9FE1A85EC53);
    h ^= h >> 33;
    h
}

/// How many blocks out the procedural city is generated around the camera.
const GEN_RADIUS_BLOCKS: i64 = 22;

pub fn edges_of(buildings: &[Building]) -> Vec<Edge> {
    let mut edges = Vec::new();
    for (bi, b) in buildings.iter().enumerate() {
        for ring in &b.rings {
            let n = ring.len();
            let mut u = 0.0;
            for i in 0..n {
                let (ax, az) = ring[i];
                let (bx, bz) = ring[(i + 1) % n];
                let len = ((bx - ax).powi(2) + (bz - az).powi(2)).sqrt();
                if len < 1e-6 {
                    continue;
                }
                edges.push(Edge { ax, az, bx, bz, building: bi as u32, u0: u, len });
                u += len;
            }
        }
    }
    edges
}

impl World {
    /// An unbounded deterministic city of hashed blocks, regenerated round
    /// the camera as it walks.
    pub fn new(seed: u64) -> Self {
        let mut world = World {
            buildings: Vec::new(),
            edges: Vec::new(),
            roads: Vec::new(),
            lamps: Vec::new(),
            green_areas: Vec::new(),
            trees: Vec::new(),
            places: Vec::new(),
            road_graph: crate::roadgraph::RoadGraph { nodes: Vec::new(), signal_junctions: Vec::new() },
            grid: Grid::empty(),
            ground: None,
            traffic: None,
            substrate: None,
            lat0: FALLBACK_LAT,
            lon0: FALLBACK_LON,
            block_size: 24.0,
            street_width: 8.0,
            procedural: true,
            generation: 0,
            seed,
            centered_on: (i64::MIN, i64::MIN),
        };
        world.regenerate_near(Vec3::new(0.0, 0.0, 0.0));
        world
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_osm(
        mut buildings: Vec<Building>,
        roads: Vec<Road>,
        lamps: Vec<StreetLamp>,
        green_areas: Vec<GreenArea>,
        mut trees: Vec<Tree>,
        places: Vec<PlaceName>,
        road_graph: crate::roadgraph::RoadGraph,
        lat0: f64,
        lon0: f64,
    ) -> Self {
        // The ground raster covers the surveyed extract only: build it
        // before the substrate adds its buildings round it.
        let ground = Some(GroundMap::build(&buildings, &roads, &green_areas, &lamps, &road_graph));
        let traffic = crate::traffic::Traffic::build(&roads, &road_graph.signal_junctions);
        let surveyed = buildings.len();
        let substrate = crate::substrate::build(&mut buildings, &mut trees, &roads);
        if let Some(sub) = &substrate {
            log::info!("substrate: {} generated buildings round {} surveyed, heights x{:.2}", buildings.len() - surveyed, surveyed, sub.height_scale);
        }
        let edges = edges_of(&buildings);
        let grid = Grid::build(&buildings, &edges, &trees, 8.0);
        World {
            buildings,
            edges,
            roads,
            lamps,
            green_areas,
            trees,
            places,
            road_graph,
            grid,
            ground,
            traffic,
            substrate,
            lat0,
            lon0,
            block_size: 24.0,
            street_width: 8.0,
            procedural: false,
            generation: 1,
            seed: 0,
            centered_on: (0, 0),
        }
    }

    /// Rebuild the edge list and the grid after `buildings` or `trees`
    /// changed.
    pub fn rebuild_index(&mut self) {
        self.edges = edges_of(&self.buildings);
        self.grid = Grid::build(&self.buildings, &self.edges, &self.trees, 8.0);
        self.generation += 1;
    }

    pub fn green_area_at(&self, x: f64, z: f64) -> Option<&GreenArea> {
        self.green_areas.iter().find(|g| g.contains(x, z))
    }

    #[allow(dead_code)]
    pub fn trees_within(&self, pos: Vec3, radius: f64) -> Vec<&Tree> {
        let r2 = radius * radius;
        self.trees
            .iter()
            .filter(|t| {
                let dx = t.x - pos.x;
                let dz = t.z - pos.z;
                dx * dx + dz * dz <= r2
            })
            .collect()
    }

    pub fn roads_within(&self, pos: Vec3, radius: f64) -> Vec<&Road> {
        let r2 = radius * radius;
        self.roads
            .iter()
            .filter(|r| {
                r.pts.iter().any(|&(x, z)| {
                    let dx = x - pos.x;
                    let dz = z - pos.z;
                    dx * dx + dz * dz <= r2 * 4.0
                })
            })
            .collect()
    }

    /// True if (x, z) is inside a footprint or within `radius` of a wall.
    /// Looks only at the grid cells round the point.
    pub fn point_in_building(&self, x: f64, z: f64, radius: f64) -> bool {
        let g = &self.grid;
        if g.nx == 0 {
            return false;
        }
        let i0 = ((x - radius - g.x0) / g.cell).floor();
        let i1 = ((x + radius - g.x0) / g.cell).floor();
        let j0 = ((z - radius - g.z0) / g.cell).floor();
        let j1 = ((z + radius - g.z0) / g.cell).floor();
        for j in (j0 as i64)..=(j1 as i64) {
            for i in (i0 as i64)..=(i1 as i64) {
                if i < 0 || j < 0 || i as usize >= g.nx || j as usize >= g.nz {
                    continue;
                }
                let c = j as usize * g.nx + i as usize;
                for &bi in &g.roofs[c] {
                    let b = &self.buildings[bi as usize];
                    if b.contains(x, z) || b.edge_distance(x, z) < radius {
                        return true;
                    }
                }
                for &ei in &g.edges[c] {
                    let e = &self.edges[ei as usize];
                    if dist_point_to_segment(x, z, e.ax, e.az, e.bx, e.bz) < radius {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn buildings_within(&self, pos: Vec3, radius: f64) -> Vec<&Building> {
        let r2 = radius * radius;
        self.buildings
            .iter()
            .filter(|b| {
                let cx = pos.x.clamp(b.min.x, b.max.x);
                let cz = pos.z.clamp(b.min.z, b.max.z);
                let dx = pos.x - cx;
                let dz = pos.z - cz;
                dx * dx + dz * dz <= r2
            })
            .collect()
    }

    /// Regenerate the procedural city round the block `pos` is in. No-op
    /// for a loaded city, and while the camera stays in the same block.
    pub fn regenerate_near(&mut self, pos: Vec3) {
        if !self.procedural {
            return;
        }
        let cbx = (pos.x / self.block_size).round() as i64;
        let cbz = (pos.z / self.block_size).round() as i64;
        if (cbx, cbz) == self.centered_on {
            return;
        }
        // Only rebuild once the camera is a few blocks from the last centre:
        // the generated radius is far bigger than that, and a rebuild resets
        // the accumulated picture.
        if self.centered_on.0 != i64::MIN
            && (cbx - self.centered_on.0).abs() < 4
            && (cbz - self.centered_on.1).abs() < 4
        {
            return;
        }
        self.centered_on = (cbx, cbz);

        let footprint = self.block_size - self.street_width;
        self.buildings.clear();
        self.trees.clear();
        for dx in -GEN_RADIUS_BLOCKS..=GEN_RADIUS_BLOCKS {
            for dz in -GEN_RADIUS_BLOCKS..=GEN_RADIUS_BLOCKS {
                let bx = cbx + dx;
                let bz = cbz + dz;
                let cx = bx as f64 * self.block_size;
                let cz = bz as f64 * self.block_size;
                let h = hash2(self.seed, bx, bz);
                if bx == 0 && bz == 0 || h % 7 == 0 {
                    // An open square with a few trees.
                    for k in 0..4u64 {
                        let hh = hash2(h, k as i64, 7);
                        let ox = ((hh % 1000) as f64 / 1000.0 - 0.5) * footprint * 0.7;
                        let oz = (((hh >> 10) % 1000) as f64 / 1000.0 - 0.5) * footprint * 0.7;
                        self.trees.push(Tree { x: cx + ox, z: cz + oz, radius: 2.2, height: 6.5 });
                    }
                    continue;
                }
                // Each block holds one to four buildings side by side.
                let split = 1 + (h >> 8) % 3;
                let lo = -footprint * 0.5;
                for k in 0..split {
                    let hk = hash2(h, k as i64, 1);
                    let a = lo + footprint * k as f64 / split as f64;
                    let b = lo + footprint * (k + 1) as f64 / split as f64;
                    let tall = (hk % 100) as f64 / 100.0;
                    let height = 6.0 + tall * tall * 70.0;
                    let (x0, x1, z0, z1) = if h & 1 == 0 {
                        (cx + a, cx + b - 0.3, cz - footprint * 0.5, cz + footprint * 0.5)
                    } else {
                        (cx - footprint * 0.5, cx + footprint * 0.5, cz + a, cz + b - 0.3)
                    };
                    let material = [Material::Stone, Material::Glass, Material::Brick, Material::Concrete, Material::Glass][(hk >> 12) as usize % 5];
                    let color = crate::osm::tint(crate::osm::material_tone(material), x0, z0);
                    self.buildings.push(Building {
                        rings: Building::rect(x0, z0, x1, z1, height),
                        min: Vec3::new(x0, 0.0, z0),
                        max: Vec3::new(x1, height, z1),
                        color,
                        roof: crate::osm::roof_tone(color),
                        material,
                        floor_h: 3.4,
                        name: None,
                        seed: hk as u32,
                        simulated: false,
                    });
                }
            }
        }
        self.rebuild_index();
    }
}

pub fn closest_point_on_segment(px: f64, pz: f64, ax: f64, az: f64, bx: f64, bz: f64) -> (f64, f64) {
    let dx = bx - ax;
    let dz = bz - az;
    let len2 = dx * dx + dz * dz;
    if len2 < 1e-9 {
        return (ax, az);
    }
    let t = (((px - ax) * dx + (pz - az) * dz) / len2).clamp(0.0, 1.0);
    (ax + dx * t, az + dz * t)
}

pub fn dist_point_to_segment(px: f64, pz: f64, ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    let (cx, cz) = closest_point_on_segment(px, pz, ax, az, bx, bz);
    ((px - cx).powi(2) + (pz - cz).powi(2)).sqrt()
}
