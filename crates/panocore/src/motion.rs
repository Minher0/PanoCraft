//! Camera rotation of every video frame, from the pictures alone.
//!
//! The camera is assumed to turn about its centre (the panorama case): between
//! two frames the picture is then related by a 3-D rotation. The tracker
//! follows that rotation frame after frame against a *key frame*: small patches
//! of the key frame are warped by the predicted rotation, matched in the new
//! frame by phase correlation, and the rotation is refined to fit the matches
//! (Gauss-Newton). A new key frame is taken when the view has moved on. Unlike
//! a shift model this follows any motion: rows, going back, rolling, looking
//! straight down or up (where turning the camera spins the picture).
//!
//! When the field of view is unknown it is measured first: under a rotation,
//! the picture's edges move more than its centre by an amount set by the
//! focal length, so the focal length that best explains frame-to-frame matches
//! is the camera's.

use crate::rot::{self, M3, V3};
use rayon::prelude::*;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Camera model at the analysis resolution. Pixel coordinates are continuous:
/// pixel `i` spans `[i, i+1)`, the picture centre is at `(w/2, h/2)`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Lens {
    pub fisheye: bool,
    /// Focal length, pixels.
    pub f: f64,
    pub w: f64,
    pub h: f64,
}

impl Lens {
    /// `hfov`: horizontal field of view, degrees.
    pub fn new(fisheye: bool, hfov: f64, w: f64, h: f64) -> Lens {
        let half = hfov.to_radians() / 2.0;
        let f = if fisheye { w / 2.0 / half } else { w / 2.0 / half.tan() };
        Lens { fisheye, f, w, h }
    }

    fn fov(&self, size: f64) -> f64 {
        let x = size / 2.0 / self.f;
        2.0 * if self.fisheye { x } else { x.atan() }.to_degrees()
    }

    pub fn hfov(&self) -> f64 {
        self.fov(self.w)
    }

    pub fn vfov(&self) -> f64 {
        self.fov(self.h)
    }

    /// Angle between the optical axis and a corner of the picture, radians.
    pub fn corner_angle(&self) -> f64 {
        let r = rot::normalize(self.unproject(0.0, 0.0));
        r[2].clamp(-1.0, 1.0).acos()
    }

    /// Picture position of a direction in camera coordinates.
    pub fn project(&self, r: V3) -> Option<(f64, f64)> {
        let n = rot::norm(r);
        if n < 1e-12 {
            return None;
        }
        if self.fisheye {
            let th = (r[2] / n).clamp(-1.0, 1.0).acos();
            if th > 1.75 {
                return None;
            }
            let rho = r[0].hypot(r[1]);
            if rho < 1e-12 {
                return Some((self.w / 2.0, self.h / 2.0));
            }
            let k = self.f * th / rho;
            Some((self.w / 2.0 + r[0] * k, self.h / 2.0 + r[1] * k))
        } else {
            if r[2] < 1e-3 * n {
                return None;
            }
            Some((self.w / 2.0 + self.f * r[0] / r[2], self.h / 2.0 + self.f * r[1] / r[2]))
        }
    }

    /// Unit direction (camera coordinates) of a picture position.
    pub fn unproject(&self, x: f64, y: f64) -> V3 {
        let (dx, dy) = (x - self.w / 2.0, y - self.h / 2.0);
        if self.fisheye {
            let rho = dx.hypot(dy);
            if rho < 1e-12 {
                return [0.0, 0.0, 1.0];
            }
            let th = rho / self.f;
            let s = th.sin() / rho;
            [dx * s, dy * s, th.cos()]
        } else {
            rot::normalize([dx / self.f, dy / self.f, 1.0])
        }
    }

    pub fn inside(&self, p: (f64, f64)) -> bool {
        p.0 >= 0.0 && p.0 < self.w && p.1 >= 0.0 && p.1 < self.h
    }
}

/// Small grey frames of the video, in memory.
pub struct Clip {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
    pub len: usize,
}

impl Clip {
    pub fn frame(&self, i: usize) -> &[u8] {
        &self.data[i * self.w * self.h..(i + 1) * self.w * self.h]
    }
}

/// Result of the motion analysis.
#[derive(Debug, Clone)]
pub struct Track {
    /// Camera orientation of each frame (world → camera), in an arbitrary
    /// world frame (the first frame looks along x).
    pub cams: Vec<M3>,
    /// Reliability of each frame's estimate (0: lost, extrapolated).
    pub confidence: Vec<f32>,
    /// How far the picture moved since the previous frame, in frame widths.
    pub speed: Vec<f32>,
    /// How many patches of each frame show something to follow (0: plain sky).
    pub detail: Vec<usize>,
}

// ---------------------------------------------------------------------------
// phase correlation

pub(crate) struct PhaseCorrelator {
    w: usize,
    h: usize,
    window: Vec<f32>,
    row_f: Arc<dyn Fft<f32>>,
    col_f: Arc<dyn Fft<f32>>,
    row_i: Arc<dyn Fft<f32>>,
    col_i: Arc<dyn Fft<f32>>,
}

