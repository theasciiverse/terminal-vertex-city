//! Turning a picture into character cells, in the manner of the
//! Notcurses blitters XaoS and Calm use: each cell covers a small block of
//! pixels and is drawn as the glyph (and pair of colours) that matches
//! that block best. Half blocks, quadrants, sextants, octants and braille
//! use the two-colour fit; ASCII picks a character by the shape of its
//! ink, as AAlib does for XaoS.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Color;

use crate::glyphs::GLYPHS;
use crate::octants::OCTANTS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Blitter {
    Octant,
    Sextant,
    Quadrant,
    Half,
    Braille,
    Ascii,
}

pub const ALL: [Blitter; 6] = [Blitter::Octant, Blitter::Sextant, Blitter::Quadrant, Blitter::Half, Blitter::Braille, Blitter::Ascii];

impl Blitter {
    /// Pixels per cell, across and down.
    pub fn geometry(self) -> (usize, usize) {
        match self {
            Blitter::Octant | Blitter::Braille | Blitter::Ascii => (2, 4),
            Blitter::Sextant => (2, 3),
            Blitter::Quadrant => (2, 2),
            Blitter::Half => (1, 2),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Blitter::Octant => "octants",
            Blitter::Sextant => "sextants",
            Blitter::Quadrant => "quadrants",
            Blitter::Half => "half blocks",
            Blitter::Braille => "braille dots",
            Blitter::Ascii => "ASCII characters",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Blitter::Octant => "octant",
            Blitter::Sextant => "sextant",
            Blitter::Quadrant => "quadrant",
            Blitter::Half => "half",
            Blitter::Braille => "braille",
            Blitter::Ascii => "ascii",
        }
    }
    pub fn parse(s: &str) -> Option<Blitter> {
        ALL.iter().copied().find(|b| b.short() == s)
    }
    pub fn next(self) -> Blitter {
        let i = ALL.iter().position(|&b| b == self).unwrap_or(0);
        ALL[(i + 1) % ALL.len()]
    }
}

/// The best the terminal is likely to show. Terminals that draw block
/// characters themselves (rather than from the font) get octants; the
/// rest get sextants, which most current fonts carry; under tmux or
/// screen, which pass the font's glyphs through, half blocks are safest.
pub fn best_for_terminal() -> Blitter {
    let tp = std::env::var("TERM_PROGRAM").unwrap_or_default().to_lowercase();
    let term = std::env::var("TERM").unwrap_or_default().to_lowercase();
    if std::env::var_os("TMUX").is_some() || term.starts_with("screen") || term.starts_with("tmux") {
        return Blitter::Half;
    }
    if tp.contains("ghostty") || term.contains("ghostty") || term.contains("kitty") || tp.contains("wezterm") || term.starts_with("foot") {
        return Blitter::Octant;
    }
    if term.starts_with("linux") || term.is_empty() || term == "dumb" {
        return Blitter::Ascii;
    }
    Blitter::Sextant
}

const SEXTANT_BASE: u32 = 0x1FB00;

fn sextant(mask: u32) -> char {
    match mask {
        0 => ' ',
        63 => '\u{2588}',
        21 => '\u{258C}',
        42 => '\u{2590}',
        m => {
            // U+1FB00 .. U+1FB3B skip the four patterns above.
            let mut i = m - 1;
            if m > 21 {
                i -= 1;
            }
            if m > 42 {
                i -= 1;
            }
            char::from_u32(SEXTANT_BASE + i).unwrap_or('?')
        }
    }
}

fn quadrant(mask: u32) -> char {
    const Q: [char; 16] = [
        ' ', '\u{2598}', '\u{259D}', '\u{2580}', '\u{2596}', '\u{258C}', '\u{259E}', '\u{259B}', '\u{2597}', '\u{259A}', '\u{2590}',
        '\u{259C}', '\u{2584}', '\u{2599}', '\u{259F}', '\u{2588}',
    ];
    Q[mask as usize]
}

/// Braille dot bit for sub-cell (col, row) of a 2x4 cell.
const BRAILLE_BIT: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

#[inline]
fn luma(c: [u8; 3]) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

