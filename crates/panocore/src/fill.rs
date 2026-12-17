//! Completion of empty panorama borders ("auto-complete").
//!
//! Two engines share the same masking/compositing code:
//! * `Fast`: push-pull interpolation (smooth, instantaneous, no model needed);
//! * `Ai`: an [`Inpainter`] (LaMa) applied on 512×512 tiles at a working
//!   resolution, then upscaled. 360° panoramas are padded with wrapped content
//!   so both ends match, and the poles of full spheres are completed in a polar
//!   (azimuthal) view where they are not distorted.
//!
//! Real pixels are never modified, apart from a thin feathered ring around holes.

use crate::job::JobCtx;
use anyhow::Result;
use image::RgbaImage;
use std::f32::consts::PI;

/// Fills a 512×512 tile. `rgb`: CHW floats 0..1; `mask`: 1 = to fill. Returns CHW 0..1.
pub trait Inpainter {
    fn inpaint(&mut self, rgb: &[f32], mask: &[f32]) -> Result<Vec<f32>>;
    /// Largest working resolution (short side) worth using: lower on slow devices.
    fn max_work_size(&self) -> u32 {
        1024
    }
}

pub const TILE: usize = 512;

#[derive(Debug, Clone, Copy, Default)]
pub struct FillOptions {
    /// The image spans 360° horizontally: left and right borders touch.
    pub wrap: bool,
    /// The image is a full equirectangular sphere (poles at top/bottom rows).
    pub full_sphere: bool,
    /// Short side of the working image for the AI engine (512 = preview, 1024 = export).
    pub work_size: u32,
}

/// Float RGB image.
#[derive(Clone)]
struct Rgbf {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl Rgbf {
    fn from_rgba(img: &RgbaImage) -> Rgbf {
        Rgbf { w: img.width() as usize, h: img.height() as usize, px: img.pixels().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect() }
    }

    fn sample(&self, x: f32, y: f32, wrap: bool) -> [f32; 3] {
        let x0 = x.floor();
        let y0 = y.floor();
        let (fx, fy) = (x - x0, y - y0);
        let ix = |x: i64| if wrap { x.rem_euclid(self.w as i64) as usize } else { x.clamp(0, self.w as i64 - 1) as usize };
        let iy = |y: i64| y.clamp(0, self.h as i64 - 1) as usize;
        let (x0, y0) = (x0 as i64, y0 as i64);
        let p = |x: i64, y: i64| self.px[iy(y) * self.w + ix(x)];
        let (a, b, c, d) = (p(x0, y0), p(x0 + 1, y0), p(x0, y0 + 1), p(x0 + 1, y0 + 1));
        let mut o = [0f32; 3];
        for k in 0..3 {
            o[k] = (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy;
        }
        o
    }

    fn resize(&self, w: usize, h: usize, wrap: bool) -> Rgbf {
        let (sx, sy) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        let mut px = Vec::with_capacity(w * h);
        // box-filter when shrinking a lot, bilinear otherwise
        let taps = (sx.max(sy).ceil() as i32).clamp(1, 8);
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0f32; 3];
                for ty in 0..taps {
                    for tx in 0..taps {
                        let fx = (x as f32 + (tx as f32 + 0.5) / taps as f32) * sx - 0.5;
                        let fy = (y as f32 + (ty as f32 + 0.5) / taps as f32) * sy - 0.5;
                        let s = self.sample(fx, fy, wrap);
                        for k in 0..3 {
                            acc[k] += s[k];
                        }
                    }
                }
                let n = (taps * taps) as f32;
                px.push([acc[0] / n, acc[1] / n, acc[2] / n]);
            }
        }
        Rgbf { w, h, px }
    }
}

fn resize_mask(m: &[bool], w: usize, h: usize, nw: usize, nh: usize) -> Vec<bool> {
    // a target pixel is a hole if any source pixel it covers is one
    let mut out = vec![false; nw * nh];
    for y in 0..h {
        let ty = (y * nh / h).min(nh - 1);
        for x in 0..w {
            if m[y * w + x] {
                out[ty * nw + (x * nw / w).min(nw - 1)] = true;
            }
        }
    }
    out
}