impl PhaseCorrelator {
    pub(crate) fn new(w: usize, h: usize) -> Self {
        let mut p = FftPlanner::<f32>::new();
        let hann = |i: usize, n: usize| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos();
        let mut window = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                window[y * w + x] = hann(x, w) * hann(y, h);
            }
        }
        PhaseCorrelator { w, h, window, row_f: p.plan_fft_forward(w), col_f: p.plan_fft_forward(h), row_i: p.plan_fft_inverse(w), col_i: p.plan_fft_inverse(h) }
    }

    fn transpose(src: &[Complex32], w: usize, h: usize) -> Vec<Complex32> {
        let mut dst = vec![Complex32::default(); w * h];
        for y in 0..h {
            for x in 0..w {
                dst[x * h + y] = src[y * w + x];
            }
        }
        dst
    }

    pub(crate) fn spectrum(&self, g: &[u8]) -> Vec<Complex32> {
        let v: Vec<f32> = g.iter().map(|&x| x as f32).collect();
        self.spectrum_f32(&v)
    }

    /// 2-D spectrum (windowed, mean removed), stored transposed.
    pub(crate) fn spectrum_f32(&self, g: &[f32]) -> Vec<Complex32> {
        let mean = g.iter().sum::<f32>() / g.len() as f32;
        let mut buf: Vec<Complex32> = g.iter().zip(&self.window).map(|(&v, &w)| Complex32::new((v - mean) * w, 0.0)).collect();
        self.row_f.process(&mut buf);
        let mut t = Self::transpose(&buf, self.w, self.h);
        self.col_f.process(&mut t);
        t
    }

    /// Shift `d` (pixels) such that `b(p) ≈ a(p − d)`, and the correlation
    /// peak height (0..1).
    pub(crate) fn correlate(&self, a: &[Complex32], b: &[Complex32]) -> (f32, f32, f32) {
        let (w, h) = (self.w, self.h);
        let mut r: Vec<Complex32> = a
            .iter()
            .zip(b)
            .map(|(x, y)| {
                let c = x * y.conj();
                let m = c.norm();
                if m > 1e-9 {
                    c / m
                } else {
                    Complex32::default()
                }
            })
            .collect();
        self.col_i.process(&mut r);
        let mut s = Self::transpose(&r, h, w);
        self.row_i.process(&mut s);
        let n = (w * h) as f32;
        let (mut best, mut bi) = (f32::MIN, 0usize);
        for (i, v) in s.iter().enumerate() {
            if v.re > best {
                best = v.re;
                bi = i;
            }
        }
        let (px, py) = (bi % w, bi / w);
        let at = |x: isize, y: isize| s[(y.rem_euclid(h as isize) as usize) * w + x.rem_euclid(w as isize) as usize].re;
        let sub = |l: f32, c: f32, r: f32| {
            let d = l - 2.0 * c + r;
            if d.abs() > 1e-9 {
                (0.5 * (l - r) / d).clamp(-0.5, 0.5)
            } else {
                0.0
            }
        };
        let (pxi, pyi) = (px as isize, py as isize);
        let fx = sub(at(pxi - 1, pyi), best, at(pxi + 1, pyi));
        let fy = sub(at(pxi, pyi - 1), best, at(pxi, pyi + 1));
        let mut dx = px as f32 + fx;
        let mut dy = py as f32 + fy;
        if dx > w as f32 / 2.0 {
            dx -= w as f32;
        }
        if dy > h as f32 / 2.0 {
            dy -= h as f32;
        }
        // a(p) ↔ b(p + d): the cross-power peak sits at −d
        (-dx, -dy, best / n)
    }
}

// ---------------------------------------------------------------------------
// rotation fit

/// A match: direction in the reference camera ↔ position in the other picture.
type Obs = (V3, (f64, f64), f64);

/// Rotation `r` (reference camera → other camera) that best maps the
/// observations, starting from `r0`. Returns it with the RMS error (pixels)
/// of the inliers and their number.
fn solve(lens: &Lens, obs: &[Obs], r0: M3) -> Option<(M3, f64, usize)> {
    if obs.len() < 3 {
        return None;
    }
    let mut r = r0;
    let mut w: Vec<f64> = obs.iter().map(|o| o.2).collect();
    let eps = 1e-4;
    let mut res = vec![f64::MAX; obs.len()];
    for it in 0..8 {
        let mut a = [[0.0; 3]; 3];
        let mut b = [0.0; 3];
        let mut used = 0;
        for (k, (ray, t, _)) in obs.iter().enumerate() {
            if w[k] <= 0.0 {
                continue;
            }
            let p = rot::apply(&r, *ray);
            let Some(q) = lens.project(p) else { continue };
            let e = (t.0 - q.0, t.1 - q.1);
            res[k] = e.0.hypot(e.1);
            let mut j = [[0.0; 3]; 2];
            for (c, axis) in [[eps, 0.0, 0.0], [0.0, eps, 0.0], [0.0, 0.0, eps]].iter().enumerate() {
                let Some(qk) = lens.project(rot::apply(&rot::exp(*axis), p)) else { continue };
                j[0][c] = (qk.0 - q.0) / eps;
                j[1][c] = (qk.1 - q.1) / eps;
            }
            for i in 0..3 {
                for m in 0..3 {
                    a[i][m] += w[k] * (j[0][i] * j[0][m] + j[1][i] * j[1][m]);
                }
                b[i] += w[k] * (j[0][i] * e.0 + j[1][i] * e.1);
            }
            used += 1;
        }
        if used < 3 {
            return None;
        }
        let tr = (a[0][0] + a[1][1] + a[2][2]) * 1e-9 + 1e-12;
        for (i, row) in a.iter_mut().enumerate() {
            row[i] += tr;
        }
        let d = solve3(&a, b)?;
        r = rot::orthonormalize(&rot::mul(&rot::exp(d), &r));
        if it >= 1 {
            // robust: down-weight matches far from the fit
            for k in 0..obs.len() {
                if obs[k].2 > 0.0 && res[k] < f64::MAX {
                    w[k] = obs[k].2 * (1.5 / res[k].max(1.5)).powi(2);
                }
            }
        }
        if rot::norm(d) < 1e-7 && it >= 2 {
            break;
        }
    }
    let mut err = 0.0;
    let mut n = 0;
    for (ray, t, wt) in obs {
        if *wt <= 0.0 {
            continue;
        }
        let Some(q) = lens.project(rot::apply(&r, *ray)) else { continue };
        let e = (t.0 - q.0).hypot(t.1 - q.1);
        if e < 2.5 {
            err += e * e;
            n += 1;
        }
    }
    if n < 3 {
        return None;
    }
    Some((r, (err / n as f64).sqrt(), n))
}

