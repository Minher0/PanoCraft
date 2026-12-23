//! Evens out the brightness and tint of video frames.
//!
//! Hugin's photometric optimiser also guesses the camera's response curve and
//! vignetting from random points. Over a clear sky with the sun in view, that
//! guess goes wrong (dark patches, coloured bands) and takes minutes. The
//! frames of a video share one camera whose settings barely change: all that
//! is needed is one gain per frame and colour, measured where frames show the
//! same thing, leaving out what is burnt out or black.

use crate::motion::Lens;
use crate::pto::Pto;
use crate::rot::{self, M3};
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::path::PathBuf;

/// Pixel values of the response curve nona assumes by default, a quarter of an
/// exposure value apart, from 2 EV (measured with nona).
const CURVE: [f32; 26] = [
    16.0, 18.0, 20.0, 23.0, 26.0, 29.0, 33.0, 37.0, 42.0, 48.0, 55.0, 63.0, 72.0, 82.0, 93.0, 106.0, 120.0, 134.0, 149.0, 164.0, 179.0, 195.0, 211.0, 226.0, 241.0, 255.0,
];

/// Exposure value of a pixel value; None when too dark or (nearly) burnt out.
fn ev(v: f32) -> Option<f32> {
    if !(CURVE[0]..=238.0).contains(&v) {
        return None;
    }
    let j = CURVE.iter().position(|&c| c >= v)?.max(1);
    Some(0.25 * (j as f32 - 1.0 + (v - CURVE[j - 1]) / (CURVE[j] - CURVE[j - 1])))
}

