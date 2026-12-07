//! The ground of a loaded city, baked once into a raster at half a metre a
//! texel: what surface each spot is (asphalt, sidewalk, lane paint,
//! crossing, grass, water ...), how much street-lamp light falls on it at
//! night, and how much the nearby walls shade it. The renderer looks a
//! ground hit up here in one step instead of measuring it against every
//! road.

use crate::roadgraph::RoadGraph;
use crate::world::{Building, GreenArea, GreenKind, Road, StreetLamp};

pub const G_PLAZA: u8 = 0;
pub const G_SIDEWALK: u8 = 1;
pub const G_ROAD: u8 = 2;
pub const G_LANE: u8 = 3;
pub const G_CROSS: u8 = 4;
pub const G_PARK: u8 = 5;
pub const G_FOREST: u8 = 6;
pub const G_WATER: u8 = 7;
pub const G_PATH: u8 = 8;
pub const G_CURB: u8 = 9;

pub struct GroundMap {
    pub x0: f64,
    pub z0: f64,
    pub res: f64,
    pub w: usize,
    pub h: usize,
    pub mat: Vec<u8>,
    /// Street-lamp light, 0..255.
    pub light: Vec<u8>,
    /// Openness: 255 in the open, lower close to a wall.
    pub ao: Vec<u8>,
    /// Surface colour, as a mip pyramid (level 0 at `res`), stored as
    /// the square root of linear light.
    mips: Vec<(usize, usize, Vec<[u8; 3]>)>,
}