fn solve3(a: &M3, b: V3) -> Option<V3> {
    let det = |m: &M3| m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let d = det(a);
    if d.abs() < 1e-18 {
        return None;
    }
    let mut x = [0.0; 3];
    for c in 0..3 {
        let mut m = *a;
        for r in 0..3 {
            m[r][c] = b[r];
        }
        x[c] = det(&m) / d;
    }
    Some(x)
}

// ---------------------------------------------------------------------------
// tracking

const PATCH: usize = 48;
/// Minimum correlation peak for a patch match to count.
const MIN_PEAK: f32 = 0.09;

/// Least texture of a patch, as the variance left once a smooth gradient is
/// taken out. A plain sky keeps 0.2–0.5 (compression noise, which stays put
/// when the camera turns and would pass for a still camera), the faintest
/// clouds 3 and more.
const MIN_TEXTURE: f32 = 1.5;

/// Variance of a patch around its best-fitting quadratic surface.
fn texture(v: &[f32]) -> f32 {
    // polynomials orthogonal over the samples −1..1, in x and in y
    let n = PATCH;
    let c = |i: usize| (2 * i) as f32 / (n - 1) as f32 - 1.0;
    let m2 = (0..n).map(|i| c(i) * c(i)).sum::<f32>() / n as f32;
    let basis: [fn(f32, f32, f32) -> f32; 6] = [|_, _, _| 1.0, |x, _, _| x, |_, y, _| y, |x, y, _| x * y, |x, _, m| x * x - m, |_, y, m| y * y - m];
    let mut left = v.iter().map(|a| a * a).sum::<f32>();
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    left -= mean * mean * v.len() as f32;
    for b in &basis[1..] {
        let (mut p, mut q) = (0f32, 0f32);
        for (i, a) in v.iter().enumerate() {
            let e = b(c(i % n), c(i / n), m2);
            p += e * (a - mean);
            q += e * e;
        }
        left -= p * p / q;
    }
    (left / v.len() as f32).max(0.0)
}

/// Top-left corners of the patches: a grid over the picture.
fn patch_grid(w: usize, h: usize) -> Vec<(usize, usize)> {
    let s = PATCH;
    let m = 4;
    let nx = 5usize;
    let ny = ((nx as f64 * h as f64 / w as f64).round() as usize).clamp(3, 9);
    let mut out = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let x = m + (w - s - 2 * m) * i / (nx - 1);
            let y = m + (h.saturating_sub(s + 2 * m)) * j / (ny - 1);
            out.push((x, y));
        }
    }
    out
}

fn sample(img: &[u8], w: usize, h: usize, x: f64, y: f64) -> Option<f32> {
    let (fx, fy) = (x - 0.5, y - 0.5);
    if fx < 0.0 || fy < 0.0 || fx > (w - 1) as f64 || fy > (h - 1) as f64 {
        return None;
    }
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (ax, ay) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
    let p = |x: usize, y: usize| img[y * w + x] as f32;
    let top = p(x0, y0) * (1.0 - ax) + p(x1, y0) * ax;
    let bot = p(x0, y1) * (1.0 - ax) + p(x1, y1) * ax;
    Some(top * (1.0 - ay) + bot * ay)
}

struct Key {
    frame: usize,
    /// Spectrum of each patch (None: too flat to match).
    spectra: Vec<Option<Vec<Complex32>>>,
}

struct Tracker<'a> {
    clip: &'a Clip,
    lens: Lens,
    pc: PhaseCorrelator,
    full: PhaseCorrelator,
    grid: Vec<(usize, usize)>,
}

impl<'a> Tracker<'a> {
    fn new(clip: &'a Clip, lens: Lens) -> Self {
        Tracker { clip, lens, pc: PhaseCorrelator::new(PATCH, PATCH), full: PhaseCorrelator::new(clip.w, clip.h), grid: patch_grid(clip.w, clip.h) }
    }

    fn patch_centre(&self, k: usize) -> (f64, f64) {
        let (x, y) = self.grid[k];
        (x as f64 + PATCH as f64 / 2.0, y as f64 + PATCH as f64 / 2.0)
    }