/// Grows `holes` by `r` pixels; returns the dilation level of every pixel
/// (0 = original hole, k = added at step k, u8::MAX = untouched).
fn dilate_levels(holes: &[bool], w: usize, h: usize, r: usize, wrap: bool) -> Vec<u8> {
    let mut lvl: Vec<u8> = holes.iter().map(|&b| if b { 0 } else { u8::MAX }).collect();
    let mut frontier: Vec<usize> = (0..w * h).filter(|&i| holes[i]).collect();
    for k in 1..=r.min(254) {
        let mut next = Vec::new();
        for &i in &frontier {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                let ny = y + dy;
                if ny < 0 || ny >= h as i64 {
                    continue;
                }
                let nx = if wrap { (x + dx).rem_euclid(w as i64) } else { x + dx };
                if nx < 0 || nx >= w as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if lvl[j] == u8::MAX {
                    lvl[j] = k as u8;
                    next.push(j);
                }
            }
        }
        frontier = next;
    }
    lvl
}

/// Smooth interpolation of the holes (push-pull pyramid).
fn push_pull(img: &mut Rgbf, holes: &[bool], wrap: bool) {
    struct Level {
        w: usize,
        h: usize,
        c: Vec<[f32; 3]>,
        wt: Vec<f32>,
    }
    let mut levels = vec![Level { w: img.w, h: img.h, c: img.px.clone(), wt: holes.iter().map(|&b| if b { 0.0 } else { 1.0 }).collect() }];
    while levels.last().map_or(false, |l| (l.w > 1 || l.h > 1) && l.wt.iter().any(|&w| w < 1.0)) {
        let l = levels.last().unwrap();
        let (nw, nh) = ((l.w + 1) / 2, (l.h + 1) / 2);
        let mut c = vec![[0f32; 3]; nw * nh];
        let mut wt = vec![0f32; nw * nh];
        for y in 0..nh {
            for x in 0..nw {
                let (mut sc, mut sw) = ([0f32; 3], 0f32);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = (2 * x + dx, 2 * y + dy);
                    let sx = if sx >= l.w { if wrap { sx % l.w } else { continue } } else { sx };
                    if sy >= l.h {
                        continue;
                    }
                    let i = sy * l.w + sx;
                    let w = l.wt[i];
                    for k in 0..3 {
                        sc[k] += l.c[i][k] * w;
                    }
                    sw += w;
                }
                let i = y * nw + x;
                if sw > 0.0 {
                    c[i] = [sc[0] / sw, sc[1] / sw, sc[2] / sw];
                }
                wt[i] = sw.min(1.0);
            }
        }
        levels.push(Level { w: nw, h: nh, c, wt });
    }
    for li in (0..levels.len() - 1).rev() {
        let (upper, lower) = levels.split_at_mut(li + 1);
        let fine = &mut upper[li];
        let coarse = Rgbf { w: lower[0].w, h: lower[0].h, px: lower[0].c.clone() };
        for y in 0..fine.h {
            for x in 0..fine.w {
                let i = y * fine.w + x;
                let w = fine.wt[i];
                if w < 1.0 {
                    let u = coarse.sample((x as f32 + 0.5) / 2.0 - 0.5, (y as f32 + 0.5) / 2.0 - 0.5, wrap);
                    for k in 0..3 {
                        fine.c[i][k] = fine.c[i][k] * w + u[k] * (1.0 - w);
                    }
                    fine.wt[i] = 1.0;
                }
            }
        }
    }
    img.px = std::mem::take(&mut levels[0].c);
}

