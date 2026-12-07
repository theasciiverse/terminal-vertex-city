//! Ray casting against the world: walls (extruded footprint edges), roofs,
//! tree canopies and trunks, and the ground plane, by a 2D DDA through the
//! world's grid.

use crate::math::Vec3;
use crate::world::World;

#[derive(Clone, Copy, Debug)]
pub enum Surface {
    /// A wall: the edge, and how far along its ring the hit is.
    Wall { edge: u32, u: f64 },
    Roof(u32),
    Canopy(u32),
    #[allow(dead_code)]
    Trunk(u32),
    Ground,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub t: f64,
    pub pos: Vec3,
    pub normal: Vec3,
    pub surface: Surface,
}

const EPS: f64 = 1e-4;

/// Nearest hit along `o + t d` (d unit length) up to `tmax`, the ground
/// plane included.
pub fn trace(world: &World, o: Vec3, d: Vec3, tmax: f64) -> Option<Hit> {
    let mut tmax = tmax;
    let mut ground = None;
    if d.y < -1e-9 && o.y > 0.0 {
        let tg = -o.y / d.y;
        if tg < tmax {
            tmax = tg;
            ground = Some(tg);
        }
    }
    if let Some(h) = walk(world, o, d, tmax, false) {
        return Some(h);
    }
    ground.map(|t| Hit { t, pos: o + d * t, normal: Vec3::new(0.0, 1.0, 0.0), surface: Surface::Ground })
}

/// True if anything (but the ground) lies along the ray before `tmax`.
pub fn occluded(world: &World, o: Vec3, d: Vec3, tmax: f64) -> bool {
    walk(world, o, d, tmax, true).is_some()
}

#[inline]
fn cross2(ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    ax * bz - az * bx
}