    fn key(&self, frame: usize) -> Key {
        let img = self.clip.frame(frame);
        let w = self.clip.w;
        let spectra = self
            .grid
            .par_iter()
            .map(|&(x0, y0)| {
                let v: Vec<f32> = (0..PATCH * PATCH).map(|i| img[(y0 + i / PATCH) * w + x0 + i % PATCH] as f32).collect();
                (texture(&v) > MIN_TEXTURE).then(|| self.pc.spectrum_f32(&v))
            })
            .collect();
        Key { frame, spectra }
    }

    /// Matches the key frame's patches in frame `t`, warped by the rotation
    /// `r` (key camera → camera `t`). Returns the matches and how many patches
    /// still lie inside frame `t`.
    fn measure(&self, key: &Key, t: usize, r: &M3) -> (Vec<Obs>, usize) {
        let img = self.clip.frame(t);
        let (w, h) = (self.clip.w, self.clip.h);
        let lens = self.lens;
        let res: Vec<(Option<Obs>, bool)> = (0..self.grid.len())
            .into_par_iter()
            .map(|k| {
                let (x0, y0) = self.grid[k];
                let c = self.patch_centre(k);
                let inside = lens.project(rot::apply(r, lens.unproject(c.0, c.1))).is_some_and(|p| lens.inside(p));
                let Some(spec) = &key.spectra[k] else { return (None, inside) };
                let mut v = Vec::with_capacity(PATCH * PATCH);
                let mut missing = 0;
                for i in 0..PATCH * PATCH {
                    let (px, py) = ((x0 + i % PATCH) as f64 + 0.5, (y0 + i / PATCH) as f64 + 0.5);
                    let s = lens.project(rot::apply(r, lens.unproject(px, py))).and_then(|q| sample(img, w, h, q.0, q.1));
                    match s {
                        Some(s) => v.push(s),
                        None => {
                            missing += 1;
                            v.push(f32::NAN);
                        }
                    }
                }
                if missing > PATCH * PATCH / 10 {
                    return (None, inside);
                }
                if missing > 0 {
                    let (sum, n) = v.iter().filter(|x| !x.is_nan()).fold((0.0, 0), |(s, n), &x| (s + x, n + 1));
                    let m = sum / n.max(1) as f32;
                    v.iter_mut().filter(|x| x.is_nan()).for_each(|x| *x = m);
                }
                let (dx, dy, peak) = self.pc.correlate(spec, &self.pc.spectrum_f32(&v));
                if peak < MIN_PEAK || dx.abs() > PATCH as f32 / 3.0 || dy.abs() > PATCH as f32 / 3.0 {
                    return (None, inside);
                }
                // warped(p) = key(p − d): key point c − d ↔ frame point warp(c)
                let Some(target) = lens.project(rot::apply(r, lens.unproject(c.0, c.1))) else { return (None, inside) };
                (Some((lens.unproject(c.0 - dx as f64, c.1 - dy as f64), target, peak as f64)), inside)
            })
            .collect();
        let inside = res.iter().filter(|r| r.1).count();
        (res.into_iter().filter_map(|r| r.0).collect(), inside)
    }

    /// Number of patches of a frame with enough texture to be matched.
    fn detail(&self, frame: usize) -> usize {
        let img = self.clip.frame(frame);
        let w = self.clip.w;
        let mut v = vec![0f32; PATCH * PATCH];
        self.grid
            .iter()
            .filter(|&&(x0, y0)| {
                v.iter_mut().enumerate().for_each(|(i, p)| *p = img[(y0 + i / PATCH) * w + x0 + i % PATCH] as f32);
                texture(&v) > MIN_TEXTURE
            })
            .count()
    }

    /// Rotation from the key frame to frame `t`, starting from `pred`.
    fn track(&self, key: &Key, t: usize, pred: M3) -> Option<(M3, f32, usize, usize)> {
        let mut r = pred;
        let mut last = None;
        // mostly plain sky: the few patches on the land below must do
        let least = if key.spectra.iter().flatten().count() < 8 { 3 } else { 5 };
        for _ in 0..3 {
            let (obs, inside) = self.measure(key, t, &r);
            if obs.len() < least {
                return None;
            }
            let (r2, rms, n) = solve(&self.lens, &obs, r)?;
            let moved = rot::angle_between(&r2, &r) * self.lens.f;
            r = r2;
            last = Some((n, inside, rms, obs.len()));
            if moved < 0.75 {
                break;
            }
        }
        let (n, inside, rms, nobs) = last?;
        if n < least || rms > 1.6 || n * 2 < nobs {
            return None;
        }
        let conf = (n as f32 / self.grid.len() as f32).min(1.0) * (1.0 - rms as f32 / 2.0).clamp(0.2, 1.0);
        Some((r, conf, n, inside))
    }

    /// Camera rotation between consecutive frames from the global picture shift.
    fn shift_rotation(&self, a: usize, b: usize) -> Option<M3> {
        let (dx, dy, peak) = self.full.correlate(&self.full.spectrum(self.clip.frame(a)), &self.full.spectrum(self.clip.frame(b)));
        if peak < 0.03 {
            return None;
        }
        let c = (self.lens.w / 2.0, self.lens.h / 2.0);
        // what was at the centre of `a` is at centre + d in `b`
        Some(rot::align_vectors([0.0, 0.0, 1.0], self.lens.unproject(c.0 + dx as f64, c.1 + dy as f64)))
    }

