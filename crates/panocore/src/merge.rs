//! Joins the remapped pictures into the panorama, preview and export alike.
//!
//! * Seams. Every point of the panorama is taken from one picture. Which one is
//!   decided for all the pictures together, on a grid of a few pixels, by a
//!   series of minimum cuts (Boykov, Veksler, Zabih: "alpha expansion"): the
//!   seams go where the pictures agree, round what moved or is too near to
//!   match, rather keep to the middle of the pictures, and never use a place a
//!   picture does not show.
//! * Tones. Each scale of detail crosses the seams over its own width (Burt and
//!   Adelson, "A multiresolution spline"): textures stay sharp while skies
//!   pass from one exposure to the next without a trace.
//!
//! The coarse scales are computed at once over the whole panorama, the fine
//! ones tile by tile: memory stays the same whatever the size.

use crate::cut::Graph;
use crate::imageops;
use crate::job::JobCtx;
use crate::pto::CropLrtb;
use anyhow::{Context, Result};
use image::{DynamicImage, RgbaImage};
use rayon::prelude::*;
use std::path::{Path, PathBuf};

/// Scales handled by tiles; the coarser ones are on a grid of `COARSE` pixels.
const FINE: usize = 5;
const COARSE: usize = 1 << FINE;
/// Tiles, and how far around them things matter.
const TILE: usize = 768;
const AROUND: usize = 128;
/// No picture there.
const NOBODY: u16 = u16::MAX;
/// Longest side of the grid the seams are drawn on.
const GRID: usize = 1700;

// ---------------------------------------------------------------------------
// pictures

enum Samples {
    Eight(Vec<u8>),
    Sixteen(Vec<u16>),
}

/// Rows of a picture, red, green, blue and opacity.
struct Rows {
    /// First row, and pixels in a row.
    top: usize,
    w: usize,
    px: Samples,
}

impl Rows {
    /// Colour on the scale of 8 bits.
    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 3] {
        let k = ((y - self.top) * self.w + x) * 4;
        match &self.px {
            Samples::Eight(v) => [v[k] as f32, v[k + 1] as f32, v[k + 2] as f32],
            Samples::Sixteen(v) => [v[k] as f32 / 257.0, v[k + 1] as f32 / 257.0, v[k + 2] as f32 / 257.0],
        }
    }

    #[inline]
    fn seen(&self, x: usize, y: usize) -> bool {
        let k = ((y - self.top) * self.w + x) * 4 + 3;
        match &self.px {
            Samples::Eight(v) => v[k] >= 128,
            Samples::Sixteen(v) => v[k] >= 1 << 15,
        }
    }

    fn deep(&self) -> bool {
        matches!(self.px, Samples::Sixteen(_))
    }
}

/// Reads the rows `from..to` of a TIFF written by nona (all of them if they
/// cannot be read apart).
fn read_rows(path: &Path, from: usize, to: usize) -> Result<Rows> {
    use tiff::decoder::{Decoder, DecodingResult};
    let part = || -> Option<Rows> {
        let mut d = Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?)).ok()?.with_limits(tiff::decoder::Limits::unlimited());
        let (w, h) = d.dimensions().ok()?;
        if !matches!(d.colortype().ok()?, tiff::ColorType::RGBA(8) | tiff::ColorType::RGBA(16)) || d.get_chunk_type() != tiff::decoder::ChunkType::Strip {
            return None;
        }
        let (cw, ch) = d.chunk_dimensions();
        let to = to.min(h as usize);
        if cw != w || ch == 0 || from >= to {
            return None;
        }
        let ch = ch as usize;
        let first = from / ch;
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for k in first..to.div_ceil(ch) {
            match d.read_chunk(k as u32).ok()? {
                DecodingResult::U8(v) => a.extend_from_slice(&v),
                DecodingResult::U16(v) => b.extend_from_slice(&v),
                _ => return None,
            }
        }
        let px = if b.is_empty() { Samples::Eight(a) } else { Samples::Sixteen(b) };
        let rows = Rows { top: first * ch, w: w as usize, px };
        let n = match &rows.px {
            Samples::Eight(v) => v.len(),
            Samples::Sixteen(v) => v.len(),
        };
        (n >= (to - first * ch) * w as usize * 4).then_some(rows)
    };
    if let Some(r) = part() {
        return Ok(r);
    }
    let img = image::open(path).with_context(|| format!("lecture de {}", path.display()))?;
    let w = img.width() as usize;
    let px = match img {
        DynamicImage::ImageRgba16(_) | DynamicImage::ImageRgb16(_) => Samples::Sixteen(img.to_rgba16().into_raw()),
        _ => Samples::Eight(img.to_rgba8().into_raw()),
    };
    Ok(Rows { top: 0, w, px })
}

/// A picture on the grid of the seams.
struct Thumb {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    /// Mean colour, and share of the cell the picture covers.
    px: Vec<[f32; 4]>,
    /// The same colour less its surroundings.
    detail: Vec<[f32; 3]>,
    /// What it costs to take each cell from it; infinite: nothing there.
    price: Vec<f32>,
}

struct Layer {
    path: PathBuf,
    /// Its place on the canvas.
    x: i64,
    y: i64,
    w: usize,
    h: usize,
    /// Where each row has something to show, along the canvas.
    spans: Vec<Vec<(u32, u32)>>,
    thumb: Thumb,
    deep: bool,
}

impl Layer {
    #[inline]
    fn shows(&self, x: usize, y: usize) -> bool {
        let r = y as i64 - self.y;
        r >= 0 && self.spans.get(r as usize).is_some_and(|s| s.iter().any(|&(a, b)| (a..b).contains(&(x as u32))))
    }
}

struct Canvas {
    w: usize,
    h: usize,
    wrap: bool,
    /// Pixels in a cell of the grid.
    q: usize,
    gw: usize,
    gh: usize,
}

impl Canvas {
    fn new(w: usize, h: usize, wrap: bool) -> Canvas {
        let mut q = 1;
        while w.max(h) > GRID * q && q < COARSE {
            q *= 2;
        }
        Canvas { w, h, wrap, q, gw: w.div_ceil(q), gh: h.div_ceil(q) }
    }
}