impl GroundMap {
    pub fn build(buildings: &[Building], roads: &[Road], greens: &[GreenArea], lamps: &[StreetLamp], graph: &RoadGraph) -> Self {
        let mut min_x = f64::INFINITY;
        let mut min_z = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_z = f64::NEG_INFINITY;
        let mut grow = |x: f64, z: f64| {
            min_x = min_x.min(x);
            min_z = min_z.min(z);
            max_x = max_x.max(x);
            max_z = max_z.max(z);
        };
        for b in buildings {
            grow(b.min.x, b.min.z);
            grow(b.max.x, b.max.z);
        }
        for r in roads {
            for &(x, z) in &r.pts {
                grow(x, z);
            }
        }
        if buildings.is_empty() && roads.is_empty() {
            grow(-10.0, -10.0);
            grow(10.0, 10.0);
        }
        let res = 0.5;
        let margin = 20.0;
        // Keep the raster to a sane size whatever the extract.
        let span = (max_x - min_x).max(max_z - min_z) + 2.0 * margin;
        let res = if span / res > 6000.0 { span / 6000.0 } else { res };
        let x0 = min_x - margin;
        let z0 = min_z - margin;
        let w = ((max_x - min_x + 2.0 * margin) / res).ceil() as usize + 1;
        let h = ((max_z - min_z + 2.0 * margin) / res).ceil() as usize + 1;
        let mut g = GroundMap { x0, z0, res, w, h, mat: vec![G_PLAZA; w * h], light: vec![0; w * h], ao: vec![255; w * h], mips: Vec::new() };

        for a in greens {
            let m = match a.kind {
                GreenKind::Park => G_PARK,
                GreenKind::Forest => G_FOREST,
                GreenKind::Water => G_WATER,
            };
            g.fill_poly(&a.rings, m);
        }
        // Sidewalks first, as a wider band round each carriageway, then the
        // footways, then the carriageways on top, then their paint.
        for r in roads.iter().filter(|r| r.drivable) {
            g.stroke(&r.pts, r.width + 6.0, G_SIDEWALK, false);
        }
        for r in roads.iter().filter(|r| r.drivable) {
            g.stroke(&r.pts, r.width + 0.6, G_CURB, false);
        }
        for r in roads.iter().filter(|r| !r.drivable) {
            g.stroke(&r.pts, r.width.min(3.0), G_PATH, true);
        }
        for r in roads.iter().filter(|r| r.drivable) {
            g.stroke(&r.pts, r.width, G_ROAD, false);
        }
        for r in roads.iter().filter(|r| r.drivable && r.width >= 8.0) {
            g.dashes(&r.pts, 0.18, 3.0, 6.0);
        }
        // Zebra crossings across every approach of a signalled junction.
        // OSM often maps one intersection as several signal nodes: paint
        // each intersection's crossings once.
        let mut done: Vec<(f64, f64)> = Vec::new();
        for jn in &graph.signal_junctions {
            if done.iter().any(|&(x, z)| (x - jn.x).powi(2) + (z - jn.z).powi(2) < 18.0 * 18.0) {
                continue;
            }
            done.push((jn.x, jn.z));
            for a in &jn.approaches {
                let width = roads_width_near(roads, jn.x, jn.z).unwrap_or(10.0);
                let d = width * 0.5 + 2.2;
                let cx = jn.x + a.dx * d;
                let cz = jn.z + a.dz * d;
                let (px, pz) = (-a.dz, a.dx);
                let half = width * 0.5;
                let mut s = -half;
                while s < half {
                    let ax = cx + px * s;
                    let az = cz + pz * s;
                    let bx = ax + a.dx * 3.0;
                    let bz = az + a.dz * 3.0;
                    g.stroke_if(&[(ax - a.dx * 1.5, az - a.dz * 1.5), (bx - a.dx * 1.5, bz - a.dz * 1.5)], 0.5, G_CROSS, G_ROAD);
                    s += 1.0;
                }
            }
        }
        // Lamp light, a soft pool round each lamp.
        let radius: f64 = 11.0;
        let rt = (radius / g.res).ceil() as i64;
        for l in lamps {
            let (ci, cj) = g.texel(l.x, l.z);
            for dj in -rt..=rt {
                for di in -rt..=rt {
                    let (i, j) = (ci + di, cj + dj);
                    if i < 0 || j < 0 || i as usize >= g.w || j as usize >= g.h {
                        continue;
                    }
                    let d = ((di * di + dj * dj) as f64).sqrt() * g.res;
                    if d > radius {
                        continue;
                    }
                    let f = 1.0 - d / radius;
                    let add = (f * f * 255.0) as u16;
                    let k = j as usize * g.w + i as usize;
                    g.light[k] = (g.light[k] as u16 + add).min(255) as u8;
                }
            }
        }
        // Contact shade: footprints, blurred outwards.
        let mut mask = vec![0f32; w * h];
        for b in buildings {
            let (i0, j0) = g.texel(b.min.x, b.min.z);
            let (i1, j1) = g.texel(b.max.x, b.max.z);
            for j in j0.max(0)..=j1.min(h as i64 - 1) {
                for i in i0.max(0)..=i1.min(w as i64 - 1) {
                    let x = g.x0 + (i as f64 + 0.5) * g.res;
                    let z = g.z0 + (j as f64 + 0.5) * g.res;
                    if b.contains(x, z) {
                        mask[j as usize * w + i as usize] = 1.0;
                    }
                }
            }
        }
        let r = (2.5 / g.res).round().max(1.0) as usize;
        let blurred = box_blur(&box_blur(&mask, w, h, r), w, h, r);
        for k in 0..w * h {
            g.ao[k] = ((1.0 - blurred[k] * 0.75).clamp(0.0, 1.0) * 255.0) as u8;
        }
        g.build_mips();
        g
    }