    fn speed(&self, inc: &M3) -> f32 {
        let lens = self.lens;
        let mut s = 0.0;
        let mut n = 0;
        for k in 0..self.grid.len() {
            let c = self.patch_centre(k);
            if let Some(q) = lens.project(rot::apply(inc, lens.unproject(c.0, c.1))) {
                s += (q.0 - c.0).hypot(q.1 - c.1);
                n += 1;
            }
        }
        if n == 0 {
            1.0
        } else {
            (s / n as f64 / lens.w) as f32
        }
    }
}

/// How far the picture moves before each frame, in frame widths.
pub fn speeds(cams: &[M3], lens: &Lens) -> Vec<f32> {
    let centres: Vec<(f64, f64)> = (0..15).map(|k| (lens.w * ((k % 5) as f64 + 0.5) / 5.0, lens.h * ((k / 5) as f64 + 0.5) / 3.0)).collect();
    let step = |a: &M3, b: &M3| {
        let inc = rot::mul(b, &rot::transpose(a));
        let moves: Vec<f64> = centres.iter().filter_map(|c| lens.project(rot::apply(&inc, lens.unproject(c.0, c.1))).map(|q| (q.0 - c.0).hypot(q.1 - c.1))).collect();
        if moves.is_empty() {
            1.0
        } else {
            (moves.iter().sum::<f64>() / moves.len() as f64 / lens.w) as f32
        }
    };
    let mut out: Vec<f32> = cams.windows(2).map(|w| step(&w[0], &w[1])).collect();
    if let Some(&first) = out.first() {
        out.insert(0, first);
    }
    out.resize(cams.len(), 0.0);
    out
}

/// Follows the camera through the clip.
pub fn track(clip: &Clip, lens: Lens, progress: &(dyn Fn(f32) + Sync)) -> Track {
    let n = clip.len;
    let tr = Tracker::new(clip, lens);
    let mut cams = vec![rot::IDENTITY; n];
    let mut confidence = vec![1f32; n];
    let mut speed = vec![0f32; n];
    let detail: Vec<usize> = (0..n).into_par_iter().map(|i| tr.detail(i)).collect();
    if n == 0 {
        return Track { cams, confidence, speed, detail };
    }
    let mut key = tr.key(0);
    let mut key_cam = rot::IDENTITY;
    let mut rel_prev = rot::IDENTITY;
    // rotation between the last two frames, camera frame
    let mut inc = rot::IDENTITY;
    for t in 1..n {
        let pred = rot::mul(&inc, &rel_prev);
        let mut result = tr.track(&key, t, pred);
        let mut jump = None;
        if result.is_none() {
            // sudden move: start again from the global shift between the frames
            // (a plain sky would always answer "no move")
            jump = if detail[t - 1].min(detail[t]) >= 3 { tr.shift_rotation(t - 1, t) } else { None };
            if let Some(g) = jump {
                result = tr.track(&key, t, rot::mul(&g, &rel_prev));
            }
            if result.is_none() && key.frame != t - 1 {
                // the key frame may be too far: retry against the previous frame
                let k2 = tr.key(t - 1);
                let p2 = jump.unwrap_or(inc);
                if let Some((r, c, nn, ins)) = tr.track(&k2, t, p2) {
                    key = k2;
                    key_cam = cams[t - 1];
                    result = Some((r, c, nn, ins));
                }
            }
        }
        let lost = result.is_none();
        let rel = match result {
            Some((r, c, _, _)) => {
                confidence[t] = c;
                r
            }
            None => {
                confidence[t] = 0.0;
                // keep turning as before (or as the global shift says)
                let step = jump.unwrap_or(inc);
                rot::mul(&step, &rot::mul(&cams[t - 1], &rot::transpose(&key_cam)))
            }
        };
        let rel = rot::orthonormalize(&rel);
        cams[t] = rot::orthonormalize(&rot::mul(&rel, &key_cam));
        inc = rot::mul(&cams[t], &rot::transpose(&cams[t - 1]));
        speed[t] = tr.speed(&inc);
        rel_prev = rel;
        let (n_ok, inside) = result.map(|r| (r.2, r.3)).unwrap_or((0, 0));
        let g = tr.grid.len();
        if lost || inside * 10 < g * 7 || n_ok * 2 < g || rot::angle(&rel) > 0.35 {
            key = tr.key(t);
            key_cam = cams[t];
            rel_prev = rot::IDENTITY;
        }
        if t % 16 == 0 {
            progress(t as f32 / n as f32);
        }
    }
    speed[0] = speed.get(1).copied().unwrap_or(0.0);
    Track { cams, confidence, speed, detail }
}

// ---------------------------------------------------------------------------
// field of view

