//! The wireframe view: the same traced scene, drawn as glowing outlines on a
//! dark void, in Vertex City's colour schemes (`render/palettes.js`).
//!
//! Hidden lines stay hidden: every ray still stops at the nearest surface,
//! which is filled with a shade just off the void, and only the outlines of
//! that surface light up. Lines are found analytically from where the ray
//! landed and how much world one pixel covers there, so they stay one pixel
//! wide at any distance; the accumulated jittered samples smooth them.
//!
//! Generated ground and buildings (the substrate past the survey) are drawn
//! in the scheme's frontier colour, so the edge of what the map knows shows.

use crate::ground::{G_CROSS, G_FOREST, G_LANE, G_PARK, G_WATER};
use crate::math::Vec3;
use crate::shade::{Rgb, Sample};
use crate::trace::{self, Surface};
use crate::world::World;

pub struct Palette {
    pub name: &'static str,
    pub building: Rgb,
    pub water: Rgb,
    pub canopy: Rgb,
    pub ground: Rgb,
    pub void: Rgb,
    pub frontier: Rgb,
}

/// Linear 0..1 RGB, as upstream.
pub const PALETTES: [Palette; 5] = [
    Palette { name: "tron", building: [0.30, 0.95, 1.00], water: [0.22, 0.58, 1.00], canopy: [0.45, 1.00, 0.62], ground: [1.00, 0.71, 0.24], void: [0.012, 0.027, 0.047], frontier: [1.00, 0.45, 0.62] },
    Palette { name: "matrix", building: [0.35, 1.00, 0.45], water: [0.15, 0.78, 0.48], canopy: [0.68, 1.00, 0.35], ground: [0.18, 0.82, 0.34], void: [0.004, 0.024, 0.012], frontier: [0.85, 0.95, 0.40] },
    Palette { name: "blueprint", building: [0.90, 0.95, 1.00], water: [0.58, 0.80, 1.00], canopy: [0.74, 0.90, 1.00], ground: [0.68, 0.84, 1.00], void: [0.031, 0.078, 0.184], frontier: [1.00, 0.80, 0.45] },
    Palette { name: "amber", building: [1.00, 0.74, 0.30], water: [1.00, 0.54, 0.16], canopy: [1.00, 0.86, 0.47], ground: [0.96, 0.61, 0.21], void: [0.035, 0.016, 0.004], frontier: [0.45, 0.80, 1.00] },
    Palette { name: "synth", building: [1.00, 0.30, 0.76], water: [0.35, 0.86, 1.00], canopy: [0.66, 0.40, 1.00], ground: [1.00, 0.56, 0.36], void: [0.055, 0.008, 0.055], frontier: [0.55, 1.00, 0.70] },
];

const MAX_DIST: f64 = 1400.0;

#[inline]
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