/// Split a cell's pixels into two colours: the mask (pixels set to the
/// foreground) that leaves the least squared error, tried exhaustively.
/// The set bits are always the brighter group.
fn two_colour(px: &[[u8; 3]]) -> (u32, [f32; 3], [f32; 3]) {
    let n = px.len();
    let mut tot = [0f32; 3];
    for p in px {
        for k in 0..3 {
            tot[k] += p[k] as f32;
        }
    }
    let score_of = |m: u32| {
        let mut s = [0f32; 3];
        let mut c = 0usize;
        for (i, p) in px.iter().enumerate() {
            if m >> i & 1 == 1 {
                s[0] += p[0] as f32;
                s[1] += p[1] as f32;
                s[2] += p[2] as f32;
                c += 1;
            }
        }
        let rest = n - c;
        let mut score = 0.0;
        if c > 0 {
            score += (s[0] * s[0] * 0.3 + s[1] * s[1] * 0.59 + s[2] * s[2] * 0.11) / c as f32;
        }
        if rest > 0 {
            let r = [tot[0] - s[0], tot[1] - s[1], tot[2] - s[2]];
            score += (r[0] * r[0] * 0.3 + r[1] * r[1] * 0.59 + r[2] * r[2] * 0.11) / rest as f32;
        }
        score
    };
    let mut best = (0u32, -1f32);
    if n <= 4 {
        // Few enough to try every split.
        for m in 0..(1u32 << (n - 1)) {
            let sc = score_of(m);
            if sc > best.1 {
                best = (m, sc);
            }
        }
    } else {
        // Sort by brightness and try each cut: the brighter part is the
        // foreground. Nearly always the same answer as trying every mask,
        // at a fraction of the cost.
        let mut order: [(f32, u8); 8] = [(0.0, 0); 8];
        for (i, p) in px.iter().enumerate() {
            order[i] = (luma(*p), i as u8);
        }
        let ord = &mut order[..n];
        ord.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        let mut m = 0u32;
        for k in 0..n - 1 {
            m |= 1 << ord[k].1;
            let sc = score_of(m);
            if sc > best.1 {
                best = (m, sc);
            }
        }
    }
    let m = best.0;
    let mut a = [0f32; 3];
    let mut b = [0f32; 3];
    let (mut na, mut nb) = (0f32, 0f32);
    for (i, p) in px.iter().enumerate() {
        if m >> i & 1 == 1 {
            for k in 0..3 {
                a[k] += p[k] as f32;
            }
            na += 1.0;
        } else {
            for k in 0..3 {
                b[k] += p[k] as f32;
            }
            nb += 1.0;
        }
    }
    for k in 0..3 {
        if na > 0.0 {
            a[k] /= na;
        }
        if nb > 0.0 {
            b[k] /= nb;
        }
    }
    if na == 0.0 {
        a = b;
    }
    if nb == 0.0 {
        b = a;
    }
    let full = (1u32 << n) - 1;
    if 0.299 * a[0] + 0.587 * a[1] + 0.114 * a[2] < 0.299 * b[0] + 0.587 * b[1] + 0.114 * b[2] {
        (full & !m, b, a)
    } else {
        (m, a, b)
    }
}


const BAYER: [[f32; 2]; 4] = [[0.0, 0.5], [0.75, 0.25], [0.1875, 0.6875], [0.9375, 0.4375]];

type CellOut = (char, [u8; 3], [u8; 3]);

/// The characters ASCII mode draws with: the classic density ramp plus
/// the strokes that follow edges. Letters and digits read as text, not as
/// shapes, so they are left out.
const ASCII_ART: &str = " .,:;'\"-_=+*~^/\\|()[]<>!#%@";

#[inline]
fn c8(c: [f32; 3]) -> [u8; 3] {
    [c[0].clamp(0.0, 255.0) as u8, c[1].clamp(0.0, 255.0) as u8, c[2].clamp(0.0, 255.0) as u8]
}