/// Matches between frame pairs that moved a little: positions in the first
/// frame ↔ positions in the second, plus the global shift between them.
fn calibration_matches(clip: &Clip) -> Vec<(usize, usize, Vec<((f64, f64), (f64, f64), f64)>, (f64, f64))> {
    let n = clip.len;
    if n < 3 {
        return vec![];
    }
    let full = PhaseCorrelator::new(clip.w, clip.h);
    let pc = PhaseCorrelator::new(PATCH, PATCH);
    let grid = patch_grid(clip.w, clip.h);
    let samples = 240.min(n - 1);
    let starts: Vec<usize> = (0..samples).map(|k| k * (n - 1) / samples).collect();
    let (w, h) = (clip.w, clip.h);
    starts
        .par_iter()
        .filter_map(|&i| {
            let si = full.spectrum(clip.frame(i));
            let (dx, dy, p) = full.correlate(&si, &full.spectrum(clip.frame(i + 1)));
            let s1 = dx.hypot(dy);
            if p < 0.03 || s1 < 0.4 {
                return None;
            }
            let gap = ((14.0 / s1).round() as usize).clamp(1, 8);
            let j = (i + gap).min(n - 1);
            let (dx, dy, p) = if j == i + 1 { (dx, dy, p) } else { full.correlate(&si, &full.spectrum(clip.frame(j))) };
            let s = dx.hypot(dy);
            if p < 0.03 || s < 4.0 || s > w as f32 * 0.25 {
                return None;
            }
            let (sx, sy) = (dx.round() as isize, dy.round() as isize);
            let (a, b) = (clip.frame(i), clip.frame(j));
            let mut m = Vec::new();
            for &(x0, y0) in &grid {
                let (x1, y1) = (x0 as isize + sx, y0 as isize + sy);
                if x1 < 0 || y1 < 0 || x1 as usize + PATCH > w || y1 as usize + PATCH > h {
                    continue;
                }
                let pa: Vec<f32> = (0..PATCH * PATCH).map(|q| a[(y0 + q / PATCH) * w + x0 + q % PATCH] as f32).collect();
                if texture(&pa) < MIN_TEXTURE {
                    continue;
                }
                let pb: Vec<f32> = (0..PATCH * PATCH).map(|q| b[(y1 as usize + q / PATCH) * w + x1 as usize + q % PATCH] as f32).collect();
                let (ex, ey, peak) = pc.correlate(&pc.spectrum_f32(&pa), &pc.spectrum_f32(&pb));
                if peak < MIN_PEAK || ex.abs() > 10.0 || ey.abs() > 10.0 {
                    continue;
                }
                // patch b(p) = a(p − e) at offset S: a(c − e) ↔ b(c + S)
                let c = (x0 as f64 + PATCH as f64 / 2.0, y0 as f64 + PATCH as f64 / 2.0);
                m.push(((c.0 - ex as f64, c.1 - ey as f64), (c.0 + sx as f64, c.1 + sy as f64), peak as f64));
            }
            (m.len() >= 8).then_some((i, j, m, (dx as f64, dy as f64)))
        })
        .collect()
}

/// Mean robust misfit of the matches for a lens.
fn calibration_cost(lens: &Lens, pairs: &Pairs) -> f64 {
    let costs: Vec<f64> = pairs
        .par_iter()
        .filter_map(|(m, shift)| {
            let obs: Vec<Obs> = m.iter().map(|(a, b, w)| (lens.unproject(a.0, a.1), *b, *w)).collect();
            let c = (lens.w / 2.0, lens.h / 2.0);
            let r0 = rot::align_vectors([0.0, 0.0, 1.0], lens.unproject(c.0 + shift.0, c.1 + shift.1));
            let (r, _, _) = solve(lens, &obs, r0)?;
            let mut s = 0.0;
            for (ray, t, _) in &obs {
                let e = lens.project(rot::apply(&r, *ray)).map(|q| (t.0 - q.0).powi(2) + (t.1 - q.1).powi(2)).unwrap_or(9.0);
                s += e.min(9.0);
            }
            Some(s / obs.len() as f64)
        })
        .collect();
    if costs.len() < pairs.len() / 2 {
        return f64::MAX;
    }
    costs.iter().sum::<f64>() / costs.len() as f64
}

type Pairs = Vec<(Vec<((f64, f64), (f64, f64), f64)>, (f64, f64))>;

/// Best field of view on a grid, if the cost curve has a clear minimum.
fn best_fov(pairs: &Pairs, fisheye: bool, w: f64, h: f64, lo: f64, hi: f64, step: f64, contrast: f64) -> Option<f64> {
    let cost = |f: f64| calibration_cost(&Lens::new(fisheye, f, w, h), pairs);
    let grid: Vec<(f64, f64)> = (0..=((hi - lo) / step).round() as usize).map(|k| lo + k as f64 * step).map(|f| (f, cost(f))).collect();
    let (bi, &(bf, bc)) = grid.iter().enumerate().min_by(|a, b| a.1 .1.total_cmp(&b.1 .1))?;
    if bi == 0 || bi == grid.len() - 1 || !bc.is_finite() {
        return None;
    }
    // the minimum must stand out: a flat curve means the motion cannot tell
    let far = grid.iter().filter(|(f, _)| (f - bf).abs() >= 15.0).map(|g| g.1).fold(f64::MAX, f64::min);
    if far < f64::MAX && !(bc < far * contrast) {
        return None;
    }
    // golden-section refinement around the best grid point
    let (mut a, mut b) = (bf - step, bf + step);
    let g = 0.618_033_988_75;
    let (mut x1, mut x2) = (b - g * (b - a), a + g * (b - a));
    let (mut c1, mut c2) = (cost(x1), cost(x2));
    for _ in 0..14 {
        if c1 < c2 {
            b = x2;
            x2 = x1;
            c2 = c1;
            x1 = b - g * (b - a);
            c1 = cost(x1);
        } else {
            a = x1;
            x1 = x2;
            c1 = c2;
            x2 = a + g * (b - a);
            c2 = cost(x2);
        }
    }
    Some((a + b) / 2.0)
}

