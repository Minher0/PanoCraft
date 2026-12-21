//! Quick smooth blending for the previews.
//!
//! Neighbouring frames rarely have the same exposure: joined edge to edge,
//! a clear sky breaks into patches that look like misplaced pictures. Here
//! each pixel takes its fine detail from the image whose edge is furthest
//! (crossing over to the next one quickly, so that nothing shows double),
//! while the broad tones are averaged over all the images that show it,
//! fading out towards their edges. What is left of the difference between an
//! image and its neighbours is spread widely over that image (see [`Rough`]):
//! an image paler at one corner would otherwise leave a stain where it is the
//! only one to show the sky.

use crate::imageops;
use anyhow::{bail, Result};
use image::RgbaImage;
use rayon::prelude::*;
use std::path::{Path, PathBuf};

/// Part of the canvas, filled by one image.
struct Layer {
    x: i64,
    y: i64,
    img: RgbaImage,
}

/// Broad tones and distance to the edge of a layer, over its own rectangle.
struct Prepared {
    layer: Layer,
    low: Vec<[f32; 3]>,
    depth: Vec<f32>,
    rough: Rough,
}

/// Cells of the coarse grid along the longest side of the canvas.
const CELLS: usize = 250;

/// Broad tones (and weight) of a layer on a coarse grid as wide as the canvas,
/// from row `top` on.
struct Rough {
    top: usize,
    cells: Vec<[f32; 4]>,
}

/// Coarse grid over the canvas.
#[derive(Clone, Copy)]
struct Grid {
    cell: usize,
    w: usize,
    h: usize,
    wrap: bool,
}

impl Grid {
    fn new(w: usize, h: usize, wrap: bool) -> Grid {
        let cell = w.max(h).div_ceil(CELLS).max(1);
        Grid { cell, w: w.div_ceil(cell), h: h.div_ceil(cell), wrap }
    }

    /// Tones of a layer at the centres of the cells.
    fn sample(&self, layer: &Layer, low: &[[f32; 3]], depth: &[f32]) -> Rough {
        let (lw, lh) = (layer.img.width() as i64, layer.img.height() as i64);
        let (cell, half) = (self.cell as i64, self.cell as i64 / 2);
        let top = (layer.y.max(0) / cell).min(self.h as i64) as usize;
        let bottom = (((layer.y + lh).max(0) + cell - 1) / cell).clamp(top as i64, self.h as i64) as usize;
        let mut cells = vec![[0f32; 4]; self.w * (bottom - top)];
        for (i, c) in cells.iter_mut().enumerate() {
            let x = (i % self.w) as i64 * cell + half - layer.x;
            let y = (top + i / self.w) as i64 * cell + half - layer.y;
            if x >= 0 && y >= 0 && x < lw && y < lh {
                let p = (y * lw + x) as usize;
                if depth[p] > 0.0 {
                    *c = [low[p][0], low[p][1], low[p][2], depth[p] * depth[p]];
                }
            }
        }
        Rough { top, cells }
    }

    /// Correction of the averaged broad tones, cell by cell (weight 0 where
    /// nothing is known): each layer moves towards the average of them all,
    /// by an amount that varies slowly over the whole layer.
    fn correction(&self, layers: &[Rough]) -> Vec<[f32; 4]> {
        let average = |shift: &[Vec<[f32; 4]>]| {
            let mut sum = vec![[0f32; 4]; self.w * self.h];
            for (k, l) in layers.iter().enumerate() {
                for (i, c) in l.cells.iter().enumerate().filter(|(_, c)| c[3] > 0.0) {
                    let o = &mut sum[l.top * self.w + i];
                    for b in 0..3 {
                        o[b] += c[3] * (c[b] + shift.get(k).map_or(0.0, |s| s[i][b]));
                    }
                    o[3] += c[3];
                }
            }
            for o in sum.iter_mut().filter(|o| o[3] > 0.0) {
                *o = [o[0] / o[3], o[1] / o[3], o[2] / o[3], 1.0];
            }
            sum
        };
        let radius = (self.w.max(self.h) / 24).max(1);
        let first = average(&[]);
        let mut now = first.clone();
        for _ in 0..3 {
            let shift: Vec<Vec<[f32; 4]>> = layers
                .par_iter()
                .map(|l| {
                    let gap: Vec<[f32; 4]> = l
                        .cells
                        .iter()
                        .zip(&now[l.top * self.w..])
                        .map(|(c, n)| if c[3] > 0.0 { [n[0] - c[0], n[1] - c[1], n[2] - c[2], 1.0] } else { [0.0; 4] })
                        .collect();
                    self.spread(&gap, radius)
                })
                .collect();
            now = average(&shift);
        }
        now.iter().zip(&first).map(|(n, f)| [n[0] - f[0], n[1] - f[1], n[2] - f[2], n[3]]).collect()
    }