fn cell_of(cell: &[[u8; 3]], b: Blitter, dither: bool) -> CellOut {
    match b {
        Blitter::Half => ('\u{2580}', cell[0], cell[1]),
        Blitter::Quadrant | Blitter::Sextant | Blitter::Octant => {
            let (m, fg, bg) = two_colour(cell);
            let ch = match b {
                Blitter::Quadrant => quadrant(m),
                Blitter::Sextant => sextant(m),
                _ => OCTANTS[m as usize],
            };
            (ch, c8(fg), c8(bg))
        }
        Blitter::Braille => {
            let (m, fg, bg) = two_colour(cell);
            let la = 0.299 * fg[0] + 0.587 * fg[1] + 0.114 * fg[2];
            let lb = 0.299 * bg[0] + 0.587 * bg[1] + 0.114 * bg[2];
            let mut bits = 0u32;
            let (fgc, bgc);
            if la - lb > 24.0 {
                for i in 0..8 {
                    if m >> i & 1 == 1 {
                        bits |= BRAILLE_BIT[i / 2][i % 2];
                    }
                }
                fgc = fg;
                bgc = if dither { [bg[0] * 0.55, bg[1] * 0.55, bg[2] * 0.55] } else { bg };
            } else if !dither {
                // Line art: a flat cell is just its colour, no dots.
                let mut mean = [0f32; 3];
                for p in cell.iter() {
                    for k in 0..3 {
                        mean[k] += p[k] as f32 / 8.0;
                    }
                }
                fgc = mean;
                bgc = mean;
            } else {
                // A flat cell: dots dithered by its brightness.
                let mut mean = [0f32; 3];
                for p in cell.iter() {
                    for k in 0..3 {
                        mean[k] += p[k] as f32 / 8.0;
                    }
                }
                let l = (0.299 * mean[0] + 0.587 * mean[1] + 0.114 * mean[2]) / 255.0;
                let level = (l * 1.6).min(1.0);
                for i in 0..8 {
                    if BAYER[i / 2][i % 2] < level {
                        bits |= BRAILLE_BIT[i / 2][i % 2];
                    }
                }
                let boost = if l > 0.0 { (0.85 / l.max(0.05)).min(2.5) } else { 1.0 };
                fgc = [mean[0] * boost, mean[1] * boost, mean[2] * boost];
                bgc = [mean[0] * 0.4, mean[1] * 0.4, mean[2] * 0.4];
            }
            (char::from_u32(0x2800 + bits).unwrap_or(' '), c8(fgc), c8(bgc))
        }
        Blitter::Ascii => ascii_cell(cell),
    }
}

/// Draw `img` (pw x ph pixels, row-major) into `area` with blitter `b`,
/// the cells worked out on every core. `dither` lets braille shade flat
/// cells with dots; line art wants them left plain.
pub fn blit(img: &[[u8; 3]], pw: usize, ph: usize, b: Blitter, dither: bool, sky: Option<&[bool]>, buf: &mut Buffer, area: Rect) {
    let (bw, bh) = b.geometry();
    let (cw, ch) = (area.width as usize, area.height as usize);
    let mut out: Vec<CellOut> = vec![(' ', [0; 3], [0; 3]); cw * ch];
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let rows_per = ch.div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (band, chunk) in out.chunks_mut(cw * rows_per).enumerate() {
            s.spawn(move || {
                let mut px = [[0u8; 3]; 8];
                for (i, o) in chunk.iter_mut().enumerate() {
                    let cy = band * rows_per + i / cw;
                    let cx = i % cw;
                    let mut k = 0;
                    let mut all_sky = sky.is_some();
                    for r in 0..bh {
                        for c in 0..bw {
                            let x = (cx * bw + c).min(pw - 1);
                            let y = (cy * bh + r).min(ph - 1);
                            px[k] = img[y * pw + x];
                            all_sky &= sky.is_some_and(|m| m[y * pw + x]);
                            k += 1;
                        }
                    }
                    if all_sky && b == Blitter::Ascii {
                        // The sky is a plain gradient, as upstream draws it:
                        // glyphs are for things that are there.
                        let mut mean = [0f32; 3];
                        for p in &px[..k] {
                            for q in 0..3 {
                                mean[q] += p[q] as f32 / k as f32;
                            }
                        }
                        let m = [mean[0] as u8, mean[1] as u8, mean[2] as u8];
                        // A star stands out of the mean: keep it as a dot.
                        let lum = |c: &[u8; 3]| 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32;
                        let star = px[..k].iter().max_by(|a, b| lum(a).total_cmp(&lum(b))).copied().unwrap_or(m);
                        let lift = lum(&star) - lum(&m);
                        *o = if lift > 60.0 {
                            (if lift > 140.0 { '+' } else { '.' }, star, m)
                        } else {
                            (' ', m, m)
                        };
                        continue;
                    }
                    *o = cell_of(&px[..k], b, dither);
                }
            });
        }
    });
    for cy in 0..ch {
        for cx in 0..cw {
            let (c, fg, bg) = out[cy * cw + cx];
            if let Some(cell) = buf.cell_mut(Position { x: area.x + cx as u16, y: area.y + cy as u16 }) {
                cell.set_char(c);
                cell.set_fg(Color::Rgb(fg[0], fg[1], fg[2]));
                cell.set_bg(Color::Rgb(bg[0], bg[1], bg[2]));
            }
        }
    }
}

