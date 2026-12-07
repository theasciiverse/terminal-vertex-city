//! Generated city past the edge of the map, as in Vertex City's
//! `world/composite.js`: the surveyed extract stands in the middle of a
//! plausible, deterministic substrate, so the city does not end at a cliff a
//! few hundred metres from wherever you stand. Nothing is fetched for it.
//!
//! The substrate's streets run on a grid turned to the extract's dominant
//! street bearing, its heights follow the extract's own skyline (its 90th
//! percentile, so one tower does not raise a county), and it thins out with
//! distance. Every generated building is marked `simulated`, so the
//! wireframe view can draw where the survey ends.

use crate::math::Vec3;
use crate::osm;
use crate::world::{hash2, Building, Material, Road, Tree};

/// Block pitch and street width of the generated grid, in metres.
pub const BLOCK: f64 = 76.0;
pub const STREET: f64 = 16.0;
/// How far past the extract buildings are generated.
const REACH: f64 = 1500.0;
/// The generator's own 90th-percentile height (6 + 0.9^2 * 70).
const OWN_P90: f64 = 62.7;

pub struct Substrate {
    /// The grid's bearing: unit vectors of its two axes in world x/z.
    pub ux: f64,
    pub uz: f64,
    /// Grid origin (the extract's centre).
    pub ox: f64,
    pub oz: f64,
    /// The surveyed rectangle, world metres.
    pub min: (f64, f64),
    pub max: (f64, f64),
    pub height_scale: f64,
}

impl Substrate {
    /// Grid coordinates of a world point.
    #[inline]
    pub fn to_grid(&self, x: f64, z: f64) -> (f64, f64) {
        let (dx, dz) = (x - self.ox, z - self.oz);
        (dx * self.ux + dz * self.uz, -dx * self.uz + dz * self.ux)
    }

    #[inline]
    pub fn to_world(&self, u: f64, v: f64) -> (f64, f64) {
        (self.ox + u * self.ux - v * self.uz, self.oz + u * self.uz + v * self.ux)
    }

    /// Distance from a point to the surveyed rectangle (0 inside).
    pub fn distance(&self, x: f64, z: f64) -> f64 {
        let dx = (self.min.0 - x).max(x - self.max.0).max(0.0);
        let dz = (self.min.1 - z).max(z - self.max.1).max(0.0);
        (dx * dx + dz * dz).sqrt()
    }
}

/// The bearing streets in the extract mostly run along, folded into
/// 0..90 degrees: a length-weighted histogram of segment angles.
fn dominant_bearing(roads: &[Road]) -> f64 {
    let mut bins = [0f64; 90];
    for r in roads {
        for w in r.pts.windows(2) {
            let (dx, dz) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
            let len = (dx * dx + dz * dz).sqrt();
            if len < 1.0 {
                continue;
            }
            let a = dz.atan2(dx).to_degrees().rem_euclid(90.0);
            bins[(a as usize).min(89)] += len;
        }
    }
    // Smooth over the circular histogram, then take the peak.
    let mut best = (0.0, 0usize);
    for i in 0..90 {
        let s: f64 = (-3i32..=3).map(|k| bins[(i as i32 + k).rem_euclid(90) as usize]).sum();
        if s > best.0 {
            best = (s, i);
        }
    }
    (best.1 as f64 + 0.5).to_radians()
}