    /// Wide mean of the known cells (round the border if the canvas wraps).
    fn spread(&self, t: &[[f32; 4]], radius: usize) -> Vec<[f32; 4]> {
        let h = t.len() / self.w;
        let pad = if self.wrap { (2 * radius).min(self.w) } else { 0 };
        let pw = self.w + 2 * pad;
        let mut wide: Vec<[f32; 4]> = (0..pw * h).map(|i| t[i / pw * self.w + (i % pw + self.w - pad) % self.w]).collect();
        for _ in 0..2 {
            wide = blur_rows_transposed(&wide, pw, h, radius);
            wide = blur_rows_transposed(&wide, h, pw, radius);
        }
        let mean = |t: [f32; 4]| if t[3] > 1e-4 { [t[0] / t[3], t[1] / t[3], t[2] / t[3], 1.0] } else { [0.0; 4] };
        (0..t.len()).map(|i| mean(wide[i / self.w * pw + pad + i % self.w])).collect()
    }

    /// Value of a field at a pixel of the canvas, between the known cells.
    fn at(&self, field: &[[f32; 4]], x: usize, y: usize) -> [f32; 3] {
        let place = |p: usize| (p as f32 + 0.5 - (self.cell / 2) as f32 - 0.5) / self.cell as f32;
        let (fx, fy) = (place(x), place(y));
        let (x0, y0) = (fx.floor(), fy.floor());
        let mut sum = [0f32; 4];
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (cx, cy) = (x0 as i64 + dx, y0 as i64 + dy);
            let cx = if self.wrap { cx.rem_euclid(self.w as i64) } else { cx.clamp(0, self.w as i64 - 1) } as usize;
            let c = field[cy.clamp(0, self.h as i64 - 1) as usize * self.w + cx];
            let weight = (1.0 - (fx - x0 - dx as f32).abs()) * (1.0 - (fy - y0 - dy as f32).abs()) * c[3];
            for b in 0..3 {
                sum[b] += weight * c[b];
            }
            sum[3] += weight;
        }
        if sum[3] > 1e-4 { [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3]] } else { [0.0; 3] }
    }
}

/// Blends the layers written by nona (cropped TIFFs, in canvas coordinates)
/// on a canvas of `w`×`h` pixels. `wrap`: its left and right borders meet.
pub fn blend_files(layers: &[PathBuf], w: u32, h: u32, wrap: bool, progress: &dyn Fn(usize)) -> Result<RgbaImage> {
    blend_region(layers, (0, 0, w, h), wrap, progress)
}

/// Same, for a part of the canvas: `(x, y, w, h)`. All the layers must be in it.
pub fn blend_region(layers: &[PathBuf], (x, y, w, h): (i64, i64, u32, u32), wrap: bool, progress: &dyn Fn(usize)) -> Result<RgbaImage> {
    if w == 0 || h == 0 {
        bail!("canevas vide");
    }
    let mut mix = Mix::new(w as usize, h as usize, wrap);
    for batch in layers.chunks(rayon::current_num_threads().max(1)) {
        let ready: Result<Vec<Prepared>> = batch.par_iter().map(|p| {
                let l = load(p)?;
                Ok(prepare(Layer { x: l.x - x, y: l.y - y, ..l }, w, h, wrap))
            }).collect();
        ready?.into_iter().for_each(|p| mix.add(p));
        progress(mix.rough.len());
    }
    Ok(mix.finish())
}

fn load(path: &Path) -> Result<Layer> {
    let (x, y) = imageops::tiff_position(path)?;
    Ok(Layer { x, y, img: image::open(path)?.to_rgba8() })
}