fn walk(world: &World, o: Vec3, d: Vec3, tmax: f64, any: bool) -> Option<Hit> {
    let g = &world.grid;
    if g.nx == 0 {
        return None;
    }
    let gx1 = g.x0 + g.nx as f64 * g.cell;
    let gz1 = g.z0 + g.nz as f64 * g.cell;
    // Clip to the grid.
    let mut t0: f64 = 0.0;
    let mut t1 = tmax;
    for (oo, dd, lo, hi) in [(o.x, d.x, g.x0, gx1), (o.z, d.z, g.z0, gz1)] {
        if dd.abs() < 1e-12 {
            if oo < lo || oo > hi {
                return None;
            }
        } else {
            let a = (lo - oo) / dd;
            let b = (hi - oo) / dd;
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
    }
    if t0 >= t1 {
        return None;
    }
    let sx = o.x + d.x * (t0 + 1e-7);
    let sz = o.z + d.z * (t0 + 1e-7);
    let mut i = (((sx - g.x0) / g.cell).floor() as i64).clamp(0, g.nx as i64 - 1);
    let mut j = (((sz - g.z0) / g.cell).floor() as i64).clamp(0, g.nz as i64 - 1);
    let step_i: i64 = if d.x > 0.0 { 1 } else { -1 };
    let step_j: i64 = if d.z > 0.0 { 1 } else { -1 };
    let dt_i = if d.x.abs() > 1e-12 { g.cell / d.x.abs() } else { f64::INFINITY };
    let dt_j = if d.z.abs() > 1e-12 { g.cell / d.z.abs() } else { f64::INFINITY };
    let mut tn_i = if d.x.abs() > 1e-12 {
        let edge = g.x0 + (i + if step_i > 0 { 1 } else { 0 }) as f64 * g.cell;
        (edge - o.x) / d.x
    } else {
        f64::INFINITY
    };
    let mut tn_j = if d.z.abs() > 1e-12 {
        let edge = g.z0 + (j + if step_j > 0 { 1 } else { 0 }) as f64 * g.cell;
        (edge - o.z) / d.z
    } else {
        f64::INFINITY
    };

    let mut best_t = t1;
    let mut best: Option<Hit> = None;
    let mut t_cur = t0;
    loop {
        let c = j as usize * g.nx + i as usize;
        let t_exit = tn_i.min(tn_j).min(t1);
        let y0 = o.y + d.y * t_cur;
        let y1 = o.y + d.y * t_exit;
        if y0.min(y1) <= g.top[c] as f64 {
            for &ei in &g.edges[c] {
                let e = &world.edges[ei as usize];
                let ex = e.bx - e.ax;
                let ez = e.bz - e.az;
                let den = cross2(d.x, d.z, ex, ez);
                if den.abs() < 1e-12 {
                    continue;
                }
                let wx = e.ax - o.x;
                let wz = e.az - o.z;
                let t = cross2(wx, wz, ex, ez) / den;
                if t <= EPS || t >= best_t {
                    continue;
                }
                let s = cross2(wx, wz, d.x, d.z) / den;
                if !(0.0..=1.0).contains(&s) {
                    continue;
                }
                let y = o.y + d.y * t;
                let b = &world.buildings[e.building as usize];
                if y < 0.0 || y > b.max.y {
                    continue;
                }
                let mut n = Vec3::new(ez, 0.0, -ex).normalize();
                if n.dot(d) > 0.0 {
                    n = n * -1.0;
                }
                best_t = t;
                best = Some(Hit { t, pos: o + d * t, normal: n, surface: Surface::Wall { edge: ei, u: e.u0 + s * e.len } });
                if any {
                    return best;
                }
            }
            if d.y < -1e-9 {
                for &bi in &g.roofs[c] {
                    let b = &world.buildings[bi as usize];
                    if o.y <= b.max.y {
                        continue;
                    }
                    let t = (b.max.y - o.y) / d.y;
                    if t <= EPS || t >= best_t {
                        continue;
                    }
                    let p = o + d * t;
                    if b.contains(p.x, p.z) {
                        best_t = t;
                        best = Some(Hit { t, pos: p, normal: Vec3::new(0.0, 1.0, 0.0), surface: Surface::Roof(bi) });
                        if any {
                            return best;
                        }
                    }
                }
            }
            for &ti in &g.trees[c] {
                let tr = &world.trees[ti as usize];
                let centre = Vec3::new(tr.x, tr.height - tr.radius, tr.z);
                let oc = o - centre;
                let bq = oc.dot(d);
                let cq = oc.mag2() - tr.radius * tr.radius;
                let disc = bq * bq - cq;
                if disc > 0.0 {
                    let t = -bq - disc.sqrt();
                    if t > EPS && t < best_t {
                        let p = o + d * t;
                        best_t = t;
                        best = Some(Hit { t, pos: p, normal: (p - centre) / tr.radius, surface: Surface::Canopy(ti) });
                        if any {
                            return best;
                        }
                    }
                }
                // The trunk: a thin vertical cylinder under the canopy.
                let r = 0.18;
                let ox = o.x - tr.x;
                let oz = o.z - tr.z;
                let a2 = d.x * d.x + d.z * d.z;
                if a2 > 1e-12 {
                    let b2 = ox * d.x + oz * d.z;
                    let c2 = ox * ox + oz * oz - r * r;
                    let disc = b2 * b2 - a2 * c2;
                    if disc > 0.0 {
                        let t = (-b2 - disc.sqrt()) / a2;
                        let y = o.y + d.y * t;
                        if t > EPS && t < best_t && y >= 0.0 && y <= tr.height - tr.radius {
                            let p = o + d * t;
                            best_t = t;
                            best = Some(Hit {
                                t,
                                pos: p,
                                normal: Vec3::new(p.x - tr.x, 0.0, p.z - tr.z).normalize(),
                                surface: Surface::Trunk(ti),
                            });
                            if any {
                                return best;
                            }
                        }
                    }
                }
            }
        }
        if best.is_some() && best_t <= t_exit {
            return best;
        }
        if t_exit >= t1 {
            return best;
        }
        // A ray climbing above everything in the grid can stop.
        if d.y > 0.0 && y1 > g.max_top as f64 {
            return best;
        }
        t_cur = t_exit;
        if tn_i < tn_j {
            i += step_i;
            tn_i += dt_i;
            if i < 0 || i >= g.nx as i64 {
                return best;
            }
        } else {
            j += step_j;
            tn_j += dt_j;
            if j < 0 || j >= g.nz as i64 {
                return best;
            }
        }
    }
}