/// Build the substrate around an extract and append its buildings and trees.
pub fn build(buildings: &mut Vec<Building>, trees: &mut Vec<Tree>, roads: &[Road]) -> Option<Substrate> {
    let mut min = (f64::INFINITY, f64::INFINITY);
    let mut max = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut grow = |x: f64, z: f64| {
        min = (min.0.min(x), min.1.min(z));
        max = (max.0.max(x), max.1.max(z));
    };
    for b in buildings.iter() {
        grow(b.min.x, b.min.z);
        grow(b.max.x, b.max.z);
    }
    for r in roads {
        for &(x, z) in &r.pts {
            grow(x, z);
        }
    }
    if !min.0.is_finite() {
        return None;
    }

    let mut heights: Vec<f64> = buildings.iter().map(|b| b.max.y).filter(|&h| h > 0.5).collect();
    let height_scale = if heights.len() < 40 {
        1.0
    } else {
        heights.sort_by(|a, b| a.total_cmp(b));
        (heights[heights.len() * 9 / 10] / OWN_P90).clamp(0.12, 2.2)
    };

    let a = dominant_bearing(roads);
    let sub = Substrate {
        ux: a.cos(),
        uz: a.sin(),
        ox: (min.0 + max.0) * 0.5,
        oz: (min.1 + max.1) * 0.5,
        min,
        max,
        height_scale,
    };

    // Every block whose square clears the extract (with a margin) and lies
    // within reach of it.
    let half = (max.0 - min.0).hypot(max.1 - min.1) * 0.5 + REACH;
    let n = (half / BLOCK).ceil() as i64;
    let foot = BLOCK - STREET;
    let seed = 0x5eed_c17e_u64;
    for bu in -n..=n {
        for bv in -n..=n {
            let (cu, cv) = (bu as f64 * BLOCK, bv as f64 * BLOCK);
            let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(su, sv)| sub.to_world(cu + su * BLOCK * 0.5, cv + sv * BLOCK * 0.5));
            let margin = 8.0;
            if corners.iter().any(|&(x, z)| x > min.0 - margin && x < max.0 + margin && z > min.1 - margin && z < max.1 + margin) {
                continue;
            }
            let (cx, cz) = sub.to_world(cu, cv);
            let d = sub.distance(cx, cz);
            if d > REACH {
                continue;
            }
            let h = hash2(seed, bu, bv);
            let fall = 1.0 - d / REACH;
            let r01 = |k: u64| (hash2(h, k as i64, 3) % 10_000) as f64 / 10_000.0;
            // A park now and then, more of them as the city thins.
            if h % 9 == 0 || r01(9) > 0.25 + 0.75 * fall {
                if r01(8) < 0.6 {
                    for k in 0..5u64 {
                        let (ou, ov) = ((r01(20 + k) - 0.5) * foot * 0.8, (r01(40 + k) - 0.5) * foot * 0.8);
                        let (x, z) = sub.to_world(cu + ou, cv + ov);
                        let size = 0.8 + r01(60 + k) * 0.5;
                        trees.push(Tree { x, z, radius: 2.4 * size, height: 7.0 * size });
                    }
                }
                continue;
            }
            // One to four buildings across the block, set back a little.
            let split = 1 + (h >> 8) % 4;
            let along_u = h & 1 == 0;
            let lo = -foot * 0.5;
            for k in 0..split {
                let hk = hash2(h, k as i64, 1);
                let s0 = lo + foot * k as f64 / split as f64;
                let s1 = lo + foot * (k + 1) as f64 / split as f64 - 0.4;
                let depth = foot * (0.55 + 0.45 * ((hk >> 20) % 100) as f64 / 100.0);
                let (u0, u1, v0, v1) = if along_u {
                    (cu + s0, cu + s1, cv - foot * 0.5, cv - foot * 0.5 + depth)
                } else {
                    (cu - foot * 0.5, cu - foot * 0.5 + depth, cv + s0, cv + s1)
                };
                let tall = (hk % 100) as f64 / 100.0;
                let height = ((6.0 + tall * tall * 70.0) * height_scale * (0.35 + 0.65 * fall)).max(4.0);
                let ring: Vec<(f64, f64)> = [(u0, v0), (u1, v0), (u1, v1), (u0, v1)].iter().map(|&(u, v)| sub.to_world(u, v)).collect();
                let (mut bmin, mut bmax) = (Vec3::new(f64::INFINITY, 0.0, f64::INFINITY), Vec3::new(f64::NEG_INFINITY, height, f64::NEG_INFINITY));
                for &(x, z) in &ring {
                    bmin.x = bmin.x.min(x);
                    bmin.z = bmin.z.min(z);
                    bmax.x = bmax.x.max(x);
                    bmax.z = bmax.z.max(z);
                }
                let material = [Material::Stone, Material::Glass, Material::Brick, Material::Concrete, Material::Brick, Material::Glass][(hk >> 12) as usize % 6];
                let color = osm::tint(osm::material_tone(material), bmin.x, bmin.z);
                buildings.push(Building {
                    rings: vec![ring],
                    min: bmin,
                    max: bmax,
                    color,
                    roof: osm::roof_tone(color),
                    material,
                    floor_h: 3.4,
                    name: None,
                    seed: hk as u32,
                    simulated: true,
                });
            }
        }
    }
    Some(sub)
}

/// Ground material of the generated streets at a world point (ground.rs
/// material ids).
pub fn ground_at(sub: &Substrate, x: f64, z: f64) -> u8 {
    use crate::ground::*;
    let (u, v) = sub.to_grid(x, z);
    let bs = BLOCK;
    let half = STREET * 0.5;
    let fu = bs / 2.0 - (u.rem_euclid(bs) - bs / 2.0).abs();
    let fv = bs / 2.0 - (v.rem_euclid(bs) - bs / 2.0).abs();
    let d = fu.min(fv);
    if d < half - 3.0 {
        let along = if fu < fv { v } else { u };
        if d < 0.1 && along.rem_euclid(9.0) < 3.0 && fu.max(fv) > half {
            G_LANE
        } else {
            G_ROAD
        }
    } else if d < half - 2.7 {
        G_CURB
    } else if d < half {
        G_SIDEWALK
    } else {
        G_PLAZA
    }
}

/// Street-lamp light on the generated streets: lamps every 24 m down both
/// sides.
pub fn lamp_at(sub: &Substrate, x: f64, z: f64) -> f32 {
    let (u, v) = sub.to_grid(x, z);
    let bs = BLOCK;
    let fu = bs / 2.0 - (u.rem_euclid(bs) - bs / 2.0).abs();
    let fv = bs / 2.0 - (v.rem_euclid(bs) - bs / 2.0).abs();
    let (d, along) = if fu < fv { (fu, v) } else { (fv, u) };
    let a = (along.rem_euclid(24.0) - 12.0).abs();
    let across = (d - (STREET * 0.5 - 0.6)).abs();
    let r = (a * a + across * across).sqrt();
    let f = (1.0 - r / 11.0).max(0.0) as f32;
    f * f
}