fn prepare(layer: Layer, w: u32, h: u32, wrap: bool) -> Prepared {
    let (lw, lh) = (layer.img.width() as usize, layer.img.height() as usize);
    let radius = (w.max(h) as usize / 60).max(2);
    // a layer as wide as a wrapping canvas goes on across the border
    let round = wrap && layer.x <= 0 && lw as i64 >= w as i64;
    let pad = if round { (3 * radius).min(lw) } else { 0 };
    let pw = lw + 2 * pad;
    let src = layer.img.as_raw();
    let mut tones = vec![[0f32; 4]; pw * lh];
    tones.chunks_mut(pw.max(1)).enumerate().for_each(|(y, row)| {
        for (x, t) in row.iter_mut().enumerate() {
            let sx = (x + lw - pad % lw.max(1)) % lw;
            let p = &src[(y * lw + sx) * 4..][..4];
            if p[3] >= 128 {
                *t = [p[0] as f32, p[1] as f32, p[2] as f32, 1.0];
            }
        }
    });
    // the outside of the layer is an edge, the border of the canvas is not
    let open = [round || layer.x <= 0, layer.y <= 0, round || layer.x + lw as i64 >= w as i64, layer.y + lh as i64 >= h as i64];
    let depth = distance(&tones, pw, lh, open);
    let mean = |t: &[[f32; 4]]| -> Vec<[f32; 4]> {
        let mut t = blur_rows_transposed(t, pw, lh, radius);
        t = blur_rows_transposed(&t, lh, pw, radius);
        t = blur_rows_transposed(&t, pw, lh, radius);
        t = blur_rows_transposed(&t, lh, pw, radius);
        // the mean of what is inside the picture, up to its very edge
        t.into_iter().map(|t| if t[3] > 1e-4 { [t[0] / t[3], t[1] / t[3], t[2] / t[3], 1.0] } else { [0.0; 4] }).collect()
    };
    let mut broad = mean(&tones);
    // Along an edge that mean only looks inwards: where the picture gets
    // darker towards its edge (away from the sun), it comes out too bright.
    // The mean of what is left over makes up for it.
    for (t, b) in tones.iter_mut().zip(&broad) {
        if t[3] > 0.0 {
            (0..3).for_each(|c| t[c] -= b[c]);
        }
    }
    for (b, r) in broad.iter_mut().zip(mean(&tones)) {
        (0..3).for_each(|c| b[c] += r[c]);
    }
    let mut low = Vec::with_capacity(lw * lh);
    let mut inner = Vec::with_capacity(lw * lh);
    for y in 0..lh {
        for x in pad..pad + lw {
            let t = broad[y * pw + x];
            low.push([t[0], t[1], t[2]]);
            inner.push(depth[y * pw + x]);
        }
    }
    let rough = Grid::new(w as usize, h as usize, wrap).sample(&layer, &low, &inner);
    Prepared { layer, low, depth: inner, rough }
}

/// Distance of each pixel to the edge of the picture (chamfer 1, √2; 0
/// outside). `open`: sides (left, top, right, bottom) that are not edges.
fn distance(t: &[[f32; 4]], w: usize, h: usize, open: [bool; 4]) -> Vec<f32> {
    const D: f32 = std::f32::consts::SQRT_2;
    let far = (w + h) as f32;
    let mut d: Vec<f32> = t.iter().map(|p| if p[3] > 0.0 { far } else { 0.0 }).collect();
    let border = |i: usize| if open[i] { far } else { 0.0 };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if d[i] == 0.0 {
                continue;
            }
            let left = if x > 0 { d[i - 1] } else { border(0) };
            let up = if y > 0 { d[i - w] } else { border(1) };
            let a = if y > 0 && x > 0 { d[i - w - 1] } else { far };
            let b = if y > 0 && x + 1 < w { d[i - w + 1] } else { far };
            d[i] = d[i].min(left + 1.0).min(up + 1.0).min(a + D).min(b + D);
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            if d[i] == 0.0 {
                continue;
            }
            let right = if x + 1 < w { d[i + 1] } else { border(2) };
            let down = if y + 1 < h { d[i + w] } else { border(3) };
            let a = if y + 1 < h && x + 1 < w { d[i + w + 1] } else { far };
            let b = if y + 1 < h && x > 0 { d[i + w - 1] } else { far };
            d[i] = d[i].min(right + 1.0).min(down + 1.0).min(a + D).min(b + D);
        }
    }
    d
}