fn open_layer(path: &Path, c: &Canvas, left: i64, top: i64) -> Result<Option<Layer>> {
    let (px, py) = imageops::tiff_position(path)?;
    let (x, y) = (px - left, py - top);
    let rows = read_rows(path, 0, usize::MAX)?;
    let w = rows.w;
    let h = match &rows.px {
        Samples::Eight(v) => v.len(),
        Samples::Sixteen(v) => v.len(),
    } / 4
        / w.max(1);
    // --- where it shows something
    let mut spans = Vec::with_capacity(h);
    for r in 0..h {
        let mut s: Vec<(u32, u32)> = vec![];
        if (0..c.h as i64).contains(&(y + r as i64)) {
            let mut start = None;
            let (a, b) = ((-x).clamp(0, w as i64) as usize, (c.w as i64 - x).clamp(0, w as i64) as usize);
            for i in a..b {
                match (rows.seen(i, r), start) {
                    (true, None) => start = Some(i),
                    (false, Some(k)) => {
                        s.push(((k as i64 + x) as u32, (i as i64 + x) as u32));
                        start = None;
                    }
                    _ => {}
                }
            }
            if let Some(k) = start {
                s.push(((k as i64 + x) as u32, (b as i64 + x) as u32));
            }
        }
        spans.push(s);
    }
    let q = c.q as i64;
    let bounds = spans.iter().flatten().fold((u32::MAX, 0), |b, s| (b.0.min(s.0), b.1.max(s.1)));
    let lines = (spans.iter().position(|s| !s.is_empty()), spans.iter().rposition(|s| !s.is_empty()));
    let (Some(l0), Some(l1)) = lines else { return Ok(None) };
    // --- on the grid
    let (gx, gy) = (bounds.0 as usize / c.q, ((y + l0 as i64) / q) as usize);
    let (gw, gh) = ((bounds.1 as usize).div_ceil(c.q) - gx, ((y + l1 as i64) / q) as usize + 1 - gy);
    let mut sum = vec![[0f32; 4]; gw * gh];
    for (r, s) in spans.iter().enumerate() {
        for &(a, b) in s {
            let line = ((y + r as i64) / q) as usize - gy;
            for i in a..b {
                let v = rows.at((i as i64 - x) as usize, r);
                let o = &mut sum[line * gw + (i as usize / c.q - gx)];
                o[0] += v[0];
                o[1] += v[1];
                o[2] += v[2];
                o[3] += 1.0;
            }
        }
    }
    for (k, o) in sum.iter_mut().enumerate() {
        if o[3] > 0.0 {
            // cells cut by the right and bottom borders are whole all the same
            let (cx, cy) = ((gx + k % gw) * c.q, (gy + k / gw) * c.q);
            let area = (c.q.min(c.w - cx) * c.q.min(c.h - cy)) as f32;
            *o = [o[0] / o[3], o[1] / o[3], o[2] / o[3], (o[3] / area).min(1.0)];
        }
    }
    let round = c.wrap && gx == 0 && gw == c.gw;
    let detail = detail(&sum, gw, gh, round);
    let price = price(&sum, gw, gh, [gx == 0, gy == 0, gx + gw == c.gw, gy + gh == c.gh], round);
    Ok(Some(Layer { path: path.to_path_buf(), x, y, w, h, spans, deep: rows.deep(), thumb: Thumb { x: gx, y: gy, w: gw, h: gh, px: sum, detail, price } }))
}

/// Colours less their mean over a dozen cells: exposures differ, and are evened
/// out afterwards; what matters to a seam is what the pictures show.
fn detail(px: &[[f32; 4]], w: usize, h: usize, round: bool) -> Vec<[f32; 3]> {
    const R: i64 = 6;
    let mut t: Vec<[f32; 4]> = px.iter().map(|p| if p[3] > 0.5 { [p[0], p[1], p[2], 1.0] } else { [0.0; 4] }).collect();
    for (len, count, by, next) in [(w, h, 1usize, w), (h, w, w, 1usize)] {
        let mut out = t.clone();
        for c in 0..count {
            let at = |i: i64| -> [f32; 4] {
                let i = if by == 1 && round { i.rem_euclid(len as i64) } else if (0..len as i64).contains(&i) { i } else { return [0.0; 4] };
                t[c * next + i as usize * by]
            };
            let mut s = [0f32; 4];
            for i in -R..R {
                let v = at(i);
                (0..4).for_each(|k| s[k] += v[k]);
            }
            for i in 0..len as i64 {
                let (a, b) = (at(i + R), at(i - R - 1));
                (0..4).for_each(|k| s[k] += a[k] - if i > 0 { b[k] } else { 0.0 });
                out[c * next + i as usize * by] = s;
            }
        }
        t = out;
    }
    px.iter().zip(t).map(|(p, m)| if p[3] > 0.0 && m[3] > 0.5 { [p[0] - m[0] / m[3], p[1] - m[1] / m[3], p[2] - m[2] / m[3]] } else { [0.0; 3] }).collect()
}

/// Price of the middle of a picture against that of its edge: small, it only
/// settles what the seams leave open.
const MIDDLE: f32 = 0.12;
/// Cells the picture covers in part, or right at its edge: a last resort.
const RIM: f32 = 60.0;