    fn build_mips(&mut self) {
        let enc = |c: [f32; 3]| [(c[0].sqrt() * 255.0) as u8, (c[1].sqrt() * 255.0) as u8, (c[2].sqrt() * 255.0) as u8];
        let mut base = Vec::with_capacity(self.w * self.h);
        for j in 0..self.h {
            for i in 0..self.w {
                let x = self.x0 + (i as f64 + 0.5) * self.res;
                let z = self.z0 + (j as f64 + 0.5) * self.res;
                base.push(enc(crate::shade::ground_albedo(self.mat[j * self.w + i], x, z)));
            }
        }
        let mut levels = vec![(self.w, self.h, base)];
        loop {
            let (pw, ph, prev) = levels.last().unwrap();
            if *pw <= 4 || *ph <= 4 || levels.len() >= 9 {
                break;
            }
            let (nw, nh) = (pw.div_ceil(2), ph.div_ceil(2));
            let mut next = Vec::with_capacity(nw * nh);
            for j in 0..nh {
                for i in 0..nw {
                    let mut acc = [0f32; 3];
                    for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let c = prev[(2 * j + dj).min(ph - 1) * pw + (2 * i + di).min(pw - 1)];
                        for k in 0..3 {
                            let v = c[k] as f32 / 255.0;
                            acc[k] += v * v * 0.25;
                        }
                    }
                    next.push(enc(acc));
                }
            }
            levels.push((nw, nh, next));
        }
        self.mips = levels;
    }

    /// Surface colour at (x, z), averaged over about `foot` metres.
    pub fn albedo(&self, x: f64, z: f64, foot: f64) -> Option<[f32; 3]> {
        let lvl = ((foot / self.res).max(1.0).log2().floor() as usize).min(self.mips.len() - 1);
        let (lw, lh, data) = &self.mips[lvl];
        let s = self.res * (1u64 << lvl) as f64;
        let i = ((x - self.x0) / s).floor();
        let j = ((z - self.z0) / s).floor();
        if i < 0.0 || j < 0.0 || i as usize >= *lw || j as usize >= *lh {
            return None;
        }
        let c = data[j as usize * lw + i as usize];
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            v * v
        };
        Some([f(c[0]), f(c[1]), f(c[2])])
    }

    fn texel(&self, x: f64, z: f64) -> (i64, i64) {
        (((x - self.x0) / self.res).floor() as i64, ((z - self.z0) / self.res).floor() as i64)
    }

    /// Surface, lamp light (0..1) and openness (0..1) at (x, z).
    #[inline]
    pub fn sample(&self, x: f64, z: f64) -> Option<(u8, f32, f32)> {
        let (i, j) = self.texel(x, z);
        if i < 0 || j < 0 || i as usize >= self.w || j as usize >= self.h {
            return None;
        }
        let k = j as usize * self.w + i as usize;
        Some((self.mat[k], self.light[k] as f32 / 255.0, self.ao[k] as f32 / 255.0))
    }

    /// A thick polyline. `over` paints over anything; otherwise grass and
    /// water are left alone (a road band does not pave a park's edge, but
    /// a footway through it shows).
    fn stroke(&mut self, pts: &[(f64, f64)], width: f64, m: u8, over: bool) {
        let hw = width * 0.5;
        for s in pts.windows(2) {
            let (ax, az) = s[0];
            let (bx, bz) = s[1];
            let (i0, j0) = self.texel(ax.min(bx) - hw, az.min(bz) - hw);
            let (i1, j1) = self.texel(ax.max(bx) + hw, az.max(bz) + hw);
            for j in j0.max(0)..=j1.min(self.h as i64 - 1) {
                for i in i0.max(0)..=i1.min(self.w as i64 - 1) {
                    let x = self.x0 + (i as f64 + 0.5) * self.res;
                    let z = self.z0 + (j as f64 + 0.5) * self.res;
                    if crate::world::dist_point_to_segment(x, z, ax, az, bx, bz) <= hw {
                        let k = j as usize * self.w + i as usize;
                        let cur = self.mat[k];
                        if over || !(cur == G_WATER || (cur == G_PARK || cur == G_FOREST) && m == G_SIDEWALK) {
                            self.mat[k] = m;
                        }
                    }
                }
            }
        }
    }

    /// The dashed centre line.
    fn dashes(&mut self, pts: &[(f64, f64)], width: f64, on: f64, period: f64) {
        let mut run = 0.0;
        for s in pts.windows(2) {
            let (ax, az) = s[0];
            let (bx, bz) = s[1];
            let len = ((bx - ax).powi(2) + (bz - az).powi(2)).sqrt();
            if len < 1e-6 {
                continue;
            }
            let mut t = 0.0;
            while t < len {
                let phase = (run + t) % period;
                if phase < on {
                    let e = (t + (on - phase)).min(len);
                    let p0 = (ax + (bx - ax) * t / len, az + (bz - az) * t / len);
                    let p1 = (ax + (bx - ax) * e / len, az + (bz - az) * e / len);
                    // Only over asphalt: no paint across a crossing street's sidewalk.
                    self.stroke_if(&[p0, p1], width, G_LANE, G_ROAD);
                    t = e;
                } else {
                    t += period - phase;
                }
            }
            run += len;
        }
    }

    fn stroke_if(&mut self, pts: &[(f64, f64)], width: f64, m: u8, only_on: u8) {
        let hw = width * 0.5;
        for s in pts.windows(2) {
            let (ax, az) = s[0];
            let (bx, bz) = s[1];
            let (i0, j0) = self.texel(ax.min(bx) - hw, az.min(bz) - hw);
            let (i1, j1) = self.texel(ax.max(bx) + hw, az.max(bz) + hw);
            for j in j0.max(0)..=j1.min(self.h as i64 - 1) {
                for i in i0.max(0)..=i1.min(self.w as i64 - 1) {
                    let x = self.x0 + (i as f64 + 0.5) * self.res;
                    let z = self.z0 + (j as f64 + 0.5) * self.res;
                    let k = j as usize * self.w + i as usize;
                    if self.mat[k] == only_on && crate::world::dist_point_to_segment(x, z, ax, az, bx, bz) <= hw {
                        self.mat[k] = m;
                    }
                }
            }
        }
    }

    /// Scanline fill, even-odd over all rings.
    fn fill_poly(&mut self, rings: &[Vec<(f64, f64)>], m: u8) {
        let (mut zmin, mut zmax) = (f64::INFINITY, f64::NEG_INFINITY);
        for r in rings {
            for &(_, z) in r {
                zmin = zmin.min(z);
                zmax = zmax.max(z);
            }
        }
        let (_, j0) = self.texel(0.0, zmin);
        let (_, j1) = self.texel(0.0, zmax);
        let mut xs = Vec::new();
        for j in j0.max(0)..=j1.min(self.h as i64 - 1) {
            let z = self.z0 + (j as f64 + 0.5) * self.res;
            xs.clear();
            for r in rings {
                let n = r.len();
                for i in 0..n {
                    let (ax, az) = r[i];
                    let (bx, bz) = r[(i + 1) % n];
                    if (az > z) != (bz > z) {
                        xs.push(ax + (z - az) / (bz - az) * (bx - ax));
                    }
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for p in xs.chunks(2) {
                if p.len() < 2 {
                    break;
                }
                let (i0, _) = self.texel(p[0], z);
                let (i1, _) = self.texel(p[1], z);
                for i in i0.max(0)..=i1.min(self.w as i64 - 1) {
                    self.mat[j as usize * self.w + i as usize] = m;
                }
            }
        }
    }
}

fn roads_width_near(roads: &[Road], x: f64, z: f64) -> Option<f64> {
    let mut best: Option<(f64, f64)> = None;
    for r in roads.iter().filter(|r| r.drivable) {
        for s in r.pts.windows(2) {
            let d = crate::world::dist_point_to_segment(x, z, s[0].0, s[0].1, s[1].0, s[1].1);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, r.width));
            }
        }
    }
    best.filter(|(d, _)| *d < 3.0).map(|(_, w)| w)
}

fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0f32; w * h];
    let norm = 1.0 / (2 * r + 1) as f32;
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let mut acc = 0.0;
        for x in 0..=r.min(w - 1) {
            acc += row[x];
        }
        for x in 0..w {
            tmp[y * w + x] = acc * norm;
            if x + r + 1 < w {
                acc += row[x + r + 1];
            }
            if x >= r {
                acc -= row[x - r];
            }
        }
    }
    let mut out = vec![0f32; w * h];
    for x in 0..w {
        let mut acc = 0.0;
        for y in 0..=r.min(h - 1) {
            acc += tmp[y * w + x];
        }
        for y in 0..h {
            out[y * w + x] = acc * norm;
            if y + r + 1 < h {
                acc += tmp[(y + r + 1) * w + x];
            }
            if y >= r {
                acc -= tmp[(y - r) * w + x];
            }
        }
    }
    out
}