/// Re-measures the matches of each pair with patches warped by the rotation
/// fitted for `lens`: much more precise than plain patches once the field of
/// view is roughly known.
fn refine_matches(clip: &Clip, lens: Lens, pairs: &[(usize, usize)], coarse: &Pairs) -> Pairs {
    let tr = Tracker::new(clip, lens);
    pairs
        .par_iter()
        .zip(coarse.par_iter())
        .filter_map(|(&(i, j), (m, shift))| {
            let obs: Vec<Obs> = m.iter().map(|(a, b, w)| (lens.unproject(a.0, a.1), *b, *w)).collect();
            let c = (lens.w / 2.0, lens.h / 2.0);
            let r0 = rot::align_vectors([0.0, 0.0, 1.0], lens.unproject(c.0 + shift.0, c.1 + shift.1));
            let (r, _, _) = solve(&lens, &obs, r0)?;
            let key = tr.key(i);
            let (obs, _) = tr.measure(&key, j, &r);
            let m: Vec<((f64, f64), (f64, f64), f64)> = obs.iter().filter_map(|(ray, t, w)| Some((lens.project(*ray)?, *t, *w))).collect();
            (m.len() >= 8).then_some((m, *shift))
        })
        .collect()
}

/// Horizontal field of view (degrees) that best explains the motion, if the
/// video shows enough of it to tell.
pub fn estimate_hfov(clip: &Clip, fisheye: bool) -> Option<f64> {
    let (ids, coarse): (Vec<(usize, usize)>, Pairs) = calibration_matches(clip).into_iter().map(|(i, j, m, s)| ((i, j), (m, s))).unzip();
    if coarse.len() < 12 {
        return None;
    }
    let (w, h) = (clip.w as f64, clip.h as f64);
    let (lo, hi) = if fisheye { (90.0, 200.0) } else { (30.0, 150.0) };
    let f0 = best_fov(&coarse, fisheye, w, h, lo, hi, 2.5, 1.0)?;
    let fine = refine_matches(clip, Lens::new(fisheye, f0, w, h), &ids, &coarse);
    if fine.len() < 12 {
        return None;
    }
    let f1 = best_fov(&fine, fisheye, w, h, (f0 - 30.0).max(lo), (f0 + 30.0).min(hi), 1.0, 0.85)?;
    Some(f1)
}