fn price(px: &[[f32; 4]], w: usize, h: usize, open: [bool; 4], round: bool) -> Vec<f32> {
    // distance to the edge (chamfer); the border of the canvas is not one
    let far = (w + h) as f32;
    let mut d: Vec<f32> = px.iter().map(|p| if p[3] > 0.995 { far } else { 0.0 }).collect();
    let near = |d: &[f32], x: i64, y: i64| -> f32 {
        let x = if round { x.rem_euclid(w as i64) } else { x };
        if x < 0 {
            return if open[0] { far } else { 0.0 };
        }
        if y < 0 {
            return if open[1] { far } else { 0.0 };
        }
        if x >= w as i64 {
            return if open[2] { far } else { 0.0 };
        }
        if y >= h as i64 {
            return if open[3] { far } else { 0.0 };
        }
        d[y as usize * w + x as usize]
    };
    for pass in 0..if round { 4 } else { 2 } {
        let forward = pass % 2 == 0;
        for k in 0..w * h {
            let k = if forward { k } else { w * h - 1 - k };
            if d[k] == 0.0 {
                continue;
            }
            let (x, y, s) = ((k % w) as i64, (k / w) as i64, if forward { -1 } else { 1 });
            d[k] = d[k].min(near(&d, x + s, y) + 1.0).min(near(&d, x, y + s) + 1.0).min(near(&d, x + s, y + s) + 1.414).min(near(&d, x - s, y + s) + 1.414);
        }
    }
    let deepest = d.iter().copied().fold(1.0, f32::max);
    px.iter()
        .zip(&d)
        .map(|(p, &d)| match p[3] {
            c if c <= 0.0 => f32::INFINITY,
            c if c < 0.995 => RIM * (3.0 - 2.0 * c),
            _ if d < 2.0 => 0.3 * RIM,
            _ => MIDDLE * (1.0 - d / deepest).powi(2),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// seams

/// Price of a seam between two cells, before what the pictures show there.
const LENGTH: f32 = 1.5;
/// …where one of the two pictures shows nothing: nothing to compare.
const BLIND: f32 = 40.0;
/// Whole numbers for the cuts.
const UNIT: f32 = 16.0;

/// How much two pictures differ on a cell.
#[inline]
fn gap(a: &Thumb, b: &Thumb, x: usize, y: usize) -> f32 {
    let at = |t: &Thumb| -> Option<usize> {
        let (i, j) = (x.wrapping_sub(t.x), y.wrapping_sub(t.y));
        (i < t.w && j < t.h).then(|| j * t.w + i).filter(|&k| t.px[k][3] > 0.5)
    };
    let (Some(i), Some(j)) = (at(a), at(b)) else { return BLIND };
    let (p, q, r, s) = (&a.detail[i], &b.detail[j], &a.px[i], &b.px[j]);
    let fine: f32 = (0..3).map(|c| (p[c] - q[c]).abs()).sum();
    let wide: f32 = (0..3).map(|c| (r[c] - s[c]).abs()).sum();
    (fine / 3.0 + 0.1 * wide / 3.0).min(BLIND)
}

/// Fewer, larger cells to begin with.
const ROUGH: usize = 4;

impl Thumb {
    /// The same on cells `ROUGH` times as large.
    fn rough(&self) -> Thumb {
        let (x, y) = (self.x / ROUGH, self.y / ROUGH);
        let (w, h) = ((self.x + self.w).div_ceil(ROUGH) - x, (self.y + self.h).div_ceil(ROUGH) - y);
        let mut t = Thumb { x, y, w, h, px: vec![[0.0; 4]; w * h], detail: vec![[0.0; 3]; w * h], price: vec![0.0; w * h] };
        let mut n = vec![0f32; w * h];
        for k in 0..self.w * self.h {
            let o = ((self.y + k / self.w) / ROUGH - y) * w + ((self.x + k % self.w) / ROUGH - x);
            let (p, d) = (self.px[k], self.detail[k]);
            if p[3] > 0.0 {
                n[o] += 1.0;
                (0..4).for_each(|c| t.px[o][c] += p[c]);
                (0..3).for_each(|c| t.detail[o][c] += d[c]);
                t.price[o] += self.price[k];
            }
        }
        // a cell counts for its area, a seam for its length: the price of a
        // place weighs more against that of the seams
        let whole = (ROUGH * ROUGH) as f32;
        for (o, &n) in n.iter().enumerate() {
            if n > 0.0 {
                (0..3).for_each(|c| t.px[o][c] /= n);
                (0..3).for_each(|c| t.detail[o][c] /= n);
                t.px[o][3] /= whole;
                t.price[o] = (t.price[o] + (whole - n) * RIM) / ROUGH as f32;
            } else {
                t.price[o] = f32::INFINITY;
            }
        }
        t
    }
}

/// Which picture each cell is taken from.
fn seams(layers: &[&Thumb], c: &Canvas, ctx: &JobCtx) -> Result<Vec<u16>> {
    if c.gw.min(c.gh) < 24 * ROUGH {
        return cuts(layers, c, None, ctx);
    }
    // where they go, roughly; then their exact course, near there only
    let rough = Canvas { gw: c.gw.div_ceil(ROUGH), gh: c.gh.div_ceil(ROUGH), q: c.q * ROUGH, ..*c };
    let small: Vec<Thumb> = layers.par_iter().map(|t| t.rough()).collect();
    let first = cuts(&small.iter().collect::<Vec<_>>(), &rough, None, &ctx.sub(0.0, 0.4))?;
    let owner: Vec<u16> = (0..c.gw * c.gh).map(|k| first[k / c.gw / ROUGH * rough.gw + k % c.gw / ROUGH]).collect();
    cuts(layers, c, Some(owner), &ctx.sub(0.4, 1.0))
}

/// Same, on this grid. `known`: an answer to improve, around its seams only.
fn cuts(layers: &[&Thumb], c: &Canvas, known: Option<Vec<u16>>, ctx: &JobCtx) -> Result<Vec<u16>> {
    let n = c.gw * c.gh;
    let mut owner = vec![NOBODY; n];
    let mut cost = vec![f32::INFINITY; n];
    let mut free = vec![known.is_none(); n];
    if let Some(known) = known {
        for (k, t) in layers.iter().enumerate() {
            for j in 0..t.h {
                for i in 0..t.w {
                    let o = (t.y + j) * c.gw + t.x + i;
                    if known[o] == k as u16 && t.price[j * t.w + i].is_finite() {
                        owner[o] = k as u16;
                        cost[o] = f32::NEG_INFINITY;
                    }
                }
            }
        }
        const NEAR: i64 = 2 * ROUGH as i64;
        for (k, _) in owner.iter().enumerate() {
            let (x, y) = (k % c.gw, k / c.gw);
            let right = if x + 1 < c.gw { k + 1 } else if c.wrap { k + 1 - c.gw } else { k };
            let below = if y + 1 < c.gh { k + c.gw } else { k };
            if owner[k] == owner[right] && owner[k] == owner[below] && owner[k] != NOBODY {
                continue;
            }
            for b in (y as i64 - NEAR).max(0)..=(y as i64 + NEAR).min(c.gh as i64 - 1) {
                for a in x as i64 - NEAR..=x as i64 + NEAR {
                    let a = if c.wrap { a.rem_euclid(c.gw as i64) } else { a.clamp(0, c.gw as i64 - 1) };
                    free[b as usize * c.gw + a as usize] = true;
                }
            }
        }
    }
    for (k, t) in layers.iter().enumerate() {
        for j in 0..t.h {
            for i in 0..t.w {
                let (p, o) = (t.price[j * t.w + i], (t.y + j) * c.gw + t.x + i);
                if p < cost[o] {
                    cost[o] = p;
                    owner[o] = k as u16;
                }
            }
        }
    }
    let price = |k: u16, x: usize, y: usize| -> f32 {
        let t = layers[k as usize];
        let (i, j) = (x.wrapping_sub(t.x), y.wrapping_sub(t.y));
        if i < t.w && j < t.h { t.price[j * t.w + i] } else { f32::INFINITY }
    };
    // between two neighbours p and q of different owners
    let edge = |p: (usize, usize), a: u16, q: (usize, usize), b: u16| -> f32 {
        if a == b || a == NOBODY || b == NOBODY {
            return 0.0;
        }
        let (a, b) = (layers[a as usize], layers[b as usize]);
        LENGTH + gap(a, b, p.0, p.1) + gap(a, b, q.0, q.1)
    };
    let next = |x: usize, y: usize| -> [Option<(usize, usize)>; 4] {
        let right = if x + 1 < c.gw { Some(x + 1) } else if c.wrap && c.gw > 2 { Some(0) } else { None };
        let left = if x > 0 { Some(x - 1) } else if c.wrap && c.gw > 2 { Some(c.gw - 1) } else { None };
        [right.map(|x| (x, y)), (y + 1 < c.gh).then_some((x, y + 1)), left.map(|x| (x, y)), (y > 0).then(|| (x, y - 1))]
    };
    const ROUNDS: usize = 3;
    // (a picture is tried again only if something changed around)
    let mut changed: Vec<bool> = vec![true; layers.len()];
    for round in 0..ROUNDS {
        let mut again = vec![false; layers.len()];
        for (k, t) in layers.iter().enumerate() {
            ctx.check()?;
            ctx.detail("blend", "Tracé des coutures…", format!("{} sur {}", k + 1, layers.len()), (round * layers.len() + k) as f32 / (ROUNDS * layers.len()) as f32, (round * layers.len() + k + 1) as f32 / (ROUNDS * layers.len()) as f32);
            if !changed[k] {
                continue;
            }
            let me = k as u16;
            // the cells it could take
            let mut node = vec![u32::MAX; t.w * t.h];
            let mut cells: Vec<(usize, usize)> = Vec::new();
            for j in 0..t.h {
                for i in 0..t.w {
                    if t.price[j * t.w + i].is_finite() && free[(t.y + j) * c.gw + t.x + i] && owner[(t.y + j) * c.gw + t.x + i] != me {
                        node[j * t.w + i] = cells.len() as u32;
                        cells.push((t.x + i, t.y + j));
                    }
                }
            }
            if cells.is_empty() {
                continue;
            }
            let id = |x: usize, y: usize| -> Option<usize> {
                let (i, j) = (x.wrapping_sub(t.x), y.wrapping_sub(t.y));
                (i < t.w && j < t.h).then(|| node[j * t.w + i]).filter(|&v| v != u32::MAX).map(|v| v as usize)
            };
            let whole = |v: f32| (v.min(4000.0) * UNIT).round() as i32;
            let mut g = Graph::new(cells.len(), 2 * cells.len());
            for (v, &(x, y)) in cells.iter().enumerate() {
                let was = owner[y * c.gw + x];
                g.prefer(v, whole(price(me, x, y)) - whole(price(was, x, y)));
                for (side, q) in next(x, y).into_iter().enumerate() {
                    let Some(q) = q else { continue };
                    let its = owner[q.1 * c.gw + q.0];
                    match id(q.0, q.1) {
                        Some(u) if side < 2 => {
                            // stay/stay, stay/change, change/stay (change/change: no seam)
                            let (b, e) = (whole(edge((x, y), was, q, me)), whole(edge((x, y), me, q, its)));
                            let a = whole(edge((x, y), was, q, its)).min(b + e);
                            g.prefer(v, e - a);
                            g.prefer(u, -e);
                            g.link(v, u, b + e - a);
                        }
                        Some(_) => {}
                        None => g.prefer(v, whole(edge((x, y), me, q, its)) - whole(edge((x, y), was, q, its))),
                    }
                }
            }
            g.cut();
            let mut moved = 0;
            for (v, &(x, y)) in cells.iter().enumerate() {
                if g.at_sink(v) {
                    let o = &mut owner[y * c.gw + x];
                    again[*o as usize] = true;
                    *o = me;
                    moved += 1;
                }
            }
            if moved > 0 {
                // those next to it may want to answer
                for (o, l) in layers.iter().enumerate() {
                    if o != k && l.x < t.x + t.w && t.x < l.x + l.w && l.y < t.y + t.h && t.y < l.y + l.h {
                        again[o] = true;
                    }
                }
            }
        }
        if !again.iter().any(|&a| a) {
            break;
        }
        changed = again;
    }
    Ok(owner)
}

// ---------------------------------------------------------------------------
// scales

/// Half the size: each value from four in a row, 1 3 3 1.
fn reduce<const N: usize>(src: &[[f32; N]], w: usize, h: usize) -> Vec<[f32; N]> {
    let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
    let mut mid = vec![[0f32; N]; hw * h];
    for y in 0..h {
        let line = &src[y * w..(y + 1) * w];
        for x in 0..hw {
            let i = 2 * x;
            let (a, b, c, d) = (&line[i.saturating_sub(1)], &line[i], &line[(i + 1).min(w - 1)], &line[(i + 2).min(w - 1)]);
            let o = &mut mid[y * hw + x];
            for k in 0..N {
                o[k] = 0.125 * (a[k] + d[k]) + 0.375 * (b[k] + c[k]);
            }
        }
    }
    let mut out = vec![[0f32; N]; hw * hh];
    for y in 0..hh {
        let i = 2 * y;
        let row = |r: usize| &mid[r * hw..(r + 1) * hw];
        let (a, b, c, d) = (row(i.saturating_sub(1)), row(i), row((i + 1).min(h - 1)), row((i + 2).min(h - 1)));
        for (x, o) in out[y * hw..(y + 1) * hw].iter_mut().enumerate() {
            for k in 0..N {
                o[k] = 0.125 * (a[x][k] + d[x][k]) + 0.375 * (b[x][k] + c[x][k]);
            }
        }
    }
    out
}

/// Twice the size (`w`×`h` when done), in between the values.
fn expand(src: &[[f32; 3]], w: usize, h: usize) -> Vec<[f32; 3]> {
    let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
    let other = |i: usize, n: usize| if i % 2 == 0 { (i / 2).saturating_sub(1) } else { (i / 2 + 1).min(n - 1) };
    let mut mid = vec![[0f32; 3]; w * hh];
    for y in 0..hh {
        let line = &src[y * hw..(y + 1) * hw];
        for x in 0..w {
            let (a, b) = (&line[x / 2], &line[other(x, hw)]);
            mid[y * w + x] = [0.75 * a[0] + 0.25 * b[0], 0.75 * a[1] + 0.25 * b[1], 0.75 * a[2] + 0.25 * b[2]];
        }
    }
    let mut out = vec![[0f32; 3]; w * h];
    for y in 0..h {
        let (a, b) = (&mid[y / 2 * w..(y / 2 + 1) * w], &mid[other(y, hh) * w..(other(y, hh) + 1) * w]);
        for (x, o) in out[y * w..(y + 1) * w].iter_mut().enumerate() {
            *o = [0.75 * a[x][0] + 0.25 * b[x][0], 0.75 * a[x][1] + 0.25 * b[x][1], 0.75 * a[x][2] + 0.25 * b[x][2]];
        }
    }
    out
}

/// The scales of a picture known in part (weights in the last value): `count`
/// halvings. What it does not show is made up from the coarser scales, down
/// from `last` when it is given (that of the coarsest one).
fn scales(base: Vec<[f32; 4]>, w: usize, h: usize, count: usize, last: Option<Vec<[f32; 3]>>) -> Vec<Vec<[f32; 3]>> {
    let mut size = vec![(w, h)];
    let mut known = vec![base];
    for l in 0..count {
        let (w, h) = size[l];
        size.push((w.div_ceil(2), h.div_ceil(2)));
        // (the last one is given: no need to work it out)
        if l + 1 < count || last.is_none() {
            let r = reduce(&known[l], w, h);
            known.push(r);
        }
    }
    let mut out: Vec<Vec<[f32; 3]>> = vec![vec![]; count + 1];
    out[count] = last.unwrap_or_else(|| {
        // the coarsest: its mean where nothing is known
        let t = &known[count];
        let s = t.iter().fold([0f32; 4], |s, v| [s[0] + v[0], s[1] + v[1], s[2] + v[2], s[3] + v[3]]);
        let m = if s[3] > 1e-6 { [s[0] / s[3], s[1] / s[3], s[2] / s[3]] } else { [0.0; 3] };
        t.iter().map(|v| if v[3] > 1e-4 { [v[0] / v[3], v[1] / v[3], v[2] / v[3]] } else { m }).collect()
    });
    for l in (0..count).rev() {
        let (w, h) = size[l];
        let mut made = expand(&out[l + 1], w, h);
        for (m, v) in made.iter_mut().zip(&known[l]) {
            if v[3] > 1e-4 {
                *m = [v[0] / v[3], v[1] / v[3], v[2] / v[3]];
            }
        }
        out[l] = made;
    }
    out
}

/// Adds to `sum` (`sw` wide, from `(ox, oy)` on) the scales of a picture less
/// the next coarser ones, each weighted by the share it has there.
fn add_scales(sum: &mut [Vec<[f32; 4]>], sw: usize, (ox, oy): (usize, usize), g: &[Vec<[f32; 3]>], share: Vec<[f32; 1]>, w: usize, h: usize, whole: bool) {
    let count = g.len() - 1;
    let (mut w, mut h, mut sw, mut ox, mut oy) = (w, h, sw, ox, oy);
    let mut m = share;
    for l in 0..if whole { count + 1 } else { count } {
        let coarse = if l < count { expand(&g[l + 1], w, h) } else { vec![[0.0; 3]; w * h] };
        for y in 0..h {
            let o = &mut sum[l][(oy + y) * sw + ox..][..w];
            for (x, o) in o.iter_mut().enumerate() {
                let k = y * w + x;
                let s = m[k][0];
                if s > 0.0 {
                    for c in 0..3 {
                        o[c] += s * (g[l][k][c] - coarse[k][c]);
                    }
                    o[3] += s;
                }
            }
        }
        if l + 1 < count + usize::from(whole) {
            m = reduce(&m, w, h);
        }
        (w, h, sw, ox, oy) = (w.div_ceil(2), h.div_ceil(2), sw.div_ceil(2), ox / 2, oy / 2);
    }
}

fn collapse(sum: Vec<Vec<[f32; 4]>>, w: usize, h: usize, last: Option<Vec<[f32; 3]>>) -> Vec<[f32; 3]> {
    let count = sum.len() - usize::from(last.is_none());
    let mut size = vec![(w, h)];
    for l in 0..count {
        size.push((size[l].0.div_ceil(2), size[l].1.div_ceil(2)));
    }
    let mut sum = sum;
    let even = |s: &[f32; 4]| if s[3] > 0.0 { [s[0] / s[3], s[1] / s[3], s[2] / s[3]] } else { [0.0; 3] };
    let mut now = last.unwrap_or_else(|| sum.pop().unwrap_or_default().iter().map(even).collect());
    for l in (0..count).rev() {
        let (w, h) = size[l];
        let mut up = expand(&now, w, h);
        for (u, s) in up.iter_mut().zip(&sum[l]) {
            let s = even(s);
            (0..3).for_each(|c| u[c] += s[c]);
        }
        now = up;
    }
    now
}

// ---------------------------------------------------------------------------

/// Owner of each pixel of a part of the canvas, from that of the cells: smooth
/// lines in place of their corners, and only pictures that show the pixel.
struct Owners<'a> {
    c: &'a Canvas,
    cells: &'a [u16],
    layers: &'a [Layer],
}

impl Owners<'_> {
    fn cell(&self, x: i64, y: i64) -> u16 {
        let x = if self.c.wrap { x.rem_euclid(self.c.gw as i64) } else { x.clamp(0, self.c.gw as i64 - 1) };
        self.cells[y.clamp(0, self.c.gh as i64 - 1) as usize * self.c.gw + x as usize]
    }

    fn at(&self, x: usize, y: usize) -> u16 {
        let q = self.c.q as f32;
        let (u, v) = ((x as f32 + 0.5) / q - 0.5, (y as f32 + 0.5) / q - 0.5);
        let (i, j) = (u.floor(), v.floor());
        let (a, b) = (u - i, v - j);
        let (i, j) = (i as i64, j as i64);
        let near = [self.cell(i, j), self.cell(i + 1, j), self.cell(i, j + 1), self.cell(i + 1, j + 1)];
        let shows = |k: u16| k != NOBODY && self.layers[k as usize].shows(x, y);
        if near[1] == near[0] && near[2] == near[0] && near[3] == near[0] && shows(near[0]) {
            return near[0];
        }
        let weight = [(1.0 - a) * (1.0 - b), a * (1.0 - b), (1.0 - a) * b, a * b];
        let mut best = (NOBODY, 0f32);
        for k in near {
            if shows(k) {
                let w: f32 = near.iter().zip(weight).filter(|n| *n.0 == k).map(|n| n.1).sum();
                if w > best.1 {
                    best = (k, w);
                }
            }
        }
        if best.0 != NOBODY {
            return best.0;
        }
        // along the edges: whoever shows it, deepest inside
        let (gx, gy) = (x / self.c.q, y / self.c.q);
        let mut best = (NOBODY, f32::INFINITY);
        for (k, l) in self.layers.iter().enumerate() {
            if l.shows(x, y) {
                let t = &l.thumb;
                let (i, j) = (gx.wrapping_sub(t.x), gy.wrapping_sub(t.y));
                let p = if i < t.w && j < t.h { t.price[j * t.w + i].min(1e6) } else { 1e6 };
                if p < best.1 {
                    best = (k as u16, p);
                }
            }
        }
        best.0
    }
}

/// Gives the places nobody shows to their neighbours: the scales need one.
fn spread(owner: &mut [u16], w: usize) {
    let h = owner.len() / w.max(1);
    for y in 0..h {
        let row = &mut owner[y * w..(y + 1) * w];
        for x in 1..w {
            if row[x] == NOBODY {
                row[x] = row[x - 1];
            }
        }
        for x in (0..w.saturating_sub(1)).rev() {
            if row[x] == NOBODY {
                row[x] = row[x + 1];
            }
        }
    }
    for y in 1..h {
        if owner[y * w] == NOBODY {
            owner.copy_within((y - 1) * w..y * w, y * w);
        }
    }
    for y in (0..h.saturating_sub(1)).rev() {
        if owner[y * w] == NOBODY {
            owner.copy_within((y + 1) * w..(y + 2) * w, y * w);
        }
    }
}

/// Joins the pictures `files` (written by nona) over the part `crop` of the
/// canvas. `wrap`: its left and right borders meet.
pub fn merge(files: &[PathBuf], crop: CropLrtb, wrap: bool, ctx: &JobCtx) -> Result<DynamicImage> {
    let (w, h) = ((crop.right - crop.left).max(1) as usize, (crop.bottom - crop.top).max(1) as usize);
    let c = Canvas::new(w, h, wrap);
    let began = std::time::Instant::now();
    let tell = |what: &str| {
        if std::env::var_os("PANOCRAFT_VERBOSE").is_some() {
            eprintln!("  fusion : {what} à {:.1} s", began.elapsed().as_secs_f32());
        }
    };
    let done = std::sync::atomic::AtomicUsize::new(0);
    const LABEL: &str = "Fusion des images…";
    let read = ctx.sub(0.0, 0.25);
    read.count("blend", LABEL, 0, files.len(), "images");
    let threads = threads(files, 8.0);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
    let layers: Vec<Layer> = pool
        .install(|| {
            files
                .par_iter()
                .map(|p| {
                    ctx.check()?;
                    let l = open_layer(p, &c, crop.left, crop.top)?;
                    read.count("blend", LABEL, done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1, files.len(), "images");
                    Ok(l)
                })
                .collect::<Result<Vec<_>>>()
        })?
        .into_iter()
        .flatten()
        .collect();
    let deep = layers.iter().any(|l| l.deep);
    tell("lecture");
    let cells = seams(&layers.iter().map(|l| &l.thumb).collect::<Vec<_>>(), &c, &ctx.sub(0.25, 0.5))?;

    tell("coutures");
    // --- the coarse scales, everywhere at once. A canvas that wraps goes on a
    // little beyond its borders.
    let beyond = if wrap { (w / 2).div_ceil(COARSE).min(2048 / COARSE).max(AROUND / COARSE + 1) * COARSE } else { 0 };
    let (cw, ch) = ((w + 2 * beyond).div_ceil(COARSE), h.div_ceil(COARSE));
    // cells of the grid in each coarse one
    let k = COARSE / c.q;
    let column = |x: usize| -> usize {
        // place of a column of the grid, extended
        let x = (x * c.q + c.q / 2) as i64 - beyond as i64;
        if wrap { x.rem_euclid(w as i64) as usize / c.q } else { x as usize / c.q }
    };
    let mut filled = cells.clone();
    spread(&mut filled, c.gw);
    let mut levels = 0;
    while levels < 5 && (cw.min(ch) >> levels) > 6 {
        levels += 1;
    }
    let coarse: Vec<(Vec<[f32; 4]>, Vec<[f32; 1]>)> = layers
        .par_iter()
        .enumerate()
        .map(|(n, l)| {
            let t = &l.thumb;
            let mut px = vec![[0f32; 4]; cw * ch];
            let mut share = vec![[0f32; 1]; cw * ch];
            for y in 0..ch * k {
                let gy = y.min(c.gh - 1);
                for x in 0..cw * k {
                    let gx = column(x);
                    let o = y / k * cw + x / k;
                    if filled[gy * c.gw + gx.min(c.gw - 1)] == n as u16 {
                        share[o][0] += 1.0 / (k * k) as f32;
                    }
                    let (i, j) = (gx.wrapping_sub(t.x), y.wrapping_sub(t.y));
                    if i < t.w && j < t.h {
                        let p = t.px[j * t.w + i];
                        let part = p[3] / (k * k) as f32;
                        (0..3).for_each(|v| px[o][v] += p[v] * part);
                        px[o][3] += part;
                    }
                }
            }
            (px, share)
        })
        .collect();
    let sizes = {
        let mut v = vec![(cw, ch)];
        (0..levels).for_each(|l| v.push((v[l].0.div_ceil(2), v[l].1.div_ceil(2))));
        v
    };
    let mut sum: Vec<Vec<[f32; 4]>> = sizes.iter().map(|s| vec![[0f32; 4]; s.0 * s.1]).collect();
    // What a picture does not show is taken from all the others, moved to its
    // own exposure: where they agree, it is as if it had seen everything.
    let all: Vec<[f32; 3]> = {
        let mut t = vec![[0f32; 4]; cw * ch];
        for (px, _) in &coarse {
            t.iter_mut().zip(px).for_each(|(t, p)| (0..4).for_each(|c| t[c] += p[c]));
        }
        scales(t, cw, ch, levels, None).swap_remove(0)
    };
    let whole: Vec<(Vec<Vec<[f32; 3]>>, Vec<[f32; 1]>)> = coarse
        .into_par_iter()
        .map(|(px, share)| {
            // (cells it shows in part would compare one side to a whole)
            let full = if px.iter().any(|p| p[3] > 0.98) { 0.98 } else { 1e-3 };
            let gap = px.iter().zip(&all).map(|(p, a)| if p[3] > full { [p[0] / p[3] - a[0], p[1] / p[3] - a[1], p[2] / p[3] - a[2], 1.0] } else { [0.0; 4] }).collect();
            let gap = scales(gap, cw, ch, levels, None).swap_remove(0);
            let px = gap.iter().zip(&all).map(|(g, a)| [g[0] + a[0], g[1] + a[1], g[2] + a[2], 1.0]).collect();
            (scales(px, cw, ch, levels, None), share)
        })
        .collect();
    let mut base: Vec<Vec<[f32; 3]>> = Vec::with_capacity(layers.len());
    for (g, share) in whole {
        add_scales(&mut sum, cw, (0, 0), &g, share, cw, ch, true);
        base.extend(g.into_iter().next());
    }
    let broad = collapse(sum, cw, ch, None);
    tell("grandes échelles");
    ctx.check()?;

    // --- the fine ones, by tiles, row of tiles after row of tiles
    let mut out8 = if deep { vec![] } else { vec![0u8; w * h * 4] };
    let mut out16 = if deep { vec![0u16; w * h * 4] } else { vec![] };
    let owners = Owners { c: &c, cells: &cells, layers: &layers };
    let (tiles, bands) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let write = ctx.sub(0.5, 1.0);
    for band in 0..bands {
        ctx.check()?;
        write.count("blend", LABEL, band, bands, "bandes");
        let (y0, y1) = (band * TILE, ((band + 1) * TILE).min(h));
        let (ya, yb) = (y0.saturating_sub(AROUND), (y1 + AROUND).min(h));
        let rows: Vec<Option<Rows>> = pool.install(|| {
            layers
                .par_iter()
                .map(|l| {
                    let (a, b) = ((ya as i64 - l.y).max(0), (yb as i64 - l.y).min(l.h as i64));
                    if a < b { read_rows(&l.path, a as usize, b as usize).map(Some) } else { Ok(None) }
                })
                .collect::<Result<_>>()
        })?;
        let parts: Vec<(usize, usize, Vec<[f32; 3]>, Vec<bool>)> = pool.install(|| {
            (0..tiles)
                .into_par_iter()
                .map(|t| {
                    let (x0, x1) = (t * TILE, ((t + 1) * TILE).min(w));
                    // extended columns, from the coarse grid
                    let xa = (x0 + beyond).saturating_sub(AROUND);
                    let xb = (x1 + beyond + AROUND).min(cw * COARSE).next_multiple_of(COARSE);
                    let yb = (y1 + AROUND).min(ch * COARSE).next_multiple_of(COARSE);
                    let (tw, th) = (xb - xa, yb - ya);
                    let place = |x: usize| -> Option<usize> {
                        let x = (x + xa) as i64 - beyond as i64;
                        if wrap { Some(x.rem_euclid(w as i64) as usize) } else { ((0..w as i64).contains(&x)).then_some(x as usize) }
                    };
                    let columns: Vec<Option<usize>> = (0..tw).map(place).collect();
                    let mut owner = vec![NOBODY; tw * th];
                    for y in 0..th.min(h - ya) {
                        for (x, at) in columns.iter().enumerate() {
                            if let Some(at) = at {
                                owner[y * tw + x] = owners.at(*at, y + ya);
                            }
                        }
                    }
                    let seen: Vec<bool> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| owner[(y - ya) * tw + x + beyond - xa] != NOBODY).collect();
                    spread(&mut owner, tw);
                    let mut sum: Vec<Vec<[f32; 4]>> = (0..FINE).map(|l| vec![[0f32; 4]; (tw >> l) * (th >> l)]).collect();
                    let mut there: Vec<u16> = owner.clone();
                    there.sort_unstable();
                    there.dedup();
                    for n in there.into_iter().filter(|&n| n != NOBODY) {
                        // around what it owns
                        let mut b = (tw, 0, th, 0);
                        for (i, _) in owner.iter().enumerate().filter(|o| *o.1 == n) {
                            let (x, y) = (i % tw, i / tw);
                            b = (b.0.min(x), b.1.max(x + 1), b.2.min(y), b.3.max(y + 1));
                        }
                        const M: usize = 96;
                        let (bx, by) = (b.0.saturating_sub(M) / COARSE * COARSE, b.2.saturating_sub(M) / COARSE * COARSE);
                        let (bw, bh) = ((b.1 + M).next_multiple_of(COARSE).min(tw) - bx, (b.3 + M).next_multiple_of(COARSE).min(th) - by);
                        let l = &layers[n as usize];
                        let mut px = vec![[0f32; 4]; bw * bh];
                        let mut share = vec![[0f32; 1]; bw * bh];
                        for y in 0..bh {
                            let cy = y + by + ya;
                            let r = cy as i64 - l.y;
                            let line = if cy < h && r >= 0 { rows[n as usize].as_ref().filter(|_| (r as usize) < l.h) } else { None };
                            for x in 0..bw {
                                if owner[(y + by) * tw + x + bx] == n {
                                    share[y * bw + x][0] = 1.0;
                                }
                                let (Some(line), Some(at)) = (line, columns[x + bx]) else { continue };
                                let i = at as i64 - l.x;
                                if i >= 0 && (i as usize) < l.w && line.seen(i as usize, r as usize) {
                                    let v = line.at(i as usize, r as usize);
                                    px[y * bw + x] = [v[0], v[1], v[2], 1.0];
                                }
                            }
                        }
                        let (gx, gy) = ((xa + bx) / COARSE, (ya + by) / COARSE);
                        let last: Vec<[f32; 3]> = (0..bh / COARSE).flat_map(|y| base[n as usize][(gy + y) * cw + gx..][..bw / COARSE].iter().copied()).collect();
                        let g = scales(px, bw, bh, FINE, Some(last));
                        add_scales(&mut sum, tw, (bx, by), &g, share, bw, bh, false);
                    }
                    let last: Vec<[f32; 3]> = (0..th / COARSE).flat_map(|y| broad[(ya / COARSE + y) * cw + xa / COARSE..][..tw / COARSE].iter().copied()).collect();
                    let all = collapse(sum, tw, th, Some(last));
                    let core: Vec<[f32; 3]> = (y0..y1).flat_map(|y| all[(y - ya) * tw + x0 + beyond - xa..][..x1 - x0].iter().copied()).collect();
                    (x0, x1, core, seen)
                })
                .collect()
        });
        for (x0, x1, core, seen) in parts {
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y - y0) * (x1 - x0) + x - x0;
                    if !seen[i] {
                        continue;
                    }
                    let o = (y * w + x) * 4;
                    if deep {
                        (0..3).for_each(|v| out16[o + v] = (core[i][v] * 257.0).round().clamp(0.0, 65535.0) as u16);
                        out16[o + 3] = u16::MAX;
                    } else {
                        (0..3).for_each(|v| out8[o + v] = core[i][v].round().clamp(0.0, 255.0) as u8);
                        out8[o + 3] = 255;
                    }
                }
            }
        }
    }
    tell("détails");
    write.report("blend", LABEL, 1.0);
    Ok(if deep {
        DynamicImage::ImageRgba16(image::ImageBuffer::from_raw(w as u32, h as u32, out16).context("taille")?)
    } else {
        DynamicImage::ImageRgba8(RgbaImage::from_raw(w as u32, h as u32, out8).context("taille")?)
    })
}