/// Standard deviation of fine-scale detail over valid pixels (to add matching grain).
fn detail_sigma(img: &Rgbf, holes: &[bool]) -> f32 {
    let (mut s2, mut n) = (0f64, 0f64);
    let (w, h) = (img.w, img.h);
    let mut i = w + 1;
    while i < w * h - w - 1 {
        if !holes[i] && !holes[i - 1] && !holes[i + 1] && !holes[i - w] && !holes[i + w] {
            let l = |j: usize| (img.px[j][0] + img.px[j][1] + img.px[j][2]) / 3.0;
            let d = l(i) - 0.25 * (l(i - 1) + l(i + 1) + l(i - w) + l(i + w));
            s2 += (d * d) as f64;
            n += 1.0;
        }
        i += 7;
    }
    if n > 0.0 {
        ((s2 / n).sqrt() as f32).min(0.05)
    } else {
        0.0
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn gauss(&mut self) -> f32 {
        let (u, v) = (self.next().max(1e-7), self.next());
        (-2.0 * u.ln()).sqrt() * (2.0 * PI * v).cos()
    }
}

/// Completes the transparent pixels of `img` (alpha < 250). Returns the number of filled pixels.
pub fn fill(img: &mut RgbaImage, inpainter: Option<&mut dyn Inpainter>, opts: FillOptions, ctx: &JobCtx) -> Result<usize> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let holes: Vec<bool> = img.pixels().map(|p| p[3] < 250).collect();
    let n_holes = holes.iter().filter(|&&b| b).count();
    if n_holes == 0 {
        return Ok(0);
    }
    if n_holes == w * h {
        anyhow::bail!("Rien à compléter : l'image est vide.");
    }
    ctx.report("fill", "Complétion des bords…", 0.0);
    // the blend seam often leaves a dark/soft rim: re-create a few pixels around holes
    let ring = (w.max(h) / 2000).clamp(2, 12);
    let lvl = dilate_levels(&holes, w, h, ring, opts.wrap);
    let region: Vec<bool> = lvl.iter().map(|&l| l != u8::MAX).collect();
    let orig = Rgbf::from_rgba(img);

    let mut filled = orig.clone();
    let mut grain_scale = 0.0;
    match inpainter {
        None => push_pull(&mut filled, &region, opts.wrap),
        Some(inp) => {
            let short = w.min(h) as f32;
            let target = opts.work_size.min(inp.max_work_size()).max(TILE as u32) as f32;
            let s = (target / short).min(1.0).max(TILE as f32 / short);
            let (ww, wh) = (((w as f32 * s).round() as usize).max(1), ((h as f32 * s).round() as usize).max(TILE));
            let mut work = if (ww, wh) == (w, h) { orig.clone() } else { orig.resize(ww, wh, opts.wrap) };
            let mut wmask = if (ww, wh) == (w, h) { region.clone() } else { resize_mask(&region, w, h, ww, wh) };
            // neutral start for hole pixels (their values are hidden from the model anyway)
            push_pull(&mut work, &wmask, opts.wrap);
            if opts.full_sphere {
                fill_poles(&mut work, &mut wmask, inp, &ctx.sub(0.0, 0.3))?;
            }
            fill_tiles(&mut work, &mut wmask, inp, opts.wrap, &ctx.sub(if opts.full_sphere { 0.3 } else { 0.0 }, 0.9))?;
            filled = if (ww, wh) == (w, h) { work } else { work.resize(w, h, opts.wrap) };
            grain_scale = (1.0 - s).clamp(0.0, 1.0);
        }
    }

    // composite: holes take the fill, the ring fades from fill to original
    let sigma = if grain_scale > 0.2 { detail_sigma(&orig, &region) * grain_scale } else { 0.0 };
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for (i, p) in img.pixels_mut().enumerate() {
        let l = lvl[i];
        if l == u8::MAX {
            continue;
        }
        let t = if l == 0 { 1.0 } else { 1.0 - l as f32 / (ring as f32 + 1.0) };
        let g = if l == 0 && sigma > 0.0 { rng.gauss() * sigma } else { 0.0 };
        for k in 0..3 {
            let v = filled.px[i][k] + g;
            let o = orig.px[i][k];
            let o = if l == 0 { v } else { o };
            p[k] = ((o * (1.0 - t) + v * t).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        p[3] = 255;
    }
    ctx.report("fill", "Complétion des bords…", 1.0);
    Ok(n_holes)
}

/// Runs the inpainter on every 512×512 window that contains holes.
fn fill_tiles(img: &mut Rgbf, mask: &mut [bool], inp: &mut dyn Inpainter, wrap: bool, ctx: &JobCtx) -> Result<()> {
    // wrap padding: the model sees the other end of a 360° panorama
    let pad = if wrap { (TILE / 2).min(img.w / 2) } else { 0 };
    let (pw, ph) = (img.w + 2 * pad, img.h);
    let mut px = Vec::with_capacity(pw * ph);
    let mut pm = Vec::with_capacity(pw * ph);
    for y in 0..ph {
        for x in 0..pw {
            let sx = (x as i64 - pad as i64).rem_euclid(img.w as i64) as usize;
            px.push(img.px[y * img.w + sx]);
            pm.push(mask[y * img.w + sx]);
        }
    }
    let starts = |len: usize| -> Vec<usize> {
        if len <= TILE {
            return vec![0];
        }
        let mut v: Vec<usize> = (0..).map(|k| k * (TILE - 128)).take_while(|&s| s + TILE < len).collect();
        v.push(len - TILE);
        v
    };
    let (xs, ys) = (starts(pw), starts(ph));
    let margin = 64usize;
    let windows: Vec<(usize, usize)> = ys.iter().flat_map(|&y| xs.iter().map(move |&x| (x, y))).collect();
    let total = windows.len().max(1);
    let (tw, th) = (TILE.min(pw), TILE.min(ph));
    for (wi, &(wx, wy)) in windows.iter().enumerate() {
        ctx.check()?;
        // core area this window is responsible for
        let cx0 = if wx == 0 { 0 } else { wx + margin };
        let cy0 = if wy == 0 { 0 } else { wy + margin };
        let cx1 = if wx + tw >= pw { pw } else { wx + tw - margin };
        let cy1 = if wy + th >= ph { ph } else { wy + th - margin };
        let has_holes = (cy0..cy1).any(|y| (cx0..cx1).any(|x| pm[y * pw + x]));
        if !has_holes {
            continue;
        }
        let mut rgb = vec![0f32; 3 * TILE * TILE];
        let mut m = vec![0f32; TILE * TILE];
        for y in 0..TILE {
            for x in 0..TILE {
                // reflect when the image is smaller than a tile
                let sx = reflect(wx + x, pw);
                let sy = reflect(wy + y, ph);
                let i = sy * pw + sx;
                let o = y * TILE + x;
                if pm[i] {
                    m[o] = 1.0;
                } else {
                    for k in 0..3 {
                        rgb[k * TILE * TILE + o] = px[i][k];
                    }
                }
            }
        }
        let out = inp.inpaint(&rgb, &m)?;
        for y in cy0.max(wy)..cy1.min(wy + th) {
            for x in cx0.max(wx)..cx1.min(wx + tw) {
                let i = y * pw + x;
                if pm[i] {
                    let o = (y - wy) * TILE + (x - wx);
                    px[i] = [out[o], out[TILE * TILE + o], out[2 * TILE * TILE + o]];
                    pm[i] = false;
                }
            }
        }
        ctx.report("fill", "Complétion des bords (IA)…", (wi + 1) as f32 / total as f32);
    }
    // un-pad; for wrapped columns keep the copy that was filled with most context
    for y in 0..img.h {
        for x in 0..img.w {
            let i = y * img.w + x;
            if mask[i] {
                img.px[i] = px[y * pw + x + pad];
                mask[i] = pm[y * pw + x + pad];
            }
        }
    }
    Ok(())
}

fn reflect(i: usize, len: usize) -> usize {
    if len == 1 {
        return 0;
    }
    let period = 2 * (len - 1);
    let m = i % period;
    if m < len {
        m
    } else {
        period - m
    }
}

/// Fills the zenith/nadir of an equirectangular sphere in an azimuthal view.
fn fill_poles(img: &mut Rgbf, mask: &mut [bool], inp: &mut dyn Inpainter, ctx: &JobCtx) -> Result<()> {
    let cap = 55f32.to_radians(); // colatitude covered by the polar view
    let (w, h) = (img.w, img.h);
    for (pi, top) in [(0, true), (1, false)] {
        ctx.check()?;
        let colat_px = |y: f32| if top { (y + 0.5) / h as f32 * PI } else { (h as f32 - y - 0.5) / h as f32 * PI };
        let cap_rows = ((cap / PI) * h as f32).ceil() as usize;
        let rows: Vec<usize> = if top { (0..cap_rows.min(h)).collect() } else { (h.saturating_sub(cap_rows)..h).collect() };
        if !rows.iter().any(|&y| (0..w).any(|x| mask[y * w + x])) {
            continue;
        }
        // equirect → polar
        let mut rgb = vec![0f32; 3 * TILE * TILE];
        let mut m = vec![0f32; TILE * TILE];
        let mut any = false;
        for v in 0..TILE {
            for u in 0..TILE {
                let dx = (u as f32 + 0.5) / TILE as f32 * 2.0 - 1.0;
                let dy = (v as f32 + 0.5) / TILE as f32 * 2.0 - 1.0;
                let colat = (dx * dx + dy * dy).sqrt() * cap;
                let az = dy.atan2(dx);
                let ex = (az / (2.0 * PI) + 0.5) * w as f32 - 0.5;
                let ey = if top { colat / PI * h as f32 - 0.5 } else { h as f32 - colat / PI * h as f32 - 0.5 };
                let o = v * TILE + u;
                let mi = (ey.round().clamp(0.0, h as f32 - 1.0) as usize) * w + (ex.round() as i64).rem_euclid(w as i64) as usize;
                if mask[mi] {
                    m[o] = 1.0;
                    any = true;
                } else {
                    let c = img.sample(ex, ey, true);
                    for k in 0..3 {
                        rgb[k * TILE * TILE + o] = c[k];
                    }
                }
            }
        }
        if !any {
            continue;
        }
        let out = inp.inpaint(&rgb, &m)?;
        let polar = Rgbf { w: TILE, h: TILE, px: (0..TILE * TILE).map(|o| [out[o], out[TILE * TILE + o], out[2 * TILE * TILE + o]]).collect() };
        // polar → equirect, only for holes well inside the cap
        for &y in &rows {
            let colat = colat_px(y as f32);
            if colat > cap * 0.9 {
                continue;
            }
            for x in 0..w {
                let i = y * w + x;
                if !mask[i] {
                    continue;
                }
                let az = ((x as f32 + 0.5) / w as f32 - 0.5) * 2.0 * PI;
                let r = colat / cap;
                let u = (r * az.cos() + 1.0) / 2.0 * TILE as f32 - 0.5;
                let v = (r * az.sin() + 1.0) / 2.0 * TILE as f32 - 0.5;
                img.px[i] = polar.sample(u, v, false);
                mask[i] = false;
            }
        }
        ctx.report("fill", "Complétion du zénith et du nadir…", (pi + 1) as f32 / 2.0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn fast_fill_completes_holes() {
        let mut img = RgbaImage::from_fn(64, 32, |x, y| if x < 40 && y > 4 { Rgba([200, 100, 50, 255]) } else { Rgba([0, 0, 0, 0]) });
        let n = fill(&mut img, None, FillOptions::default(), &JobCtx::silent()).unwrap();
        assert!(n > 0);
        assert!(img.pixels().all(|p| p[3] == 255));
        let p = img.get_pixel(60, 2);
        assert!((p[0] as i32 - 200).abs() < 10 && (p[1] as i32 - 100).abs() < 10, "{p:?}");
    }

    struct Gray;
    impl Inpainter for Gray {
        fn inpaint(&mut self, rgb: &[f32], mask: &[f32]) -> Result<Vec<f32>> {
            Ok(rgb.iter().enumerate().map(|(i, &v)| if mask[i % (TILE * TILE)] > 0.5 { 0.5 } else { v }).collect())
        }
    }

    #[test]
    fn tiled_fill_with_wrap_and_poles() {
        let mut img = RgbaImage::from_fn(1200, 600, |_, y| if (60..560).contains(&y) { Rgba([10, 20, 30, 255]) } else { Rgba([0, 0, 0, 0]) });
        let opts = FillOptions { wrap: true, full_sphere: true, work_size: 512 };
        fill(&mut img, Some(&mut Gray), opts, &JobCtx::silent()).unwrap();
        assert!(img.pixels().all(|p| p[3] == 255));
        let top = img.get_pixel(600, 5);
        assert!((top[0] as i32 - 128).abs() < 8, "{top:?}");
    }

    #[test]
    fn reflect_indices() {
        assert_eq!(reflect(0, 5), 0);
        assert_eq!(reflect(4, 5), 4);
        assert_eq!(reflect(5, 5), 3);
        assert_eq!(reflect(9, 5), 1);
    }
}