/// Small colour copy of a frame.
struct Small {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

const WIDTH: u32 = 96;

fn small(path: &PathBuf) -> Result<Small> {
    let img = image::open(path).with_context(|| format!("lecture de {}", path.display()))?;
    let h = (WIDTH as f64 * img.height() as f64 / img.width().max(1) as f64).round().max(1.0) as u32;
    let s = img.thumbnail_exact(WIDTH, h).to_rgb8();
    Ok(Small { w: WIDTH as usize, h: h as usize, px: s.pixels().map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect() })
}

/// Sets the exposure and white balance of each image of `pto` (already in
/// place) so that they agree where they overlap. `placed`: images whose
/// position is known; the others are left alone.
///
/// `dark_corners`: also measure how much the lens darkens the corners (photos;
/// cameras correct it themselves in their videos).
pub fn balance(pto: &mut Pto, images: &[PathBuf], placed: &[usize], fisheye: bool, dark_corners: bool) -> Result<()> {
    let n = pto.image_count();
    if n != images.len() || n < 2 {
        return Ok(());
    }
    let mut views = Vec::with_capacity(n);
    for i in 0..n {
        let (Some(v), Some(y), Some(p)) = (pto.image_f64(i, "v"), pto.image_f64(i, "y"), pto.image_f64(i, "p")) else { return Ok(()) };
        views.push((rot::from_hugin(y, p, pto.image_f64(i, "r").unwrap_or(0.0)), v));
    }
    let pictures: Vec<Small> = images.par_iter().map(small).collect::<Result<_>>()?;
    let (gains, corners) = gains(&pictures, &views, placed, fisheye, dark_corners);
    // as nona wants it: 1 + b r² + c r⁴
    let light = |r2: f32| 2f64.powf((corners[0] * r2 + corners[1] * r2 * r2) as f64) - 1.0;
    let (half, edge) = (light(0.5), light(1.0));
    let vc = 2.0 * edge - 4.0 * half;
    let vb = edge - vc;
    if let Some(p) = pto.p_mut() {
        p.set("E", "0");
    }
    for (img, g) in pto.images_mut().into_iter().zip(&gains) {
        img.set_f64("Eev", g[1] as f64);
        // nona divides red and blue by these
        img.set_f64("Er", 2f64.powf((g[1] - g[0]) as f64));
        img.set_f64("Eb", 2f64.powf((g[1] - g[2]) as f64));
        for k in ["Ra", "Rb", "Rc", "Rd", "Re", "Vb", "Vc", "Vd", "Vx", "Vy"] {
            if img.link(k).is_none() {
                img.set(k, "0");
            }
        }
        for (k, v) in [("Vb", vb), ("Vc", vc)] {
            if img.link(k).is_none() {
                img.set_f64(k, v);
            }
        }
    }
    Ok(())
}

/// Gain (EV) to give each picture, per colour.
/// Then the light lost at a distance from the centre: `a r² + b r⁴` EV, `r` = 1 in
/// the corners.
fn gains(pictures: &[Small], views: &[(M3, f64)], placed: &[usize], fisheye: bool, dark_corners: bool) -> (Vec<[f32; 3]>, [f32; 2]) {
    let n = pictures.len();
    // directions spread evenly over the sphere (golden spiral), ~2.3° apart
    const DIRS: usize = 8000;
    let mut seen: Vec<Vec<(u32, [f32; 3], f32)>> = pictures
        .par_iter()
        .zip(views)
        .enumerate()
        .map(|(i, (s, (cam, fov)))| {
            if !placed.contains(&i) {
                return vec![];
            }
            let lens = Lens::new(fisheye, *fov, s.w as f64, s.h as f64);
            let mut out = Vec::new();
            for k in 0..DIRS {
                let z = 1.0 - 2.0 * (k as f64 + 0.5) / DIRS as f64;
                let a = k as f64 * 2.399_963_229_728_653;
                let r = (1.0 - z * z).sqrt();
                let Some((x, y)) = lens.project(rot::apply(cam, [r * a.cos(), r * a.sin(), z])) else { continue };
                // the very edges are darker (vignetting)
                let (mx, my) = (0.04 * lens.w, 0.04 * lens.h);
                if x < mx || y < my || x > lens.w - mx || y > lens.h - my {
                    continue;
                }
                let p = s.px[(y as usize).min(s.h - 1) * s.w + (x as usize).min(s.w - 1)];
                if let (Some(r), Some(g), Some(b)) = (ev(p[0]), ev(p[1]), ev(p[2])) {
                    let far = ((x - lens.w / 2.0).powi(2) + (y - lens.h / 2.0).powi(2)) / ((lens.w * lens.w + lens.h * lens.h) / 4.0);
                    out.push((k as u32, [r, g, b], far as f32));
                }
            }
            out
        })
        .collect();
    let mut corners = [0f32; 2];
    let mut g = even(&seen, n);
    if dark_corners {
        for _ in 0..3 {
            let more = darkening(&seen, &g);
            seen.iter_mut().flatten().for_each(|s| s.1.iter_mut().for_each(|v| *v -= more[0] * s.2 + more[1] * s.2 * s.2));
            corners = [corners[0] + more[0], corners[1] + more[1]];
            g = even(&seen, n);
        }
        // a lens darkens its corners, by two stops at the very most: anything
        // else is the scene (a sun, a moving cloud)
        if !(-2.0..=0.05).contains(&(corners[0] + corners[1])) || corners[0] * 0.25 + corners[1] * 0.0625 > 0.05 {
            return gains(pictures, views, placed, fisheye, false);
        }
    }
    // the picture as a whole keeps its brightness and tint
    for c in 0..3 {
        let mean = placed.iter().map(|&i| g[i][c]).sum::<f32>() / placed.len().max(1) as f32;
        placed.iter().for_each(|&i| g[i][c] = (g[i][c] - mean).clamp(-3.0, 3.0));
    }
    (g, corners)
}

/// Gains (EV) for each picture and colour that make them agree.
fn even(seen: &[Vec<(u32, [f32; 3], f32)>], n: usize) -> Vec<[f32; 3]> {
    // how much brighter each picture is than each other, where they overlap
    let pairs: Vec<(usize, usize, f32, [f32; 3])> = (0..n)
        .flat_map(|i| (i + 1..n).map(move |j| (i, j)))
        .collect::<Vec<_>>()
        .into_par_iter()
        .filter_map(|(i, j)| {
            let mut d: [Vec<f32>; 3] = Default::default();
            let (mut a, mut b) = (seen[i].iter().peekable(), seen[j].iter().peekable());
            while let (Some(p), Some(q)) = (a.peek(), b.peek()) {
                match p.0.cmp(&q.0) {
                    std::cmp::Ordering::Less => {
                        a.next();
                    }
                    std::cmp::Ordering::Greater => {
                        b.next();
                    }
                    std::cmp::Ordering::Equal => {
                        for c in 0..3 {
                            d[c].push(p.1[c] - q.1[c]);
                        }
                        a.next();
                        b.next();
                    }
                }
            }
            let count = d[0].len();
            (count >= 12).then(|| {
                let m = d.map(|mut v| {
                    v.sort_by(|x, y| x.total_cmp(y));
                    v[v.len() / 2]
                });
                (i, j, count as f32, m)
            })
        })
        .collect();
    // gains that cancel these differences, as small as possible
    let mut g = vec![[0f32; 3]; n];
    let mut weight = vec![0f32; n];
    for &(i, j, w, _) in &pairs {
        weight[i] += w;
        weight[j] += w;
    }
    let hold = 0.03 * weight.iter().sum::<f32>() / n as f32;
    for _ in 0..400 {
        let mut sum = vec![[0f32; 3]; n];
        for &(i, j, w, d) in &pairs {
            for c in 0..3 {
                sum[i][c] += w * (g[j][c] - d[c]);
                sum[j][c] += w * (g[i][c] + d[c]);
            }
        }
        for i in 0..n {
            for c in 0..3 {
                // half steps: the plain iteration can oscillate
                g[i][c] = 0.5 * g[i][c] + 0.5 * sum[i][c] / (weight[i] + hold).max(1e-6);
            }
        }
    }
    g
}

/// What is left of the disagreement once the gains `g` are given, as light lost
/// away from the centre (least squares, wild differences left out).
fn darkening(seen: &[Vec<(u32, [f32; 3], f32)>], g: &[[f32; 3]]) -> [f32; 2] {
    let mut at: std::collections::HashMap<u32, Vec<(f32, f32)>> = Default::default();
    for (i, s) in seen.iter().enumerate() {
        for (k, e, far) in s {
            at.entry(*k).or_default().push(((0..3).map(|c| e[c] + g[i][c]).sum::<f32>() / 3.0, *far));
        }
    }
    let mut pairs: Vec<(f32, [f32; 2])> = Vec::new();
    for v in at.values() {
        for (i, a) in v.iter().enumerate() {
            for b in &v[i + 1..] {
                if (a.0 - b.0).abs() < 0.8 && (a.1 - b.1).abs() > 0.1 {
                    pairs.push((a.0 - b.0, [a.1 - b.1, a.1 * a.1 - b.1 * b.1]));
                }
            }
        }
    }
    if pairs.len() < 200 {
        return [0.0; 2];
    }
    let (mut aa, mut ab, mut bb, mut ya, mut yb) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (y, x) in &pairs {
        let w = 1.0 / (1.0 + (*y as f64 / 0.25).powi(2));
        let (y, p, q) = (*y as f64, x[0] as f64, x[1] as f64);
        aa += w * p * p;
        ab += w * p * q;
        bb += w * q * q;
        ya += w * y * p;
        yb += w * y * q;
    }
    let hold = 0.02 * (aa + bb);
    let (aa, bb) = (aa + hold, bb + hold);
    let det = aa * bb - ab * ab;
    [((ya * bb - yb * ab) / det) as f32, ((yb * aa - ya * ab) / det) as f32]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(e: f32) -> f32 {
        let t = (e / 0.25).clamp(0.0, 24.999);
        let j = t as usize;
        CURVE[j] + (t - j as f32) * (CURVE[j + 1] - CURVE[j])
    }

    #[test]
    fn curve_round_trip() {
        for v in [17.0, 60.0, 128.0, 230.0] {
            assert!((value(ev(v).unwrap()) - v).abs() < 0.01);
        }
        assert!(ev(250.0).is_none() && ev(5.0).is_none());
    }

    #[test]
    fn finds_the_gains_despite_a_burnt_out_sun() {
        // a turn over a sky that brightens towards a white sun
        let n = 12;
        let views: Vec<(M3, f64)> = (0..n).map(|i| (rot::from_hugin(i as f64 * 30.0, 0.0, 0.0), 70.0)).collect();
        let truth: Vec<f32> = (0..n).map(|i| 0.3 * (i as f32 * 1.7).sin()).collect();
        let pictures: Vec<Small> = (0..n)
            .map(|i| {
                let (w, h) = (96usize, 54usize);
                let lens = Lens::new(false, 70.0, w as f64, h as f64);
                let back = rot::transpose(&views[i].0);
                let px = (0..w * h)
                    .map(|k| {
                        let d = rot::apply(&back, lens.unproject((k % w) as f64 + 0.5, (k / w) as f64 + 0.5));
                        let sky = 3.0 + d[0] as f32 + if d[0] > 0.97 { 9.0 } else { 0.0 };
                        [value(sky - truth[i]), value(sky + 0.4 - truth[i]), value(sky + 0.8 - 1.2 * truth[i])]
                    })
                    .collect();
                Small { w, h, px }
            })
            .collect();
        let (g, _) = gains(&pictures, &views, &(0..n).collect::<Vec<_>>(), false, false);
        let mean = truth.iter().sum::<f32>() / n as f32;
        for i in 0..n {
            assert!((g[i][1] - (truth[i] - mean)).abs() < 0.06, "{i}: {} for {}", g[i][1], truth[i] - mean);
            assert!((g[i][2] - 1.2 * (truth[i] - mean)).abs() < 0.07);
        }
    }

    #[test]
    fn finds_what_the_lens_darkens() {
        let n = 12;
        let views: Vec<(M3, f64)> = (0..n).map(|i| (rot::from_hugin(i as f64 * 30.0, if i % 2 == 0 { 9.0 } else { -9.0 }, 0.0), 70.0)).collect();
        for loss in [0.0f32, 0.9] {
            let pictures: Vec<Small> = (0..n)
                .map(|i| {
                    let (w, h) = (96usize, 72usize);
                    let lens = Lens::new(false, 70.0, w as f64, h as f64);
                    let back = rot::transpose(&views[i].0);
                    let px = (0..w * h)
                        .map(|k| {
                            let (x, y) = ((k % w) as f64 + 0.5, (k / w) as f64 + 0.5);
                            let d = rot::apply(&back, lens.unproject(x, y));
                            let r2 = (((x - 48.0).powi(2) + (y - 36.0).powi(2)) / 3600.0) as f32;
                            [value(3.5 + d[0] as f32 + 0.2 * (i % 3) as f32 - loss * (0.6 * r2 + 0.4 * r2 * r2)); 3]
                        })
                        .collect();
                    Small { w, h, px }
                })
                .collect();
            let (_, c) = gains(&pictures, &views, &(0..n).collect::<Vec<_>>(), false, true);
            assert!((c[0] + c[1] + loss).abs() < 0.12, "{loss}: {c:?}");
        }
    }
}