/// Box blur along the rows; the result is transposed (rows ↔ columns).
fn blur_rows_transposed(t: &[[f32; 4]], w: usize, h: usize, r: usize) -> Vec<[f32; 4]> {
    let mut out = vec![[0f32; 4]; w * h];
    let k = 1.0 / (2 * r + 1) as f64;
    for (y, row) in t.chunks(w.max(1)).enumerate() {
        let mut sum = [0f64; 4];
        let mut change = |x: usize, s: f64| {
            for (a, b) in sum.iter_mut().zip(&row[x]) {
                *a += s * *b as f64;
            }
            sum
        };
        for x in 0..r.min(w) {
            change(x, 1.0);
        }
        for x in 0..w {
            if x + r < w {
                change(x + r, 1.0);
            }
            if x > r {
                change(x - r - 1, -1.0);
            }
            let s = change(x, 0.0);
            out[x * h + y] = [(s[0] * k) as f32, (s[1] * k) as f32, (s[2] * k) as f32, (s[3] * k) as f32];
        }
    }
    out
}

#[derive(Clone, Copy, Default)]
struct Pixel {
    /// Weighted sum of the broad tones, and of the weights.
    low: [f32; 3],
    weight: f32,
    /// Same for the fine detail, with much steeper weights.
    high: [f32; 3],
    steep: f32,
}

struct Mix {
    w: usize,
    h: usize,
    px: Vec<Pixel>,
    grid: Grid,
    rough: Vec<Rough>,
}

impl Mix {
    fn new(w: usize, h: usize, wrap: bool) -> Mix {
        Mix { w, h, px: vec![Pixel::default(); w * h], grid: Grid::new(w, h, wrap), rough: Vec::new() }
    }

    fn add(&mut self, p: Prepared) {
        let (lw, lh) = (p.layer.img.width() as i64, p.layer.img.height() as i64);
        let (w, h) = (self.w as i64, self.h as i64);
        let src = p.layer.img.as_raw();
        self.px.par_chunks_mut(self.w).enumerate().for_each(|(y, row)| {
            let ly = y as i64 - p.layer.y;
            if ly < 0 || ly >= lh || y as i64 >= h {
                return;
            }
            for lx in (-p.layer.x).max(0)..lw.min(w - p.layer.x) {
                let i = (ly * lw + lx) as usize;
                let d = p.depth[i];
                if d <= 0.0 {
                    continue;
                }
                let o = &mut row[(lx + p.layer.x) as usize];
                let weight = d * d;
                o.weight += weight;
                for c in 0..3 {
                    o.low[c] += weight * p.low[i][c];
                }
                let steep = (d / 256.0).powi(10);
                o.steep += steep;
                for c in 0..3 {
                    o.high[c] += steep * (src[i * 4 + c] as f32 - p.low[i][c]);
                }
            }
        });
        self.rough.push(p.rough);
    }