#[inline]
fn scale(a: Rgb, s: f32) -> Rgb {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// 1 inside a line of half-width `w` round distance `dist`, 0 outside.
#[inline]
fn line(dist: f64, w: f64) -> f32 {
    if dist < w {
        1.0
    } else {
        0.0
    }
}

/// How much of a line to draw when lines land `gap` pixels apart.
#[inline]
fn density(gap: f64) -> f32 {
    ((gap - 2.0) / 5.0).clamp(0.0, 1.0) as f32
}

/// Ground material at a point, and whether it is generated.
fn ground_at(world: &World, x: f64, z: f64) -> (u8, bool) {
    if let Some(g) = &world.ground {
        if let Some((m, _, _)) = g.sample(x, z) {
            return (m, false);
        }
    }
    match &world.substrate {
        Some(s) => (crate::substrate::ground_at(s, x, z), true),
        None => (crate::ground::G_PLAZA, false),
    }
}

/// Groups ground materials whose borders are worth a line.
fn ground_class(m: u8) -> u8 {
    match m {
        G_WATER => 1,
        G_PARK | G_FOREST => 2,
        crate::ground::G_ROAD | G_LANE | G_CROSS => 3,
        _ => 0,
    }
}

pub fn wire_ray(world: &World, pal: &Palette, o: Vec3, d: Vec3, pix: f64) -> Sample {
    let void = pal.void;
    let Some(hit) = trace::trace(world, o, d, MAX_DIST) else {
        // A faint glow along the horizon, so the void has a floor.
        let g = (-(d.y.abs()) * 25.0).exp() as f32;
        return Sample { color: mix(void, scale(pal.building, 0.12), g * 0.3), depth: f32::INFINITY, hit: None };
    };
    let p = hit.pos;
    let n = hit.normal;
    let foot = hit.t * pix;
    let face = scale(void, 1.15);
    let (ink, col): (f32, Rgb) = match hit.surface {
        Surface::Wall { edge, u } => {
            let e = &world.edges[edge as usize];
            let b = &world.buildings[e.building as usize];
            let col = if b.simulated { pal.frontier } else { pal.building };
            let slant = n.dot(d).abs().max(0.12);
            let along = u - e.u0;
            let du = along.min(e.len - along);
            // Where a wall is only a few pixels across, its outline would
            // fill it: fade lines out by how far apart they land on screen,
            // so a distant block reads as a shape, not a solid glow.
            let gap_px = e.len * slant / foot;
            let corner = line(du, foot * 0.5 / slant) * density(gap_px);
            let rim = line(p.y.min(b.max.y - p.y), foot * 0.5) * density(b.max.y / foot).max(0.35);
            // Storey lines, fading out where they would crowd together.
            let fh = b.floor_h.max(2.5);
            let fy = (p.y / fh - (p.y / fh).round()).abs() * fh;
            let lod = (1.0 - (foot / (fh * 0.35))).clamp(0.0, 1.0) as f32;
            let storey = line(fy, foot * 0.45) * 0.3 * lod;
            (corner.max(rim).max(storey), col)
        }
        Surface::Roof(bi) => {
            let b = &world.buildings[bi as usize];
            let col = if b.simulated { pal.frontier } else { pal.building };
            let w = foot * 0.5 / d.y.abs().max(0.12).sqrt();
            (line(b.edge_distance(p.x, p.z), w), col)
        }
        Surface::Canopy(ti) => {
            let t = &world.trees[ti as usize];
            let rim = line(n.dot(d).abs(), 0.28);
            let equator = line((p.y - (t.height - t.radius)).abs(), foot * 0.7) * 0.6;
            (rim.max(equator), pal.canopy)
        }
        Surface::Trunk(_) => (0.5, pal.canopy),
        Surface::Ground => {
            let (m, sim) = ground_at(world, p.x, p.z);
            let w = foot * 0.7 / d.y.abs().max(0.08).sqrt();
            let c0 = ground_class(m);
            let mut edge = 0.0f32;
            for (ox, oz) in [(w, 0.0), (0.0, w), (-w, 0.0), (0.0, -w)] {
                let (m2, _) = ground_at(world, p.x + ox, p.z + oz);
                if ground_class(m2) != c0 {
                    edge = 1.0;
                    break;
                }
            }
            let col = match c0 {
                1 => pal.water,
                2 => pal.canopy,
                _ if sim => pal.frontier,
                _ => pal.ground,
            };
            let mut ink = edge * 0.8;
            if m == G_LANE || m == G_CROSS {
                ink = ink.max(0.35);
            }
            // Water and parks get a faint wash, so they read as areas.
            let wash = match c0 {
                1 => 0.10,
                2 => 0.05,
                _ => 0.0,
            };
            let face = mix(face, col, wash);
            let fade = (-hit.t / 450.0).exp() as f32;
            let c = mix(void, mix(face, col, ink), fade);
            return Sample { color: c, depth: hit.t as f32, hit: Some(hit) };
        }
    };
    let fade = (-hit.t / 600.0).exp() as f32;
    let c = mix(void, mix(face, scale(col, 1.35), ink), fade);
    Sample { color: c, depth: hit.t as f32, hit: Some(hit) }
}

/// Bloom: a soft copy of the lines, added back, as the glow round a
/// phosphor trace. Two box blurs approximate a Gaussian.
pub fn bloom(img: &mut [Rgb], w: usize, h: usize, strength: f32) {
    let r = (w / 160).max(1);
    let mut a = img.to_vec();
    let mut b = vec![[0f32; 3]; w * h];
    for _ in 0..2 {
        box_blur(&a, &mut b, w, h, r, true);
        box_blur(&b, &mut a, w, h, r, false);
    }
    for (p, g) in img.iter_mut().zip(a.iter()) {
        for k in 0..3 {
            p[k] += g[k] * strength;
        }
    }
}

fn box_blur(src: &[Rgb], dst: &mut [Rgb], w: usize, h: usize, r: usize, horizontal: bool) {
    let (n, lines, step, stride) = if horizontal { (w, h, 1, w) } else { (h, w, w, 1) };
    let inv = 1.0 / (2 * r + 1) as f32;
    for l in 0..lines {
        let base = l * stride;
        let at = |i: isize| src[base + (i.clamp(0, n as isize - 1) as usize) * step];
        let mut acc = [0f32; 3];
        for i in -(r as isize)..=(r as isize) {
            let c = at(i);
            acc = [acc[0] + c[0], acc[1] + c[1], acc[2] + c[2]];
        }
        for i in 0..n {
            dst[base + i * step] = scale(acc, inv);
            let (add, sub) = (at(i as isize + r as isize + 1), at(i as isize - r as isize));
            acc = [acc[0] + add[0] - sub[0], acc[1] + add[1] - sub[1], acc[2] + add[2] - sub[2]];
        }
    }
}

/// Straight sRGB encode with a soft shoulder, for the wireframe's already
/// display-ready colours (the cityscape's ACES curve would grey them).
pub fn encode(c: Rgb) -> [u8; 3] {
    let f = |x: f32| {
        let y = x / (1.0 + 0.2 * x.max(0.0));
        let y = y.clamp(0.0, 1.0);
        let s = if y <= 0.0031308 { y * 12.92 } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0 + 0.5) as u8
    };
    [f(c[0]), f(c[1]), f(c[2])]
}
