//! Shading, in linear light: a real sun with shadows, sky light from
//! above, bounce from below, walls darkening near the ground, windows
//! that reflect the sky by day and light up at night, lamp light pooled
//! on the street, haze towards the horizon. Tone mapped afterwards with
//! Narkowicz's ACES fit, as Calm does.

use crate::ground::*;
use crate::math::Vec3;
use crate::trace::{self, Hit, Surface};
use crate::world::{hash2, Material, World};

pub type Rgb = [f32; 3];

#[inline]
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
#[inline]
fn mul(a: Rgb, b: Rgb) -> Rgb {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}
#[inline]
fn scale(a: Rgb, s: f32) -> Rgb {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
fn add(a: Rgb, b: Rgb) -> Rgb {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn smooth(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn srgb_to_linear(c: (u8, u8, u8)) -> Rgb {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    [f(c.0), f(c.1), f(c.2)]
}

fn hash01(h: u64) -> f32 {
    (h % 100_000) as f32 / 100_000.0
}

/// Everything about the light of one moment.
pub struct Light {
    pub sun: Vec3,
    pub sun_col: Rgb,
    #[allow(dead_code)]
    pub day: f32,
    pub night: f32,
    zenith: Rgb,
    horizon: Rgb,
    sunset: Rgb,
    ambient_sky: Rgb,
    ambient_ground: Rgb,
    pub exposure: f32,
    haze_dist: f64,
    pub shadows: bool,
}

impl Light {
    pub fn new(sun: Vec3) -> Self {
        let alt = sun.y;
        let day = smooth(-0.14, 0.12, alt) as f32;
        let night = 1.0 - day;
        let warm = smooth(-0.02, 0.4, alt) as f32;
        let up = smooth(-0.04, 0.06, alt) as f32;
        let sun_col = scale(mix([1.0, 0.42, 0.16], [1.0, 0.93, 0.84], warm), 2.5 * up);
        let zenith = mix([0.0025, 0.004, 0.012], [0.16, 0.33, 0.78], day);
        let horizon = mix([0.022, 0.022, 0.032], [0.60, 0.72, 0.88], day);
        // A low sun reddens the horizon round it.
        let sunset = scale([1.0, 0.45, 0.18], (1.0 - warm) * day.max(smooth(-0.2, 0.0, alt) as f32) * 1.2);
        let ambient_sky = mix([0.035, 0.04, 0.06], [0.42, 0.52, 0.68], day);
        let ambient_ground = mix([0.03, 0.024, 0.02], [0.22, 0.2, 0.17], day);
        Light {
            sun,
            sun_col,
            day,
            night,
            zenith,
            horizon,
            sunset,
            ambient_sky,
            ambient_ground,
            exposure: 1.0 + night * 1.6,
            haze_dist: 900.0 + 500.0 * day as f64,
            shadows: true,
        }
    }

    /// Sky radiance in direction `d`.
    pub fn sky(&self, d: Vec3) -> Rgb {
        let up = d.y.max(0.0) as f32;
        let t = up.powf(0.55);
        let mut c = mix(self.horizon, self.zenith, t);
        let flat_sun = Vec3::new(self.sun.x, 0.0, self.sun.z).normalize();
        let flat_d = Vec3::new(d.x, 0.0, d.z).normalize();
        let toward = (flat_sun.dot(flat_d).max(0.0) as f32).powf(3.0);
        c = add(c, scale(self.sunset, toward * (1.0 - t).powf(3.0)));
        let cs = d.dot(self.sun);
        if self.sun.y > -0.05 {
            if cs > 0.99955 {
                c = add(c, scale(self.sun_col, 16.0));
            }
            let g = cs.max(0.0) as f32;
            c = add(c, scale(self.sun_col, g.powf(48.0) * 0.35 + g.powf(6.0) * 0.06));
        }
        if self.night > 0.3 && d.y > 0.02 {
            // Stars, fixed on a grid of directions.
            let az = d.z.atan2(d.x);
            let el = d.y.asin();
            let k = 260.0;
            let h = hash2(911, (az * k) as i64, (el * k) as i64);
            if h % 1000 < 3 {
                let b = (0.4 + hash01(h >> 20) * 1.6) * (self.night - 0.3) * up.sqrt();
                c = add(c, [b, b, b * 1.1]);
            }
        }
        if d.y < 0.0 {
            c = mix(c, self.ambient_ground, ((-d.y) as f32 * 4.0).min(1.0) * 0.5);
        }
        c
    }

    /// Haze along a ray of length `t` from height `y0`: the air thins
    /// with height, so a view from a roof is clearer than one down a street.
    fn haze(&self, c: Rgb, d: Vec3, t: f64, y0: f64) -> Rgb {
        let y1 = y0 + d.y * t;
        let density = (-(y0 + y1).max(0.0) * 0.5 / 300.0).exp();
        let f = 1.0 - (-t * density / self.haze_dist).exp();
        let hd = Vec3::new(d.x, d.y.max(0.0) * 0.3, d.z).normalize();
        mix(c, self.sky(hd), f as f32)
    }

    pub fn ambient(&self, n: Vec3) -> Rgb {
        mix(self.ambient_ground, self.ambient_sky, (0.5 + 0.5 * n.y) as f32)
    }
}

/// What a pixel shows: its colour and how far away it is (along the view
/// axis, for the sprite depth test).
pub struct Sample {
    pub color: Rgb,
    pub depth: f32,
    #[allow(dead_code)]
    pub hit: Option<Hit>,
}

pub const MAX_DIST: f64 = 3000.0;

/// `pix` is the angle one pixel spans, in radians: how big a pixel is at
/// the hit decides how much detail is worth drawing there.
pub fn shade_ray(world: &World, light: &Light, o: Vec3, d: Vec3, pix: f64) -> Sample {
    match trace::trace(world, o, d, MAX_DIST) {
        None => Sample { color: light.sky(d), depth: f32::INFINITY, hit: None },
        Some(hit) => {
            let c = surface(world, light, o, d, &hit, hit.t * pix);
            Sample { color: light.haze(c, d, hit.t, o.y), depth: hit.t as f32, hit: Some(hit) }
        }
    }
}

fn sun_term(world: &World, light: &Light, p: Vec3, n: Vec3) -> f32 {
    let ndl = n.dot(light.sun);
    if ndl <= 0.0 || light.sun.y <= 0.0 {
        return 0.0;
    }
    if light.shadows && trace::occluded(world, p + n * 0.02, light.sun, 2500.0) {
        return 0.0;
    }
    ndl as f32
}

pub fn ground_albedo(m: u8, x: f64, z: f64) -> Rgb {
    let grain = {
        let h = hash2(3, (x * 2.0).floor() as i64, (z * 2.0).floor() as i64);
        0.92 + hash01(h) * 0.16
    };
    let c = match m {
        G_ROAD => [0.055, 0.055, 0.06],
        G_LANE => [0.55, 0.5, 0.32],
        G_CROSS => [0.4, 0.4, 0.38],
        G_SIDEWALK => [0.24, 0.23, 0.21],
        G_CURB => [0.32, 0.31, 0.29],
        G_PATH => [0.22, 0.2, 0.16],
        G_PARK => [0.07, 0.17, 0.05],
        G_FOREST => [0.035, 0.09, 0.03],
        G_WATER => [0.02, 0.05, 0.09],
        _ => [0.17, 0.16, 0.15],
    };
    scale(c, grain)
}

fn procedural_ground(world: &World, x: f64, z: f64) -> u8 {
    let bs = world.block_size;
    let half = world.street_width * 0.5;
    let fx = (x.rem_euclid(bs) - bs / 2.0).abs();
    let fz = (z.rem_euclid(bs) - bs / 2.0).abs();
    let d = (bs / 2.0 - fx).min(bs / 2.0 - fz);
    if d < half - 2.5 {
        // Centre line dashes.
        let along = if bs / 2.0 - fx < bs / 2.0 - fz { z } else { x };
        if d < 0.1 && along.rem_euclid(6.0) < 3.0 && (bs / 2.0 - fx).max(bs / 2.0 - fz) > half {
            G_LANE
        } else {
            G_ROAD
        }
    } else if d < half - 2.2 {
        G_CURB
    } else if d < half {
        G_SIDEWALK
    } else {
        G_PLAZA
    }
}

fn surface(world: &World, light: &Light, _o: Vec3, d: Vec3, hit: &Hit, foot: f64) -> Rgb {
    let p = hit.pos;
    let n = hit.normal;
    match hit.surface {
        Surface::Ground => {
            let (m, lamp, ao) = match &world.ground {
                Some(g) => g.sample(p.x, p.z).unwrap_or_else(|| match &world.substrate {
                    Some(sub) => (crate::substrate::ground_at(sub, p.x, p.z), crate::substrate::lamp_at(sub, p.x, p.z), 1.0),
                    None => (G_PLAZA, 0.0, 1.0),
                }),
                None => (procedural_ground(world, p.x, p.z), 0.0, 1.0),
            };
            let alb = match &world.ground {
                // Seen at a slant, a pixel stretches across more ground.
                Some(g) => g.albedo(p.x, p.z, foot / d.y.abs().max(0.08).sqrt()).unwrap_or_else(|| ground_albedo(m, p.x, p.z)),
                None => ground_albedo(m, p.x, p.z),
            };
            let sun = sun_term(world, light, p, n);
            let mut c = mul(alb, add(scale(light.sun_col, sun), scale(light.ambient(n), ao)));
            if m == G_WATER {
                let r = Vec3::new(d.x, -d.y, d.z);
                c = add(c, scale(light.sky(r), 0.35));
            }
            if light.night > 0.0 {
                let lamp = if world.ground.is_some() { lamp } else { procedural_lamp(world, p.x, p.z) };
                c = add(c, mul(alb, scale([1.0, 0.72, 0.42], lamp * 2.4 * light.night)));
            }
            c
        }
        Surface::Roof(bi) => {
            let b = &world.buildings[bi as usize];
            let alb = srgb_to_linear(b.roof);
            let sun = sun_term(world, light, p, n);
            let edge = b.edge_distance(p.x, p.z);
            // A pale parapet round the edge of the roof.
            let alb = if edge < 0.45 { scale(srgb_to_linear(b.color), 1.1) } else { alb };
            mul(alb, add(scale(light.sun_col, sun), light.ambient(n)))
        }
        Surface::Wall { edge, u } => wall(world, light, d, hit, edge, u, foot),
        Surface::Canopy(ti) => {
            let t = &world.trees[ti as usize];
            let h = hash2(ti as u64, (p.x * 3.0) as i64, (p.y * 3.0 + p.z * 3.0) as i64);
            let leaf = 0.75 + hash01(h) * 0.5;
            let alb = scale([0.05, 0.14, 0.035], leaf);
            let sun = sun_term(world, light, p, n);
            let ao = (0.55 + 0.45 * ((p.y - (t.height - 2.0 * t.radius)) / (2.0 * t.radius)).clamp(0.0, 1.0)) as f32;
            mul(alb, add(scale(light.sun_col, sun * 0.9), scale(light.ambient(n), ao)))
        }
        Surface::Trunk(_) => {
            let alb = [0.06, 0.04, 0.025];
            let sun = sun_term(world, light, p, n);
            mul(alb, add(scale(light.sun_col, sun), light.ambient(n)))
        }
    }
}

fn procedural_lamp(world: &World, x: f64, z: f64) -> f32 {
    // Lamps every 12 m down both sides of every street.
    let bs = world.block_size;
    let fx = (x.rem_euclid(bs) - bs / 2.0).abs();
    let fz = (z.rem_euclid(bs) - bs / 2.0).abs();
    let d = (bs / 2.0 - fx).min(bs / 2.0 - fz);
    let along = if bs / 2.0 - fx < bs / 2.0 - fz { z } else { x };
    let a = (along.rem_euclid(12.0) - 6.0).abs();
    let across = (d - (world.street_width * 0.5 - 0.6)).abs();
    let r = (a * a + across * across).sqrt();
    let f = (1.0 - r / 10.0).max(0.0) as f32;
    f * f
}

/// A facade: storeys of windows (curtain wall for glass, punched windows
/// for masonry, shop windows on the ground floor of a tall building),
/// lit at random after dark, reflecting the sky in the day.
fn wall(world: &World, light: &Light, d: Vec3, hit: &Hit, edge: u32, u: f64, foot: f64) -> Rgb {
    let e = &world.edges[edge as usize];
    let b = &world.buildings[e.building as usize];
    let p = hit.pos;
    let n = hit.normal;
    let base = srgb_to_linear(b.color);
    let sun = sun_term(world, light, p, n);
    // Walls darken towards the ground, as light from the sky is shut out.
    let ao = (0.5 + 0.5 * smooth(0.0, 7.0, p.y)) as f32;
    let mut amb = scale(light.ambient(n), ao);
    if light.night > 0.0 {
        if let Some(g) = &world.ground {
            if let Some((_, lamp, _)) = g.sample(p.x + n.x * 1.5, p.z + n.z * 1.5) {
                let fall = (-p.y / 5.0).exp() as f32;
                amb = add(amb, scale([1.0, 0.72, 0.42], lamp * fall * 1.8 * light.night));
            }
        }
    }

    let fh = b.floor_h;
    let floor = (p.y / fh).floor();
    let fv = p.y / fh - floor;
    let tall = b.max.y >= 9.0;
    let (pitch, wx0, wx1, wy0, wy1): (f64, f64, f64, f64, f64) = if floor == 0.0 && tall {
        (5.5, 0.08, 0.92, 0.08, 0.78)
    } else {
        match b.material {
            Material::Glass => (1.7, 0.05, 0.95, 0.1, 0.92),
            Material::Metal => (2.2, 0.1, 0.9, 0.25, 0.75),
            Material::Brick => (2.4, 0.26, 0.74, 0.3, 0.8),
            _ => (2.7, 0.24, 0.76, 0.28, 0.78),
        }
    };
    // Far enough off that a window is about a pixel: draw the facade's
    // average instead (wall and glass by area, the share of lit windows),
    // fading in, rather than a grid that aliases into speckle.
    let slant = d.dot(n).abs().max(0.12);
    let lod = smooth(0.25, 0.7, foot / slant / pitch.min(fh)) as f32;
    let lod_avg = if lod > 0.0 {
        let area = ((wx1 - wx0) * (wy1 - wy0)) as f32;
        let glass_c: Rgb = if b.material == Material::Glass { mul(base, [0.35, 0.4, 0.5]) } else { [0.025, 0.028, 0.035] };
        let wall_c = mul(base, add(scale(light.sun_col, sun), amb));
        let r = d - n * (2.0 * d.dot(n));
        let mut win = add(mul(glass_c, add(scale(light.sun_col, sun * 0.5), amb)), scale(light.sky(r), 0.15));
        if light.night > 0.05 {
            let share = if floor == 0.0 && tall { 0.75 } else { 0.36 };
            win = add(win, scale([1.0, 0.76, 0.48], share * 1.6 * light.night));
        }
        Some(mix(wall_c, win, area))
    } else {
        None
    };
    if lod >= 1.0 {
        return lod_avg.unwrap();
    }
    let col = (u / pitch).floor();
    let fu = u / pitch - col;
    let below_top = p.y < b.max.y - 0.7;
    let window = below_top && e.len > 1.6 && (wx0..wx1).contains(&fu) && (wy0..wy1).contains(&fv);
    if !window {
        // Floor slabs show as faint bands on glass towers.
        let alb = if b.material == Material::Glass && fv < 0.08 { scale(base, 0.8) } else { base };
        let c = mul(alb, add(scale(light.sun_col, sun), amb));
        return match lod_avg { Some(a) => mix(c, a, lod), None => c };
    }
    let h = hash2(b.seed as u64, floor as i64, col as i64);
    let glass: Rgb = if b.material == Material::Glass { mul(base, [0.35, 0.4, 0.5]) } else { [0.025, 0.028, 0.035] };
    let mut c = mul(glass, add(scale(light.sun_col, sun * 0.5), amb));
    // Sky reflected in the pane, stronger at grazing angles.
    let r = d - n * (2.0 * d.dot(n));
    let cos = (-d.dot(n)).max(0.0) as f32;
    let f0 = if b.material == Material::Glass { 0.12 } else { 0.06 };
    let fres = f0 + (1.0 - f0) * (1.0 - cos).powi(5);
    c = add(c, scale(light.sky(r), fres * 0.8));
    if light.night > 0.05 {
        let lit_share = if floor == 0.0 && tall { 0.75 } else { 0.36 };
        if hash01(h) < lit_share {
            let tone = if (h >> 24) % 5 == 0 { [0.75, 0.82, 1.0] } else { [1.0, 0.74, 0.42] };
            let k = (0.7 + hash01(h >> 32) * 0.6) * 1.6 * light.night;
            c = add(c, scale(tone, k));
        }
    }
    match lod_avg {
        Some(a) => mix(c, a, lod),
        None => c,
    }
}

/// Narkowicz's ACES curve and the sRGB transfer, to 8 bits.
#[inline]
pub fn tonemap(c: Rgb, exposure: f32) -> [u8; 3] {
    let f = |x: f32| {
        let x = x * exposure;
        let y = (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14);
        let y = y.clamp(0.0, 1.0);
        let s = if y <= 0.0031308 { y * 12.92 } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0 + 0.5) as u8
    };
    [f(c[0]), f(c[1]), f(c[2])]
}