/// Refines the field of view on pairs of frames far apart (a third of the
/// view): their perspective differs much more than between neighbouring
/// frames, so the focal length shows much more clearly. The pairs are
/// matched with patches warped by the rotation tracked with `hfov`, which is
/// accurate over such short spans. Returns None when the video has no such
/// pairs or the measure is not clear.
pub fn refine_hfov(clip: &Clip, fisheye: bool, hfov: f64, track0: &Track) -> Option<f64> {
    let (w, h) = (clip.w as f64, clip.h as f64);
    let lens = Lens::new(fisheye, hfov, w, h);
    let cams = &track0.cams;
    let n = cams.len();
    let fov = lens.hfov().min(lens.vfov()).to_radians();
    let mut ids = Vec::new();
    let mut i = 0;
    while i + 1 < n {
        if let Some(j) = (i + 1..n).find(|&j| rot::angle_between(&cams[i], &cams[j]) >= 0.33 * fov) {
            if rot::angle_between(&cams[i], &cams[j]) < 0.5 * fov && track0.confidence[i..=j].iter().all(|&c| c > 0.0) {
                ids.push((i, j));
            }
        }
        i += (n / 150).max(2);
    }
    let tr = Tracker::new(clip, lens);
    let pairs: Pairs = ids
        .par_iter()
        .filter_map(|&(i, j)| {
            let key = tr.key(i);
            let pred = rot::mul(&cams[j], &rot::transpose(&cams[i]));
            let (r, _, nn, _) = tr.track(&key, j, pred)?;
            if nn < 8 {
                return None;
            }
            let (obs, _) = tr.measure(&key, j, &r);
            let m: Vec<((f64, f64), (f64, f64), f64)> = obs.iter().filter_map(|(ray, t, wt)| Some((lens.project(*ray)?, *t, *wt))).collect();
            // the global shift seeds the fit: take it from the matches
            let c = (w / 2.0, h / 2.0);
            let q = lens.project(rot::apply(&r, [0.0, 0.0, 1.0]))?;
            (m.len() >= 8).then_some((m, (q.0 - c.0, q.1 - c.1)))
        })
        .collect();
    if pairs.len() < 10 {
        return None;
    }
    let (lo, hi) = ((hfov * 0.8).max(20.0), (hfov * 1.25).min(if fisheye { 220.0 } else { 160.0 }));
    best_fov(&pairs, fisheye, w, h, lo, hi, 1.0, 0.85)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn hash(x: i64, y: i64, z: i64) -> f64 {
        let mut h = (x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663) ^ z.wrapping_mul(83492791)) as u64;
        h ^= h >> 13;
        h = h.wrapping_mul(0x5bd1e995);
        h ^= h >> 15;
        (h % 10007) as f64 / 10007.0
    }

    /// Value noise (trilinear) at `p`.
    fn noise(p: V3) -> f64 {
        let f = [p[0].floor(), p[1].floor(), p[2].floor()];
        let t: Vec<f64> = (0..3).map(|i| { let u = p[i] - f[i]; u * u * (3.0 - 2.0 * u) }).collect();
        let (x, y, z) = (f[0] as i64, f[1] as i64, f[2] as i64);
        let mut v = 0.0;
        for c in 0..8 {
            let (dx, dy, dz) = ((c & 1) as i64, ((c >> 1) & 1) as i64, ((c >> 2) & 1) as i64);
            let wgt = (if dx == 1 { t[0] } else { 1.0 - t[0] }) * (if dy == 1 { t[1] } else { 1.0 - t[1] }) * (if dz == 1 { t[2] } else { 1.0 - t[2] });
            v += wgt * hash(x + dx, y + dy, z + dz);
        }
        v
    }

    /// A textured world (value noise of all sizes) seen through `lens` from
    /// orientation `cam`.
    pub(crate) fn render(cam: &M3, lens: &Lens) -> Vec<u8> {
        let (w, h) = (lens.w as usize, lens.h as usize);
        let ct = rot::transpose(cam);
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                // 2×2 supersampling, like a video scaled down
                let mut v = 0.0;
                for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    let d = rot::apply(&ct, lens.unproject(x as f64 + sx, y as f64 + sy));
                    for (k, fr) in [4.0, 9.0, 19.0, 37.0].iter().enumerate() {
                        v += (noise(rot::scale(d, *fr)) - 0.5) / (1.0 + k as f64 * 0.4) / 4.0;
                    }
                }
                out[y * w + x] = (128.0 + 110.0 * v).clamp(0.0, 255.0) as u8;
            }
        }
        out
    }

    pub(crate) fn clip_of(cams: &[M3], lens: &Lens) -> Clip {
        let mut data = Vec::new();
        for c in cams {
            data.extend(render(c, lens));
        }
        Clip { w: lens.w as usize, h: lens.h as usize, data, len: cams.len() }
    }

    /// A sweep from straight down, spinning, up to the horizon, round, then up.
    pub(crate) fn drone_path() -> Vec<M3> {
        let mut out = Vec::new();
        let n = 150;
        for i in 0..n {
            let t = i as f64 / (n - 1) as f64;
            let yaw = t * 400.0;
            let pitch = -88.0 + t * 160.0;
            let roll = (t * 9.0).sin() * 6.0;
            out.push(rot::from_hugin(yaw, pitch, roll));
        }
        out
    }

    #[test]
    fn lens_round_trip() {
        for fisheye in [false, true] {
            let l = Lens::new(fisheye, 100.0, 256.0, 192.0);
            let p = l.project(l.unproject(30.0, 170.0)).unwrap();
            assert!((p.0 - 30.0).abs() < 1e-9 && (p.1 - 170.0).abs() < 1e-9);
            assert!((l.hfov() - 100.0).abs() < 1e-9);
        }
    }

    #[test]
    fn correlate_sign() {
        let lens = Lens::new(false, 70.0, 96.0, 64.0);
        let a = render(&rot::IDENTITY, &lens);
        // content shifted right by 3 px, down by 2
        let mut b = vec![0u8; a.len()];
        for y in 0..64 {
            for x in 0..96 {
                let (sx, sy) = (x as isize - 3, y as isize - 2);
                b[y * 96 + x] = if sx >= 0 && sy >= 0 { a[sy as usize * 96 + sx as usize] } else { 128 };
            }
        }
        let pc = PhaseCorrelator::new(96, 64);
        let (dx, dy, _) = pc.correlate(&pc.spectrum(&a), &pc.spectrum(&b));
        assert!((dx - 3.0).abs() < 0.3 && (dy - 2.0).abs() < 0.3, "{dx} {dy}");
    }

    #[test]
    fn tracks_through_the_poles() {
        let lens = Lens::new(false, 95.0, 160.0, 120.0);
        let truth = drone_path();
        let clip = clip_of(&truth, &lens);
        let tr = track(&clip, lens, &|_| {});
        // compare relative to the first frame (the world frame is arbitrary)
        let mut worst: f64 = 0.0;
        for i in 0..truth.len() {
            let a = rot::mul(&truth[i], &rot::transpose(&truth[0]));
            let b = rot::mul(&tr.cams[i], &rot::transpose(&tr.cams[0]));
            worst = worst.max(rot::angle_between(&a, &b).to_degrees());
        }
        assert!(worst < 3.0, "drift {worst:.2}°");
        assert!(tr.confidence.iter().filter(|&&c| c == 0.0).count() == 0);
    }

    #[test]
    fn measures_the_field_of_view() {
        for truth in [95.0, 62.0] {
            let lens = Lens::new(false, truth, 160.0, 120.0);
            let clip = clip_of(&drone_path(), &lens);
            let f0 = estimate_hfov(&clip, false).expect("no estimate");
            assert!((f0 - truth).abs() < 4.0, "first estimate {f0} for {truth}");
            // then on frames far apart, with the motion known
            let t = track(&clip, Lens::new(false, f0, 160.0, 120.0), &|_| {});
            let f1 = refine_hfov(&clip, false, f0, &t).expect("no refined estimate");
            assert!((f1 - truth).abs() < 1.0, "refined {f1} for {truth} (first {f0})");
        }
    }
}