    fn finish(self) -> RgbaImage {
        let correction = self.grid.correction(&self.rough);
        let mut out = vec![0u8; self.w * self.h * 4];
        out.par_chunks_mut(4).zip(&self.px).enumerate().for_each(|(i, (o, p))| {
            if p.weight > 0.0 && p.steep > 0.0 {
                let more = self.grid.at(&correction, i % self.w, i / self.w);
                for c in 0..3 {
                    o[c] = (p.low[c] / p.weight + more[c] + p.high[c] / p.steep).round().clamp(0.0, 255.0) as u8;
                }
                o[3] = 255;
            }
        });
        RgbaImage::from_raw(self.w as u32, self.h as u32, out).expect("size")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mix(layers: Vec<Layer>, w: u32, h: u32, wrap: bool) -> RgbaImage {
        let mut m = Mix::new(w as usize, h as usize, wrap);
        layers.into_iter().for_each(|l| m.add(prepare(l, w, h, wrap)));
        m.finish()
    }

    fn flat(x: i64, w: u32, h: u32, v: u8) -> Layer {
        Layer { x, y: 0, img: RgbaImage::from_pixel(w, h, image::Rgba([v, v, v, 255])) }
    }

    /// Largest step between neighbours along a row, across the border if `wrap`.
    fn step(img: &RgbaImage, y: u32, wrap: bool) -> i32 {
        let v: Vec<i32> = (0..img.width()).map(|x| img.get_pixel(x, y)[0] as i32).collect();
        let inside = v.windows(2).map(|p| (p[0] - p[1]).abs()).max().unwrap();
        if wrap { inside.max((v[0] - v[v.len() - 1]).abs()) } else { inside }
    }

    /// The edge of an image across a sky that darkens steadily leaves no mark.
    #[test]
    fn edges_across_a_gradient_do_not_show() {
        let sky = |x: i64, w: u32| Layer {
            x,
            y: 0,
            img: RgbaImage::from_fn(w, 60, |i, _| {
                let v = (230 - (x + i as i64) * 2 / 5) as u8;
                image::Rgba([v, v, v, 255])
            }),
        };
        let out = mix(vec![sky(0, 260), sky(0, 300), sky(245, 155)], 400, 60, false);
        for x in 0..400 {
            let (v, truth) = (out.get_pixel(x, 30)[0] as i32, 230 - x as i32 * 2 / 5);
            assert!((v - truth).abs() <= 1, "{x}: {v} / {truth}");
        }
    }

    /// An image duller at one end, the only one there just before its
    /// neighbour starts: the sky must go over smoothly, over a wide stretch.
    #[test]
    fn a_dull_corner_leaves_no_stain() {
        let dull = Layer {
            x: 0,
            y: 0,
            img: RgbaImage::from_fn(520, 60, |x, _| {
                let v = 180 - (x.saturating_sub(440) / 4) as u8;
                image::Rgba([v, v, v, 255])
            }),
        };
        let out = mix(vec![dull, flat(490, 510, 60, 180)], 1000, 60, false);
        let v: Vec<i32> = (0..1000).map(|x| out.get_pixel(x, 30)[0] as i32).collect();
        // 10 grey levels too dark there without the correction
        assert!(v[480] >= 173, "{}", v[480]);
        assert!(step(&out, 30, false) <= 1);
        assert!((v[150] - 180).abs() <= 1 && (v[900] - 180).abs() <= 1, "{} {}", v[150], v[900]);
    }

    #[test]
    fn exposure_steps_disappear() {
        let out = mix(vec![flat(0, 240, 60, 100), flat(160, 240, 60, 130)], 400, 60, false);
        assert!(step(&out, 30, false) <= 2, "{}", step(&out, 30, false));
        assert_eq!((out.get_pixel(20, 30)[0], out.get_pixel(380, 30)[0]), (100, 130));
        assert!(out.pixels().all(|p| p[3] == 255));
    }

    #[test]
    fn border_of_a_full_turn_is_seamless() {
        // one image across the border, one in the middle
        let mut a = RgbaImage::new(400, 60);
        for (x, _, p) in a.enumerate_pixels_mut() {
            if !(120..280).contains(&x) {
                *p = image::Rgba([90, 90, 90, 255]);
            }
        }
        let out = mix(vec![Layer { x: 0, y: 0, img: a }, flat(60, 280, 60, 120)], 400, 60, true);
        assert!(step(&out, 30, true) <= 2, "{}", step(&out, 30, true));
    }

    #[test]
    fn detail_is_kept_and_empty_stays_empty() {
        let mut l = flat(10, 100, 60, 0);
        for (x, y, p) in l.img.enumerate_pixels_mut() {
            let v = if (x / 2 + y / 2) % 2 == 0 { 60 } else { 180 };
            *p = image::Rgba([v, v, v, 255]);
        }
        let want = l.img.clone();
        let out = mix(vec![l], 200, 60, false);
        assert_eq!(out.get_pixel(5, 30)[3], 0);
        assert_eq!(out.get_pixel(150, 30)[3], 0);
        for (x, y, p) in want.enumerate_pixels() {
            assert!((p[0] as i32 - out.get_pixel(x + 10, y)[0] as i32).abs() <= 1);
        }
    }
}