/// Mean ink per region over the ASCII-art glyphs, scaled to average 1.
fn font_profile() -> &'static [f32; 8] {
    static P: std::sync::OnceLock<[f32; 8]> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let mut p = [0f32; 8];
        for (_, cov) in GLYPHS.iter().filter(|(c, _)| ASCII_ART.contains(*c)) {
            for i in 0..8 {
                p[i] += cov[i] as f32;
            }
        }
        let mean = p.iter().sum::<f32>() / 8.0;
        for v in &mut p {
            *v = (*v / mean.max(1e-6)).max(0.15);
        }
        p
    })
}

/// One ASCII cell from 2x4 pixels, as AAlib draws for XaoS: how dense
/// the character is follows how bright the cell is, and where its ink sits
/// follows the light and dark inside the cell, so edges come out as `/`,
/// `|`, `_` and the like. The ink is the cell's brightest colour, lifted;
/// the paper a dark shade of the cell's mean.
fn ascii_cell(px: &[[u8; 3]]) -> CellOut {
    let n = px.len() as f32;
    let mut mean = [0f32; 3];
    let mut mx = [0f32; 3];
    let mut lmax: f32 = -1.0;
    let mut lum = [0f32; 8];
    for (i, p) in px.iter().enumerate() {
        let l = luma(*p) / 255.0;
        lum[i] = l;
        if l > lmax {
            lmax = l;
            mx = [p[0] as f32, p[1] as f32, p[2] as f32];
        }
        for k in 0..3 {
            mean[k] += p[k] as f32 / n;
        }
    }
    let lm = (0.299 * mean[0] + 0.587 * mean[1] + 0.114 * mean[2]) / 255.0;
    // Density from brightness, gently: mid tones get mid glyphs.
    let lmin = lum[..px.len()].iter().copied().fold(1.0f32, f32::min);
    let flat = 1.0 - ((lmax - lmin) / 0.12).clamp(0.0, 1.0);
    let dens = (0.03 + 0.2 * lm.powf(0.85)) * (1.0 - 0.55 * flat);
    let mut target = [0f32; 8];
    for i in 0..px.len() {
        target[i] = (dens + (lum[i] - lm) * 0.9).clamp(0.0, 0.62);
    }
    // The font's ink is not spread evenly down a cell (there is room for
    // ascenders and descenders), so ask for the target as a typical
    // glyph would carry it.
    let prof = font_profile();
    let mut best = (' ', f32::INFINITY);
    for (ch, cov) in GLYPHS.iter().filter(|(c, _)| ASCII_ART.contains(*c)) {
        let mut e = 0.0;
        for i in 0..8 {
            let d = cov[i] as f32 / 255.0 * 0.62 - target[i] * prof[i];
            e += d * d;
        }
        if e < best.1 {
            best = (*ch, e);
        }
    }
    // A flat cell (a hazy distance, a blank wall) keeps its tone in the
    // background and its glyph quiet; contrast brings the glyph forward.
    let peak = mx[0].max(mx[1]).max(mx[2]).max(1.0);
    let lift = (250.0 / peak).min(1.8);
    let lift = lift + (1.2f32.min(lift) - lift) * flat;
    let fg = [mx[0] * lift, mx[1] * lift, mx[2] * lift];
    let k = 0.38 + 0.37 * flat;
    let bg = [mean[0] * k, mean[1] * k, mean[2] * k];
    (best.0, c8(fg), c8(bg))
}
