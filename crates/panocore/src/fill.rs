//! Completion of the empty parts of a panorama: borders and holes.
//!
//! What surrounds them goes on smoothly inside (push-pull interpolation): it
//! is instantaneous and never invents an object. Real pixels are never
//! modified, apart from a thin feathered ring around holes.

use crate::job::JobCtx;
use anyhow::Result;
use image::RgbaImage;
use rayon::prelude::*;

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
        c.par_chunks_mut(nw).zip(wt.par_chunks_mut(nw)).enumerate().for_each(|(y, (c, wt))| {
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
                if sw > 0.0 {
                    c[x] = [sc[0] / sw, sc[1] / sw, sc[2] / sw];
                }
                wt[x] = sw.min(1.0);
            }
        });
        levels.push(Level { w: nw, h: nh, c, wt });
    }
    for li in (0..levels.len() - 1).rev() {
        let (upper, lower) = levels.split_at_mut(li + 1);
        let fine = &mut upper[li];
        let coarse = Rgbf { w: lower[0].w, h: lower[0].h, px: lower[0].c.clone() };
        fine.c.par_chunks_mut(fine.w).zip(fine.wt.par_chunks_mut(fine.w)).enumerate().for_each(|(y, (c, wt))| {
            for (x, (c, wt)) in c.iter_mut().zip(wt).enumerate() {
                let w = *wt;
                if w < 1.0 {
                    let u = coarse.sample((x as f32 + 0.5) / 2.0 - 0.5, (y as f32 + 0.5) / 2.0 - 0.5, wrap);
                    for k in 0..3 {
                        c[k] = c[k] * w + u[k] * (1.0 - w);
                    }
                    *wt = 1.0;
                }
            }
        });
    }
    img.px = std::mem::take(&mut levels[0].c);
}

/// Completes the transparent pixels of `img` (alpha < 250). `wrap`: the image
/// spans 360°, its left and right borders touch. Returns the number of filled
/// pixels.
pub fn fill(img: &mut RgbaImage, wrap: bool, ctx: &JobCtx) -> Result<usize> {
    const LABEL: &str = "Remplissage des zones vides…";
    let (w, h) = (img.width() as usize, img.height() as usize);
    let holes: Vec<bool> = img.pixels().map(|p| p[3] < 250).collect();
    let n_holes = holes.iter().filter(|&&b| b).count();
    if n_holes == 0 {
        return Ok(0);
    }
    if n_holes == w * h {
        anyhow::bail!("Rien à compléter : l'image est vide.");
    }
    ctx.report("fill", LABEL, 0.0);
    // the blend often leaves a dark rim, which would be taken for a thing to
    // continue: re-create a few pixels around holes
    let ring = (w.max(h) / 1000).clamp(5, 12);
    let lvl = dilate_levels(&holes, w, h, ring, wrap);
    let region: Vec<bool> = lvl.iter().map(|&l| l != u8::MAX).collect();
    let orig = Rgbf::from_rgba(img);
    let mut filled = orig.clone();
    push_pull(&mut filled, &region, wrap);
    ctx.check()?;

    // composite: holes take the fill, the ring fades from fill to original
    for (i, p) in img.pixels_mut().enumerate() {
        let l = lvl[i];
        if l == u8::MAX {
            continue;
        }
        let t = if l == 0 { 1.0 } else { 1.0 - l as f32 / (ring as f32 + 1.0) };
        for k in 0..3 {
            let v = filled.px[i][k];
            let o = if l == 0 { v } else { orig.px[i][k] };
            p[k] = ((o * (1.0 - t) + v * t).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        p[3] = 255;
    }
    ctx.report("fill", LABEL, 1.0);
    Ok(n_holes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn completes_holes() {
        let mut img = RgbaImage::from_fn(64, 32, |x, y| if x < 40 && y > 4 { Rgba([200, 100, 50, 255]) } else { Rgba([0, 0, 0, 0]) });
        let n = fill(&mut img, false, &JobCtx::silent()).unwrap();
        assert!(n > 0);
        assert!(img.pixels().all(|p| p[3] == 255));
        let p = img.get_pixel(60, 2);
        assert!((p[0] as i32 - 200).abs() < 10 && (p[1] as i32 - 100).abs() < 10, "{p:?}");
    }

    #[test]
    fn a_long_low_panorama_is_filled_without_black() {
        for wrap in [false, true] {
            let mut img = RgbaImage::from_fn(2200, 200, |x, y| if y < 33 || (x / 7 + y) % 900 < 20 { Rgba([0, 0, 0, 0]) } else { Rgba([120, 130, 140, 255]) });
            fill(&mut img, wrap, &JobCtx::silent()).unwrap();
            assert!(img.pixels().all(|p| p[3] == 255 && p[0] > 110));
        }
    }
}