/// How many pictures can be open at the same time in the memory left, at so many
/// bytes a pixel.
pub(crate) fn threads(files: &[PathBuf], bytes: f64) -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    let largest = files.iter().filter_map(|f| image::image_dimensions(f).ok()).map(|(w, h)| w as f64 * h as f64).fold(1e6, f64::max);
    // (a tile takes some 60 MB)
    let each = (largest * bytes).max(60e6);
    let room = crate::job::free_memory().map_or(usize::MAX, |m| (m as f64 * 0.5 / each) as usize);
    cores.min(room).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Writes pictures as nona does (cropped, with their position) and joins them.
    fn join(name: &str, layers: Vec<(i64, i64, RgbaImage)>, w: i64, h: i64, wrap: bool) -> RgbaImage {
        use tiff::encoder::{colortype, Rational, TiffEncoder};
        use tiff::tags::Tag;
        let dir = std::env::temp_dir().join(format!("panocraft_merge_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut files = vec![];
        for (k, (x, y, img)) in layers.iter().enumerate() {
            let f = dir.join(format!("layer{k}.tif"));
            let mut t = TiffEncoder::new(std::fs::File::create(&f).unwrap()).unwrap();
            let mut i = t.new_image::<colortype::RGBA8>(img.width(), img.height()).unwrap();
            i.resolution(tiff::tags::ResolutionUnit::Inch, Rational { n: 1, d: 1 });
            i.encoder().write_tag(Tag::Unknown(286), Rational { n: *x as u32, d: 1 }).unwrap();
            i.encoder().write_tag(Tag::Unknown(287), Rational { n: *y as u32, d: 1 }).unwrap();
            i.write_data(img.as_raw()).unwrap();
            files.push(f);
        }
        let out = merge(&files, CropLrtb { left: 0, right: w, top: 0, bottom: h }, wrap, &JobCtx::silent()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        out.to_rgba8()
    }

    /// Fine and broad detail, the same whatever the picture.
    fn scene(x: i64, y: i64, w: i64) -> [f32; 3] {
        let a = x.rem_euclid(w) as f32 / w as f32 * std::f32::consts::TAU;
        let grain = ((x.rem_euclid(w) * 7919 + y * 104_729) % 41) as f32;
        [120.0 + 50.0 * a.sin() + grain, 110.0 + 40.0 * (a * 3.0).cos() + 0.02 * y as f32 + grain, 90.0 + grain]
    }

    fn cut(x: i64, y: i64, w: u32, h: u32, whole: i64, more: f32) -> (i64, i64, RgbaImage) {
        (x, y, RgbaImage::from_fn(w, h, |i, j| {
            let c = scene(x + i as i64, y + j as i64, whole);
            Rgba([(c[0] + more) as u8, (c[1] + more) as u8, (c[2] + more) as u8, 255])
        }))
    }

    #[test]
    fn gives_back_what_the_pictures_agree_on() {
        // larger than a tile, of a size that divides by nothing
        let (w, h) = (1701, 917);
        let out = join("same", vec![cut(0, 0, 900, 917, w, 0.0), cut(701, 0, 1000, 600, w, 0.0), cut(650, 420, 1051, 497, w, 0.0)], w, h, false);
        for (x, y, p) in out.enumerate_pixels() {
            let c = scene(x as i64, y as i64, w).map(f32::floor);
            assert!(p[3] == 255 && (0..3).all(|k| (p[k] as f32 - c[k]).abs() <= 2.0), "{x} {y}: {p:?} {c:?}");
        }
    }

    #[test]
    fn exposures_meet_without_a_step_even_across_the_border() {
        let (w, h) = (2000i64, 500i64);
        let flat = |x: i64, w: u32, v: u8| (x, 0, RgbaImage::from_pixel(w, h as u32, Rgba([v, v, v, 255])));
        let out = join("step", vec![flat(0, 900, 100), flat(700, 900, 130), flat(1400, 600, 112)], w, h, true);
        for y in [0, 250, 499] {
            for x in 0..w as u32 {
                let (a, b) = (out.get_pixel(x, y)[0] as i32, out.get_pixel((x + 1) % w as u32, y)[0] as i32);
                assert!((a - b).abs() <= 2, "{x} {y}: {a} {b}");
            }
        }
        // …and each keeps its own tone far from the others
        assert!((out.get_pixel(1150, 250)[0] as i32 - 130).abs() < 9);
    }

    #[test]
    fn seams_go_round_what_moved() {
        // someone stands across the middle of the overlap, in one picture only
        let (w, h) = (1200i64, 600i64);
        let mut a = cut(0, 0, 750, 600, w, 0.0);
        for (x, y, p) in a.2.enumerate_pixels_mut() {
            if (560..640).contains(&x) && (200..450).contains(&y) {
                *p = Rgba([250, 20, 20, 255]);
            }
        }
        let out = join("moved", vec![a, cut(450, 0, 750, 600, w, 0.0)], w, h, false);
        let red = out.pixels().filter(|p| p[0] > 200 && p[1] < 60).count();
        let whole = 80 * 250;
        assert!(red == 0 || red > whole * 9 / 10, "{red} sur {whole}");
    }

    #[test]
    fn nothing_where_nothing_was_taken() {
        let (w, h) = (900i64, 700i64);
        let out = join("hole", vec![cut(0, 50, 500, 400, w, 0.0), cut(300, 200, 500, 450, w, 6.0)], w, h, false);
        for (x, y, p) in out.enumerate_pixels() {
            let inside = (x < 500 && (50..450).contains(&y)) || ((300..800).contains(&x) && (200..650).contains(&y));
            assert_eq!(p[3] == 255, inside, "{x} {y}");
        }
    }
}
