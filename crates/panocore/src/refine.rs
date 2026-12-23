//! Makes the pictures agree with each other, pixel for pixel.
//!
//! Hugin places the pictures from a few dozen matches and one distortion
//! coefficient. On real videos the pictures then still disagree by ten pixels
//! and more where they overlap: roads break, trees double. Three causes, dealt
//! with in this order on thousands of measures spread over all the overlaps:
//!
//! * the lens: all its coefficients are fitted (angle, a, b, c, centre);
//! * the sensor: it reads the picture line after line, so a camera that turns
//!   (100° a second, for a drone) leans the picture. The speed is known from
//!   the tracking; the time a picture takes to be read is fitted;
//! * the place: hand or drone, a camera moves while it turns, and what is near
//!   shifts against what is far. No orientation explains that: each picture is
//!   given a smooth elastic correction, as small as possible, shared between
//!   the pictures that disagree.
//!
//! The pictures are resampled once, with all of it; the rest of the chain
//! (preview, export, Hugin project) works as before on straight pictures.

use crate::job::JobCtx;
use crate::pto::{Line, Params, Pto};
use crate::rot::{self, M3, V3};
use anyhow::{Context, Result};
use image::GenericImageView;
use rayon::prelude::*;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What is known of a video beyond its pictures.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Turning {
    /// Speed of rotation of the camera at each picture, in its own axes, rad/s.
    pub speed: Vec<V3>,
    /// The sensor's lines are the columns of the picture (phone held upright).
    pub sideways: bool,
}

/// What was done, for the log.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Disagreement between pictures (median, 90th percentile), in pixels of
    /// the original pictures: as Hugin left them, after the fit, at the end.
    pub before: (f64, f64),
    pub fitted: (f64, f64),
    pub after: (f64, f64),
    pub readout_ms: f64,
    /// Pictures written again.
    pub changed: usize,
}

// ---------------------------------------------------------------------------
// camera

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Lens {
    pub fisheye: bool,
    pub w: f64,
    pub h: f64,
    /// Horizontal field of view (degrees), then Hugin's a, b, c, d, e.
    pub p: [f64; 6],
}

impl Lens {
    pub(crate) fn focal(&self) -> f64 {
        let half = self.p[0].to_radians() / 2.0;
        self.w / 2.0 / if self.fisheye { half } else { half.tan() }
    }

    /// The perfect lens of the same focal length, on a picture just large enough
    /// for all that this one shows. (Hugin's distortion is a polynomial: far
    /// from the centre it comes back on itself, and pictures show again as
    /// ghosts where they have no business. A straight picture has none.)
    fn perfect(&self) -> Lens {
        let f = self.focal();
        let plain = Lens { p: [self.p[0], 0.0, 0.0, 0.0, 0.0, 0.0], ..*self };
        let (mut x, mut y) = (0f64, 0f64);
        for k in 0..=40 {
            let t = k as f64 / 40.0;
            for q in [[t * self.w, 0.0], [t * self.w, self.h], [0.0, t * self.h], [self.w, t * self.h]] {
                if let Some(p) = plain.project(self.unproject(q)) {
                    x = x.max((p[0] - self.w / 2.0).abs());
                    y = y.max((p[1] - self.h / 2.0).abs());
                }
            }
        }
        let size = |half: f64, was: f64| if (2.0 * half - was).abs() < 1.0 { was } else { (half.min(0.7 * was).ceil() * 2.0).max(16.0) };
        let (w, h) = (size(x, self.w), size(y, self.h));
        let half = w / 2.0 / f;
        Lens { fisheye: self.fisheye, w, h, p: [2.0 * if self.fisheye { half } else { half.atan() }.to_degrees(), 0.0, 0.0, 0.0, 0.0, 0.0] }
    }

    fn stretch(&self, r: f64) -> f64 {
        let [_, a, b, c, ..] = self.p;
        ((a * r + b) * r + c) * r + 1.0 - a - b - c
    }

    /// Position in the picture (pixel `i` spans `[i, i+1)`) of a direction of
    /// the camera (x right, y down, z forward).
    pub(crate) fn project(&self, v: V3) -> Option<[f64; 2]> {
        let f = self.focal();
        let (x, y) = if self.fisheye {
            let rho = v[0].hypot(v[1]);
            let th = rho.atan2(v[2]);
            if th > 1.8 {
                return None;
            }
            let k = if rho > 1e-12 { f * th / rho } else { 0.0 };
            (v[0] * k, v[1] * k)
        } else {
            if v[2] < 0.05 * rot::norm(v) {
                return None;
            }
            (f * v[0] / v[2], f * v[1] / v[2])
        };
        let s = self.stretch(x.hypot(y) / (self.w.min(self.h) / 2.0));
        Some([x * s + self.w / 2.0 + self.p[4], y * s + self.h / 2.0 + self.p[5]])
    }

    pub(crate) fn unproject(&self, q: [f64; 2]) -> V3 {
        let unit = self.w.min(self.h) / 2.0;
        let (x, y) = (q[0] - self.w / 2.0 - self.p[4], q[1] - self.h / 2.0 - self.p[5]);
        let seen = x.hypot(y) / unit;
        let mut r = seen;
        for _ in 0..6 {
            let e = r * self.stretch(r) - seen;
            let [_, a, b, c, ..] = self.p;
            let slope = ((4.0 * a * r + 3.0 * b) * r + 2.0 * c) * r + 1.0 - a - b - c;
            r -= e / slope.max(0.2);
        }
        let s = self.stretch(r).max(0.2);
        let (x, y) = (x / s, y / s);
        let f = self.focal();
        if self.fisheye {
            let rho = x.hypot(y);
            if rho < 1e-12 {
                return [0.0, 0.0, 1.0];
            }
            let th = rho / f;
            [x / rho * th.sin(), y / rho * th.sin(), th.cos()]
        } else {
            rot::normalize([x / f, y / f, 1.0])
        }
    }
}

/// Smooth displacement of a picture, known at the nodes of a grid.
#[derive(Debug, Clone)]
pub(crate) struct Mesh {
    nx: usize,
    ny: usize,
    /// Pixels between nodes.
    sx: f64,
    sy: f64,
    d: Vec<[f64; 2]>,
}

impl Mesh {
    pub(crate) fn new(w: f64, h: f64) -> Mesh {
        // square cells, 20 along the longest side
        let cell = w.max(h) / 20.0;
        let (nx, ny) = ((w / cell).round().max(1.0) as usize + 1, (h / cell).round().max(1.0) as usize + 1);
        Mesh { nx, ny, sx: w / (nx - 1) as f64, sy: h / (ny - 1) as f64, d: vec![[0.0; 2]; nx * ny] }
    }

    /// The four nodes around a position, with their weights.
    fn around(&self, q: [f64; 2]) -> [(usize, f64); 4] {
        let (u, v) = ((q[0] / self.sx).clamp(0.0, (self.nx - 1) as f64), (q[1] / self.sy).clamp(0.0, (self.ny - 1) as f64));
        let (i, j) = ((u as usize).min(self.nx.max(2) - 2), (v as usize).min(self.ny.max(2) - 2));
        let (a, b) = (u - i as f64, v - j as f64);
        let k = j * self.nx + i;
        [(k, (1.0 - a) * (1.0 - b)), (k + 1, a * (1.0 - b)), (k + self.nx, (1.0 - a) * b), (k + self.nx + 1, a * b)]
    }

    fn at(&self, q: [f64; 2]) -> [f64; 2] {
        let mut o = [0.0; 2];
        for (k, w) in self.around(q) {
            o[0] += w * self.d[k][0];
            o[1] += w * self.d[k][1];
        }
        o
    }
}

#[derive(Clone)]
pub(crate) struct Model {
    pub lenses: Vec<Lens>,
    /// Which lens took each picture.
    pub lens: Vec<usize>,
    /// World to camera, at the middle of the picture.
    pub cams: Vec<M3>,
    pub speed: Vec<V3>,
    pub sideways: bool,
    /// Seconds from the first line to the last one.
    pub readout: f64,
    pub mesh: Vec<Mesh>,
}

impl Model {
    /// When, from the middle of the picture, that position was read.
    fn when(&self, i: usize, q: [f64; 2]) -> f64 {
        let l = &self.lenses[self.lens[i]];
        let part = if self.sideways { q[0] / l.w } else { q[1] / l.h };
        (part.clamp(0.0, 1.0) - 0.5) * self.readout
    }

    /// Direction seen by the camera as it is `t` seconds later.
    fn later(&self, i: usize, v: V3, t: f64) -> V3 {
        let w = self.speed[i];
        let d = rot::scale(rot::cross(w, v), t);
        rot::add(v, rot::add(d, rot::scale(rot::cross(w, d), t / 2.0)))
    }

    /// Where a direction of the camera (at mid-time) falls, without the mesh.
    fn from_camera(&self, i: usize, v: V3) -> Option<[f64; 2]> {
        let l = &self.lenses[self.lens[i]];
        let mut q = l.project(v)?;
        if self.readout != 0.0 && self.speed[i] != [0.0; 3] {
            for _ in 0..2 {
                q = l.project(self.later(i, v, self.when(i, q)))?;
            }
        }
        Some(q)
    }

    /// Gives up the lenses that cannot be, each picture still aimed at the same place.
    fn tame(&mut self) {
        let old = self.lenses.clone();
        for l in &mut self.lenses {
            let plain = Lens { p: [l.p[0], 0.0, 0.0, 0.0, 0.0, 0.0], ..*l };
            if !sane(l) || l.p[4].abs() > 0.03 * l.w || l.p[5].abs() > 0.03 * l.h {
                *l = plain;
            }
        }
        // a picture alone with its lens among many taken with another one is
        // most likely one of them, cropped
        let shots = |k: usize| self.lens.iter().filter(|&&l| l == k).count();
        if let Some(main) = (0..old.len()).max_by_key(|&k| shots(k)).filter(|&k| 2 * shots(k) > self.lens.len()) {
            let m = self.lenses[main];
            for k in 0..old.len() {
                let l = self.lenses[k];
                if l != old[k] && k != main && shots(k) == 1 && l.fisheye == m.fisheye {
                    let half = l.w / 2.0 / m.focal();
                    self.lenses[k].p[0] = 2.0 * if l.fisheye { half } else { half.atan() }.to_degrees();
                }
            }
        }
        for (i, c) in self.cams.iter_mut().enumerate() {
            let l = self.lens[i];
            if old[l] != self.lenses[l] {
                let centre = Lens { p: [old[l].p[0], 0.0, 0.0, 0.0, old[l].p[4], old[l].p[5]], ..old[l] }.unproject([old[l].w / 2.0, old[l].h / 2.0]);
                *c = rot::orthonormalize(&rot::mul(&rot::align_vectors(centre, [0.0, 0.0, 1.0]), c));
            }
        }
    }

    pub(crate) fn project(&self, i: usize, dir: V3) -> Option<[f64; 2]> {
        let q = self.from_camera(i, rot::apply(&self.cams[i], dir))?;
        let d = self.mesh[i].at(q);
        Some([q[0] + d[0], q[1] + d[1]])
    }

    /// World direction of a position, without the mesh.
    pub(crate) fn unproject(&self, i: usize, q: [f64; 2]) -> V3 {
        let mut v = self.lenses[self.lens[i]].unproject(q);
        if self.readout != 0.0 {
            v = self.later(i, v, -self.when(i, q));
        }
        rot::normalize(rot::apply(&rot::transpose(&self.cams[i]), v))
    }
}

// ---------------------------------------------------------------------------
// measures

/// Grey picture, reduced.
struct Grey {
    w: usize,
    h: usize,
    /// Its size divided by that of the original.
    s: f64,
    px: Vec<u8>,
}

impl Grey {
    fn half(&self) -> Grey {
        let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
        let px = (0..w * h)
            .map(|k| {
                let (x, y) = ((k % w) * 2, (k / w) * 2);
                let at = |x: usize, y: usize| self.px[y.min(self.h - 1) * self.w + x.min(self.w - 1)] as u32;
                ((at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1) + 2) / 4) as u8
            })
            .collect();
        Grey { w, h, s: self.s / 2.0, px }
    }

    /// Value at a position of the original picture.
    fn at(&self, q: [f64; 2]) -> Option<f32> {
        let (x, y) = (q[0] * self.s - 0.5, q[1] * self.s - 0.5);
        if !(x >= 1.0 && y >= 1.0 && x < (self.w - 2) as f64 && y < (self.h - 2) as f64) {
            return None;
        }
        let (i, j) = (x as usize, y as usize);
        let (a, b) = ((x - i as f64) as f32, (y - j as f64) as f32);
        let k = j * self.w + i;
        let p = |k: usize| self.px[k] as f32;
        Some((p(k) * (1.0 - a) + p(k + 1) * a) * (1.0 - b) + (p(k + self.w) * (1.0 - a) + p(k + self.w + 1) * a) * b)
    }
}

/// Side of the patches compared, pixels.
const PATCH: usize = 64;

/// What a patch shows, as a line.
#[derive(Clone, Copy)]
struct Edge {
    across: [f32; 2],
    much: f32,
}

struct Matcher {
    window: Vec<f32>,
    forward: Arc<dyn Fft<f32>>,
    back: Arc<dyn Fft<f32>>,
}

impl Matcher {
    fn new() -> Matcher {
        let mut p = FftPlanner::new();
        let hann = |i: usize| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * (i as f32 + 0.5) / PATCH as f32).cos();
        let window = (0..PATCH * PATCH).map(|k| hann(k % PATCH) * hann(k / PATCH)).collect();
        Matcher { window, forward: p.plan_fft_forward(PATCH), back: p.plan_fft_inverse(PATCH) }
    }

    fn transform(f: &Arc<dyn Fft<f32>>, buf: &mut [Complex32]) {
        for _ in 0..2 {
            f.process(buf);
            for y in 0..PATCH {
                for x in y + 1..PATCH {
                    buf.swap(y * PATCH + x, x * PATCH + y);
                }
            }
        }
    }

    /// Spectrum of a patch; None when there is nothing to see in it. With it,
    /// the direction its changes mostly go in, and how much so: 1 when all it
    /// shows is a line (a horizon, a roof), seen across.
    fn spectrum(&self, g: &[f32]) -> Option<(Vec<Complex32>, Edge)> {
        let mean = g.iter().sum::<f32>() / g.len() as f32;
        let mut b: Vec<Complex32> = g.iter().zip(&self.window).map(|(v, w)| Complex32::new((v - mean) * w, 0.0)).collect();
        let power = b.iter().map(|c| c.re * c.re).sum::<f32>() / g.len() as f32;
        if power < 1.0 {
            return None;
        }
        Self::transform(&self.forward, &mut b);
        // the mean, and slopes of light, say nothing of the place
        b[0] = Complex32::default();
        // the broad shapes only: waves and leaves have no say
        const SIDE: usize = PATCH / 4;
        let mut broad = [0f32; SIDE * SIDE];
        for (k, v) in g.iter().enumerate() {
            broad[k / PATCH / 4 * SIDE + k % PATCH / 4] += v / 16.0;
        }
        let (mut xx, mut xy, mut yy) = (0f32, 0f32, 0f32);
        for y in 1..SIDE - 1 {
            for x in 1..SIDE - 1 {
                let k = y * SIDE + x;
                let w = self.window[(4 * y + 2) * PATCH + 4 * x + 2];
                let (dx, dy) = ((broad[k + 1] - broad[k - 1]) * w, (broad[k + SIDE] - broad[k - SIDE]) * w);
                xx += dx * dx;
                xy += dx * dy;
                yy += dy * dy;
            }
        }
        let spread = ((xx - yy).powi(2) + 4.0 * xy * xy).sqrt();
        let t = 0.5 * (2.0 * xy).atan2(xx - yy);
        Some((b, Edge { across: [t.cos(), t.sin()], much: spread / (xx + yy).max(1e-6) }))
    }

    /// Same as [`Matcher::shift`] between two patches that show a line, `n`
    /// across it: how far it moved that way. Works on their mean profiles across
    /// the line, where glitter and grain fade away.
    fn across_line(&self, a: &[f32], b: &[f32], n: [f32; 2]) -> Option<f64> {
        const R: usize = 30;
        const REACH: isize = 24;
        let profile = |g: &[f32]| -> Option<Vec<f32>> {
            let mut p = vec![[0f32; 2]; 2 * R + 2];
            for (k, v) in g.iter().enumerate() {
                let (x, y) = ((k % PATCH) as f32 - 31.5, (k / PATCH) as f32 - 31.5);
                let (s, t) = (x * n[0] + y * n[1] + R as f32, y * n[0] - x * n[1]);
                if t.abs() > 22.0 || !(0.0..2.0 * R as f32).contains(&s) {
                    continue;
                }
                let u = s.fract();
                for (i, w) in [(s as usize, 1.0 - u), (s as usize + 1, u)] {
                    p[i][0] += w * v;
                    p[i][1] += w;
                }
            }
            let p: Vec<f32> = p[..=2 * R].iter().map(|v| (v[1] > 4.0).then(|| v[0] / v[1])).collect::<Option<_>>()?;
            Some((0..p.len()).map(|i| p[(i + 1).min(2 * R)] - p[i.saturating_sub(1)]).collect())
        };
        let (a, b) = (profile(a)?, profile(b)?);
        let alike = |k: isize| -> f32 {
            let (mut ab, mut aa, mut bb) = (0f32, 0f32, 0f32);
            for i in 0..a.len() as isize {
                if (0..b.len() as isize).contains(&(i + k)) {
                    let (u, v) = (a[i as usize], b[(i + k) as usize]);
                    ab += u * v;
                    aa += u * u;
                    bb += v * v;
                }
            }
            // (all of what each one shows, not only the part in common)
            ab / (aa.max(0.7 * a.iter().map(|v| v * v).sum::<f32>()) * bb.max(0.7 * b.iter().map(|v| v * v).sum::<f32>())).sqrt().max(1e-6)
        };
        let v: Vec<f32> = (-REACH..=REACH).map(alike).collect();
        let k = (0..v.len()).max_by(|&i, &j| v[i].total_cmp(&v[j]))?;
        let second = v.iter().enumerate().filter(|(i, _)| i.abs_diff(k) > 4).map(|(_, &v)| v).fold(0.0, f32::max);
        if k == 0 || k + 1 == v.len() || v[k] < 0.75 || second > 0.6 * v[k] {
            return None;
        }
        let d = v[k - 1] - 2.0 * v[k] + v[k + 1];
        let sub = if d < -1e-9 { (0.5 * (v[k - 1] - v[k + 1]) / d).clamp(-0.5, 0.5) } else { 0.0 };
        Some((k as isize - REACH) as f64 + sub as f64)
    }
    fn correlation(&self, a: &[Complex32], b: &[Complex32]) -> (Vec<Complex32>, f32) {
        // between a plain correlation and one of the phases alone: sharp, and
        // not at the mercy of the noise
        let mut whole = 0f32;
        let mut c: Vec<Complex32> = a
            .iter()
            .zip(b)
            .map(|(x, y)| {
                let v = x.conj() * y;
                let m = v.norm();
                if m < 1e-6 {
                    return Complex32::default();
                }
                let k = m.sqrt();
                whole += k;
                v / k
            })
            .collect();
        Self::transform(&self.back, &mut c);
        (c, whole)
    }

    /// How far (pixels) what `a` shows is in `b`, and how sure that is (0 to 1).
    fn shift(&self, a: &[Complex32], b: &[Complex32]) -> Option<([f64; 2], f32)> {
        let (c, whole) = self.correlation(a, b);
        const N: isize = PATCH as isize;
        let at = |x: isize, y: isize| c[(y.rem_euclid(N) * N + x.rem_euclid(N)) as usize].re;
        let k = (0..c.len()).max_by(|&i, &j| c[i].re.total_cmp(&c[j].re))?;
        let (px, py) = ((k % PATCH) as isize, (k / PATCH) as isize);
        let top = at(px, py);
        // another place nearly as good: a repeated pattern
        let mut second = 0f32;
        for (j, v) in c.iter().enumerate() {
            let far = |p: isize, q: isize| (p - q + N / 2).rem_euclid(N) - N / 2;
            if v.re > second && (far((j % PATCH) as isize, px).abs() > 3 || far((j / PATCH) as isize, py).abs() > 3) {
                second = v.re;
            }
        }
        if second > 0.75 * top {
            return None;
        }
        let peak = |l: f32, m: f32, r: f32| {
            let d = l - 2.0 * m + r;
            if d < -1e-9 { (0.5 * (l - r) / d).clamp(-0.5, 0.5) } else { 0.0 }
        };
        let x = px as f64 + peak(at(px - 1, py), top, at(px + 1, py)) as f64;
        let y = py as f64 + peak(at(px, py - 1), top, at(px, py + 1)) as f64;
        let wrap = |v: f64| if v > PATCH as f64 / 2.0 { v - PATCH as f64 } else { v };
        Some(([wrap(x), wrap(y)], top / whole.max(1e-6)))
    }
}

/// The same thing seen by two pictures.
#[derive(Clone, Copy)]
pub(crate) struct Obs {
    pub a: usize,
    pub b: usize,
    /// Where it is in each (original pixels).
    pub pa: [f64; 2],
    pub pb: [f64; 2],
    pub dir: V3,
    /// Disagreement at the time of the measure, original pixels.
    pub off: f64,
    /// Only a line is seen there: the disagreement is known in this direction,
    /// across it, and in no other.
    pub line: Option<V3>,
}

impl Obs {
    /// Two directions across the one looked at to count the disagreement in, and
    /// whether the second one is worth anything.
    fn axes(&self, d: V3) -> (V3, V3, f64) {
        match self.line {
            None => { let (a, b) = across(d); (a, b, 1.0) }
            Some(n) => {
                let a = rot::normalize(rot::sub(n, rot::scale(d, rot::dot(n, d))));
                (a, rot::cross(d, a), 0.0)
            }
        }
    }

    /// Part of a disagreement that counts.
    fn part(&self, gap: V3) -> f64 {
        self.line.map_or_else(|| rot::norm(gap), |n| rot::dot(gap, n).abs())
    }
}

/// Two axes across a direction.
fn across(d: V3) -> (V3, V3) {
    let up = if d[2].abs() < 0.9 { rot::UP } else { [1.0, 0.0, 0.0] };
    let r = rot::normalize(rot::cross(d, up));
    (r, rot::cross(d, r))
}

/// Compares the pictures wherever two of them show the same direction, on
/// points about `step` radians apart. `scale`: pixels of the patches per radian.
fn measure(model: &Model, grey: &[Grey], used: &[usize], step: f64, scale: f64, turn: f64, full: f64, ctx: &JobCtx) -> Vec<Obs> {
    let matcher = Matcher::new();
    let forward: Vec<V3> = model.cams.iter().map(rot::forward).collect();
    let corner: Vec<f64> = (0..model.cams.len())
        .map(|i| {
            let l = &model.lenses[model.lens[i]];
            [[0.0, 0.0], [l.w, 0.0], [0.0, l.h], [l.w, l.h]].iter().map(|c| l.unproject(*c)[2]).fold(1.0, f64::min)
        })
        .collect();
    // the part of the sphere they show: a disc around their mean direction
    let axis = rot::normalize(used.iter().fold([0.0; 3], |s, &i| rot::add(s, forward[i])));
    let edge = used
        .iter()
        .map(|&i| (rot::dot(axis, forward[i]).clamp(-1.0, 1.0).acos() + corner[i].clamp(-1.0, 1.0).acos()).min(std::f64::consts::PI).cos())
        .fold(1.0, f64::min);
    let edge = if axis.iter().all(|v| v.is_finite()) { edge } else { -1.0 };
    let (right, down) = across(axis);
    let count = ((2.0 * std::f64::consts::PI * (1.0 - edge) / (step * step)) as usize).clamp(200, 60_000);
    (0..count)
        .into_par_iter()
        .flat_map_iter(|k| {
            let mut out = Vec::new();
            if ctx.is_cancelled() {
                return out;
            }
            // evenly over the sphere (golden spiral)
            let z = 1.0 - (1.0 - edge) * (k as f64 + 0.5) / count as f64;
            let t = k as f64 * 2.399_963_229_728_653 + turn;
            let r = (1.0 - z * z).sqrt();
            let dir = rot::add(rot::scale(axis, z), rot::add(rot::scale(right, r * t.cos()), rot::scale(down, r * t.sin())));
            let mut seen: Vec<(f64, usize)> = used.iter().copied().filter_map(|i| { let c = rot::dot(dir, forward[i]); (c > corner[i] - 1e-6).then_some((-c, i)) }).collect();
            if seen.len() < 2 {
                return out;
            }
            // those that show it nearest to their centre are the ones shown
            seen.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (right, down) = across(dir);
            let half = PATCH as f64 / 2.0 - 0.5;
            let mut patches: Vec<(usize, Vec<Complex32>, Edge, Vec<f32>)> = Vec::new();
            'pictures: for (_, i) in seen {
                if patches.len() == 6 {
                    break;
                }
                // the projection is smooth: exact every 8 pixels, straight between
                const STEP: usize = 9;
                const NODES: usize = (PATCH - 1) / STEP + 1;
                let mut nodes = [[[0.0; 2]; NODES]; NODES];
                for (b, row) in nodes.iter_mut().enumerate() {
                    for (a, n) in row.iter_mut().enumerate() {
                        let (u, v) = (((a * STEP) as f64 - half) / scale, ((b * STEP) as f64 - half) / scale);
                        let Some(q) = model.project(i, rot::add(dir, rot::add(rot::scale(right, u), rot::scale(down, v)))) else { continue 'pictures };
                        *n = q;
                    }
                }
                let mut g = Vec::with_capacity(PATCH * PATCH);
                for y in 0..PATCH {
                    let (j, b) = ((y / STEP).min(NODES - 2), y as f64 / STEP as f64);
                    let b = b - j as f64;
                    for x in 0..PATCH {
                        let (m, a) = ((x / STEP).min(NODES - 2), x as f64 / STEP as f64);
                        let a = a - m as f64;
                        let mix = |c: usize| (nodes[j][m][c] * (1.0 - a) + nodes[j][m + 1][c] * a) * (1.0 - b) + (nodes[j + 1][m][c] * (1.0 - a) + nodes[j + 1][m + 1][c] * a) * b;
                        let Some(v) = grey[i].at([mix(0), mix(1)]) else { continue 'pictures };
                        g.push(v);
                    }
                }
                if let Some((s, line)) = matcher.spectrum(&g) {
                    patches.push((i, s, line, g));
                }
            }
            for x in 0..patches.len() {
                for y in x + 1..patches.len() {
                    let ((a, sa, la, ga), (b, sb, lb, gb)) = (&patches[x], &patches[y]);
                    // a clear line in one of them (it may be broken by glitter in
                    // the other): only what is across it is known
                    let main = if la.much > lb.much { la } else { lb };
                    let same = (la.across[0] * lb.across[0] + la.across[1] * lb.across[1]).abs();
                    let (d, line) = if main.much > 0.85 {
                        if same < if la.much.min(lb.much) > 0.4 { 0.97 } else { 0.0 } {
                            continue;
                        }
                        let Some(s) = matcher.across_line(ga, gb, main.across) else { continue };
                        let n = main.across.map(|v| v as f64);
                        ([s * n[0], s * n[1]], Some(rot::add(rot::scale(right, n[0]), rot::scale(down, n[1]))))
                    } else {
                        let Some((d, sure)) = matcher.shift(sa, sb) else { continue };
                        if sure < 0.22 {
                            continue;
                        }
                        (d, None)
                    };
                    if d[0].hypot(d[1]) > PATCH as f64 * 0.36 {
                        continue;
                    }
                    let to = rot::add(dir, rot::add(rot::scale(right, d[0] / scale), rot::scale(down, d[1] / scale)));
                    let (Some(pa), Some(pb)) = (model.project(*a, dir), model.project(*b, to)) else { continue };
                    out.push(Obs { a: *a, b: *b, pa, pb, dir, off: d[0].hypot(d[1]) / scale * full, line });
                }
            }
            out
        })
        .collect()
}

/// Leaves out the measures their neighbours contradict (repeated patterns,
/// things that move): between two pictures the disagreement is smooth.
fn consistent(obs: Vec<Obs>, model: &Model, full: f64) -> Vec<Obs> {
    let mut pairs: std::collections::HashMap<(usize, usize), Vec<usize>> = Default::default();
    for (k, o) in obs.iter().enumerate() {
        pairs.entry((o.a.min(o.b), o.a.max(o.b))).or_default().push(k);
    }
    // disagreement as a vector, always from the first picture to the second
    let gap: Vec<V3> = obs
        .iter()
        .map(|o| {
            let d = rot::scale(rot::sub(model.unproject(o.a, o.pa), model.unproject(o.b, o.pb)), full);
            if o.a < o.b { d } else { rot::scale(d, -1.0) }
        })
        .collect();
    let keep: Vec<bool> = (0..obs.len())
        .into_par_iter()
        .map(|k| {
            let o = &obs[k];
            let mates = &pairs[&(o.a.min(o.b), o.a.max(o.b))];
            let mut near: Vec<(f64, usize)> = mates.iter().filter(|&&j| j != k && (obs[j].line.is_none() || o.line.zip(obs[j].line).is_some_and(|(n, m)| rot::dot(n, m).abs() > 0.8))).map(|&j| (-rot::dot(o.dir, obs[j].dir), j)).collect();
            if near.len() < 3 {
                return false;
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            near.truncate(8);
            // (all in the only direction that is known, for a line)
            let gap = |j: usize| obs[k].line.map_or(gap[j], |n| rot::scale(n, rot::dot(gap[j], n)));
            let mut mid = [0.0; 3];
            for (c, m) in mid.iter_mut().enumerate() {
                let mut v: Vec<f64> = near.iter().map(|n| gap(n.1)[c]).collect();
                v.sort_by(f64::total_cmp);
                *m = v[v.len() / 2];
            }
            let mut spread: Vec<f64> = near.iter().map(|n| rot::norm(rot::sub(gap(n.1), mid))).collect();
            spread.sort_by(f64::total_cmp);
            rot::norm(rot::sub(gap(k), mid)) < (3.0 * spread[spread.len() / 2]).clamp(2.5, 14.0)
        })
        .collect();
    obs.into_iter().zip(keep).filter(|o| o.1).map(|o| o.0).collect()
}

fn quantiles(obs: &[Obs]) -> (f64, f64) {
    let mut v: Vec<f64> = obs.iter().map(|o| o.off).collect();
    if v.is_empty() {
        return (0.0, 0.0);
    }
    v.sort_by(f64::total_cmp);
    (v[v.len() / 2], v[v.len() * 9 / 10])
}

// ---------------------------------------------------------------------------
// lens, sensor and orientations

/// Numbers fitted for each lens, and how far each may go without strong reasons.
const LENS: usize = 6;
fn lens_slack(l: &Lens, guessed: bool) -> [f64; LENS] {
    if guessed {
        // from a few matches: the angle, and the main distortion
        [0.2 * l.p[0], 0.005, 0.05, 0.005, 1e-4 * l.w, 1e-4 * l.h]
    } else {
        [0.04 * l.p[0], 0.06, 0.12, 0.12, 0.01 * l.w, 0.01 * l.h]
    }
}

/// Fits everything but the meshes to the measures (Levenberg–Marquardt, robust).
pub(crate) fn fit(model: &mut Model, obs: &[Obs], used: &[usize], with_lens: bool, with_readout: bool, guessed: bool, full: f64) {
    let (nl, nc) = (model.lenses.len(), used.len());
    let n = nl * LENS + 1 + 3 * nc;
    let slot: Vec<Option<usize>> = (0..model.cams.len()).map(|i| used.iter().position(|&u| u == i)).collect();
    let start = model.clone();
    // small moves, in units that make them comparable (about a pixel each)
    let unit = |m: &Model, k: usize| -> f64 {
        if k < nl * LENS {
            let l = &m.lenses[k / LENS];
            [0.01, 1e-3, 1e-3, 1e-3, 0.5, 0.5][k % LENS] * if k % LENS == 0 { l.p[0] / 60.0 } else { 1.0 }
        } else if k == nl * LENS {
            5e-4
        } else {
            1.0 / full
        }
    };
    let moved = |m: &Model, i: usize, k: usize, by: f64| -> Model {
        let mut o = Model { lenses: m.lenses.clone(), lens: m.lens.clone(), cams: vec![], speed: vec![], sideways: m.sideways, readout: m.readout, mesh: vec![] };
        let _ = i;
        if k < nl * LENS {
            o.lenses[k / LENS].p[k % LENS] += by;
        } else if k == nl * LENS {
            o.readout += by;
        }
        o
    };
    // direction of a position under changed lens or readout, camera `i`
    let ray = |base: &Model, m: &Model, i: usize, q: [f64; 2]| -> V3 {
        let mut v = m.lenses[m.lens[i]].unproject(q);
        if m.readout != 0.0 {
            v = base.later(i, v, -m.when(i, q));
        }
        rot::normalize(rot::apply(&rot::transpose(&base.cams[i]), v))
    };
    let error = |m: &Model, o: &Obs| -> f64 { full * o.part(rot::sub(m.unproject(o.a, o.pa), m.unproject(o.b, o.pb))) };
    let cost = |m: &Model, s: f64| -> f64 {
        let data: f64 = obs.par_iter().map(|o| (1.0 + (error(m, o) / s).powi(2)).ln() * s * s).sum();
        data + prior(m, &start, with_readout, guessed)
    };
    let mut damping = 1e-3;
    let mut errors: Vec<f64> = obs.par_iter().map(|o| error(model, o)).collect();
    // measures far from the others are listened to at first, less and less then:
    // a picture out of place comes back, a wrong measure is forgotten
    let mut wide = f64::INFINITY;
    for round in 0..18 {
        let mut e = errors.clone();
        e.sort_by(f64::total_cmp);
        let usual = (1.5 * e[e.len() / 2]).max(1.0);
        wide = (0.55 * wide).min(0.7 * e[(e.len() - 1) * 199 / 200]);
        let s = usual.max(wide);
        // the changed models, once for all the measures
        let shared: Vec<(usize, Model, f64)> = (0..nl * LENS + 1)
            .filter(|&k| if k == nl * LENS { with_readout } else { with_lens })
            .map(|k| (k, moved(model, 0, k, unit(model, k)), unit(model, k)))
            .collect();
        let zero = || (vec![0f64; n * n], vec![0f64; n]);
        let (mut h, mut g) = obs
            .par_chunks(400)
            .fold(zero, |(mut h, mut g), part| {
                for o in part {
                    let (da, db) = (model.unproject(o.a, o.pa), model.unproject(o.b, o.pb));
                    let (e1, e2, k2) = o.axes(rot::normalize(rot::add(da, db)));
                    let on = |v: V3| [full * rot::dot(v, e1), full * k2 * rot::dot(v, e2)];
                    let r = on(rot::sub(da, db));
                    let w = 1.0 / (1.0 + (r[0] * r[0] + r[1] * r[1]) / (s * s));
                    let mut j: Vec<(usize, [f64; 2])> = Vec::with_capacity(20);
                    for (k, m, u) in &shared {
                        if *k < nl * LENS && model.lens[o.a] != k / LENS && model.lens[o.b] != k / LENS {
                            continue;
                        }
                        let q = on(rot::sub(rot::sub(ray(model, m, o.a, o.pa), da), rot::sub(ray(model, m, o.b, o.pb), db)));
                        j.push((*k, [q[0] / u, q[1] / u]));
                    }
                    for (i, d, sign) in [(o.a, da, 1.0), (o.b, db, -1.0)] {
                        let Some(c) = slot[i] else { continue };
                        for axis in 0..3 {
                            // turning the world by a little about each axis
                            let mut t = [0.0; 3];
                            t[axis] = 1.0;
                            let q = on(rot::cross(t, d));
                            j.push((nl * LENS + 1 + 3 * c + axis, [sign * q[0], sign * q[1]]));
                        }
                    }
                    for (x, (kx, jx)) in j.iter().enumerate() {
                        g[*kx] -= w * (jx[0] * r[0] + jx[1] * r[1]);
                        for (ky, jy) in &j[x..] {
                            let v = w * (jx[0] * jy[0] + jx[1] * jy[1]);
                            h[kx * n + ky] += v;
                            if kx != ky {
                                h[ky * n + kx] += v;
                            }
                        }
                    }
                }
                (h, g)
            })
            .reduce(zero, |(mut h, mut g), (h2, g2)| {
                h.iter_mut().zip(h2).for_each(|(a, b)| *a += b);
                g.iter_mut().zip(g2).for_each(|(a, b)| *a += b);
                (h, g)
            });
        // what is known beforehand
        for k in 0..n {
            let (weight, off) = if k < nl * LENS {
                let sl = lens_slack(&start.lenses[k / LENS], guessed)[k % LENS];
                let w = LENS_WEIGHT / (sl * sl);
                (w, model.lenses[k / LENS].p[k % LENS] - start.lenses[k / LENS].p[k % LENS])
            } else if k == nl * LENS {
                (LENS_WEIGHT / (0.03 * 0.03), model.readout)
            } else {
                // the first picture stays; the others are only held for want of measures
                (if k < nl * LENS + 4 { full * full * 10.0 } else { full * full * 1e-6 }, 0.0)
            };
            h[k * n + k] += weight;
            g[k] -= weight * off;
        }
        let was = cost(model, s);
        let mut better = false;
        for _ in 0..6 {
            let mut a = h.clone();
            for k in 0..n {
                a[k * n + k] *= 1.0 + damping;
                a[k * n + k] += 1e-12;
            }
            let Some(x) = cholesky(&mut a, &g, n) else {
                damping *= 10.0;
                continue;
            };
            let mut next = model.clone();
            for l in 0..nl {
                for k in 0..LENS {
                    if with_lens {
                        next.lenses[l].p[k] += x[l * LENS + k];
                    }
                }
            }
            if with_readout {
                next.readout = (next.readout + x[nl * LENS]).clamp(-0.04, 0.04);
            }
            for (c, &i) in used.iter().enumerate() {
                let t = &x[nl * LENS + 1 + 3 * c..];
                // the world turns by t for this camera
                next.cams[i] = rot::orthonormalize(&rot::mul(&next.cams[i], &rot::exp([-t[0], -t[1], -t[2]])));
            }
            if next.lenses.iter().all(sane) && cost(&next, s) < was {
                *model = next;
                damping = (damping * 0.2).max(1e-9);
                better = true;
                break;
            }
            damping *= 8.0;
        }
        let after: Vec<f64> = obs.par_iter().map(|o| error(model, o)).collect();
        let change = after.iter().zip(&errors).map(|(a, b)| (a - b).abs()).sum::<f64>() / after.len().max(1) as f64;
        errors = after;
        if s > usual {
            continue;
        }
        if !better || (round > 2 && change < 0.004) {
            break;
        }
    }
}

/// How many measures the usual values are worth.
pub(crate) const LENS_WEIGHT: f64 = 25.0;

fn prior(m: &Model, start: &Model, with_readout: bool, guessed: bool) -> f64 {
    let mut c = 0.0;
    for (l, s) in m.lenses.iter().zip(&start.lenses) {
        for (k, sl) in lens_slack(s, guessed).iter().enumerate() {
            c += LENS_WEIGHT * ((l.p[k] - s.p[k]) / sl).powi(2);
        }
    }
    if with_readout {
        c += LENS_WEIGHT * (m.readout / 0.03).powi(2);
    }
    c
}

/// A lens whose picture does not fold over itself.
pub(crate) fn sane(l: &Lens) -> bool {
    let [v, a, b, c, d, e] = l.p;
    let far = l.w.hypot(l.h) / l.w.min(l.h) * 1.05;
    v > 1.0
        && v < if l.fisheye { 260.0 } else { 160.0 }
        && d.abs() < 0.1 * l.w
        && e.abs() < 0.1 * l.h
        && (0..=20).all(|k| {
            let r = far * k as f64 / 20.0;
            (((4.0 * a * r + 3.0 * b) * r + 2.0 * c) * r + 1.0 - a - b - c) > 0.35
        })
}

/// Solves `a x = b`, `a` symmetric positive (destroyed).
fn cholesky(a: &mut [f64], b: &[f64], n: usize) -> Option<Vec<f64>> {
    for j in 0..n {
        for k in 0..j {
            let f = a[j * n + k];
            if f != 0.0 {
                for i in j..n {
                    a[i * n + j] -= a[i * n + k] * f;
                }
            }
        }
        let d = a[j * n + j];
        if !(d > 0.0) {
            return None;
        }
        let d = d.sqrt();
        for i in j..n {
            a[i * n + j] /= d;
        }
    }
    let mut x = b.to_vec();
    for i in 0..n {
        for k in 0..i {
            x[i] -= a[i * n + k] * x[k];
        }
        x[i] /= a[i * n + i];
    }
    for i in (0..n).rev() {
        for k in i + 1..n {
            x[i] -= a[k * n + i] * x[k];
        }
        x[i] /= a[i * n + i];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

// ---------------------------------------------------------------------------
// elastic correction

/// Finds the smoothest displacements that make the pictures agree. They share
/// the effort: each moves about half of the way.
fn elastic(model: &mut Model, obs: &[Obs], full: f64) {
    let mut first = vec![0usize; model.mesh.len() + 1];
    for (i, m) in model.mesh.iter().enumerate() {
        first[i + 1] = first[i] + m.d.len();
    }
    let n = first[model.mesh.len()];
    // each measure: two equations on the four nodes around it in both pictures
    struct Row {
        a: [(usize, f64); 4],
        b: [(usize, f64); 4],
        ja: [[f64; 2]; 2],
        jb: [[f64; 2]; 2],
        r: [f64; 2],
        w: f64,
    }
    let mut rows: Vec<Row> = obs
        .par_iter()
        .map(|o| {
            let (da, db) = (model.unproject(o.a, o.pa), model.unproject(o.b, o.pb));
            let (e1, e2, k2) = o.axes(rot::normalize(rot::add(da, db)));
            let on = |v: V3| [full * rot::dot(v, e1), full * k2 * rot::dot(v, e2)];
            let slope = |i: usize, p: [f64; 2]| {
                let x = on(rot::sub(model.unproject(i, [p[0] + 0.5, p[1]]), model.unproject(i, [p[0] - 0.5, p[1]])));
                let y = on(rot::sub(model.unproject(i, [p[0], p[1] + 0.5]), model.unproject(i, [p[0], p[1] - 0.5])));
                [[x[0], y[0]], [x[1], y[1]]]
            };
            let place = |i: usize, p: [f64; 2]| model.mesh[i].around(p).map(|(k, w)| (first[i] + k, w));
            Row { a: place(o.a, o.pa), b: place(o.b, o.pb), ja: slope(o.a, o.pa), jb: slope(o.b, o.pb), r: on(rot::sub(da, db)), w: 1.0 }
        })
        .collect();
    let shape: Vec<(usize, usize, usize)> = model.mesh.iter().enumerate().map(|(i, m)| (first[i], m.nx, m.ny)).collect();
    let mut x = vec![[0f64; 2]; n];
    let left = |row: &Row, x: &[[f64; 2]]| -> [f64; 2] {
        // r − Ja·δa + Jb·δb
        let mix = |p: &[(usize, f64); 4]| p.iter().fold([0.0; 2], |s, (k, w)| [s[0] + w * x[*k][0], s[1] + w * x[*k][1]]);
        let (u, v) = (mix(&row.a), mix(&row.b));
        [0, 1].map(|c| row.r[c] - row.ja[c][0] * u[0] - row.ja[c][1] * u[1] + row.jb[c][0] * v[0] + row.jb[c][1] * v[1])
    };
    // smoothness: bends cost most, slopes a little, being anywhere but at rest a trifle
    const BEND: f64 = 1.2;
    const SLOPE: f64 = 0.12;
    const REST: f64 = 0.004;
    let stiff = |x: &[[f64; 2]], out: &mut [[f64; 2]]| {
        for (k, v) in x.iter().enumerate() {
            out[k][0] += REST * v[0];
            out[k][1] += REST * v[1];
        }
        for &(o, nx, ny) in &shape {
            let mut line = |k: usize, by: usize| {
                for c in 0..2 {
                    let d = SLOPE * (x[k + by][c] - x[k][c]);
                    out[k + by][c] += d;
                    out[k][c] -= d;
                }
            };
            for y in 0..ny {
                for i in 0..nx {
                    let k = o + y * nx + i;
                    if i + 1 < nx {
                        line(k, 1);
                    }
                    if y + 1 < ny {
                        line(k, nx);
                    }
                }
            }
            let mut bend = |k: usize, by: usize| {
                for c in 0..2 {
                    let d = BEND * (x[k][c] - 2.0 * x[k + by][c] + x[k + 2 * by][c]);
                    out[k][c] += d;
                    out[k + by][c] -= 2.0 * d;
                    out[k + 2 * by][c] += d;
                }
            };
            for y in 0..ny {
                for i in 0..nx {
                    let k = o + y * nx + i;
                    if i + 2 < nx {
                        bend(k, 1);
                    }
                    if y + 2 < ny {
                        bend(k, nx);
                    }
                }
            }
        }
    };
    // (always cut the same way: the same pictures give the same result)
    let part = rows.len().div_ceil(8).max(2000);
    let back = |rows: &[Row], e: &(dyn Fn(&Row) -> [f64; 2] + Sync), out: &mut [[f64; 2]]| {
        let sums: Vec<Vec<[f64; 2]>> = rows
            .par_chunks(part)
            .map(|rows| {
                let mut out = vec![[0f64; 2]; n];
                for row in rows {
                    let v = e(row);
                    for (p, j, sign) in [(&row.a, &row.ja, row.w), (&row.b, &row.jb, -row.w)] {
                        let g = [j[0][0] * v[0] + j[1][0] * v[1], j[0][1] * v[0] + j[1][1] * v[1]];
                        for (k, w) in p {
                            out[*k][0] += sign * w * g[0];
                            out[*k][1] += sign * w * g[1];
                        }
                    }
                }
                out
            })
            .collect();
        for s in sums {
            out.iter_mut().zip(s).for_each(|(a, b)| *a = [a[0] + b[0], a[1] + b[1]]);
        }
    };
    let dot = |a: &[[f64; 2]], b: &[[f64; 2]]| a.iter().zip(b).map(|(p, q)| p[0] * q[0] + p[1] * q[1]).sum::<f64>();
    for _ in 0..5 {
        // conjugate gradient
        let mut r = vec![[0f64; 2]; n];
        back(&rows, &|row| left(row, &x), &mut r);
        let mut s = vec![[0f64; 2]; n];
        stiff(&x, &mut s);
        r.iter_mut().zip(&s).for_each(|(a, b)| *a = [a[0] - b[0], a[1] - b[1]]);
        // each node on the scale of what holds it
        let mut hold = vec![REST + 4.0 * SLOPE + 12.0 * BEND; n];
        for row in &rows {
            for (p, j) in [(&row.a, &row.ja), (&row.b, &row.jb)] {
                let size = 0.5 * (j[0][0].powi(2) + j[0][1].powi(2) + j[1][0].powi(2) + j[1][1].powi(2));
                for (k, w) in p {
                    hold[*k] += row.w * w * w * size;
                }
            }
        }
        let ease = |r: &[[f64; 2]]| -> Vec<[f64; 2]> { r.iter().zip(&hold).map(|(v, h)| [v[0] / h, v[1] / h]).collect() };
        let mut p = ease(&r);
        let mut rr = dot(&r, &p);
        let stop = rr * 1e-7 + 1e-12;
        for _ in 0..400 {
            if rr < stop {
                break;
            }
            let mut q = vec![[0f64; 2]; n];
            let zero = |row: &Row| {
                let l = left(row, &p);
                [row.r[0] - l[0], row.r[1] - l[1]]
            };
            back(&rows, &zero, &mut q);
            stiff(&p, &mut q);
            let a = rr / dot(&p, &q).max(1e-30);
            for k in 0..n {
                for c in 0..2 {
                    x[k][c] += a * p[k][c];
                    r[k][c] -= a * q[k][c];
                }
            }
            let z = ease(&r);
            let next = dot(&r, &z);
            let b = next / rr;
            rr = next;
            for k in 0..n {
                p[k] = [z[k][0] + b * p[k][0], z[k][1] + b * p[k][1]];
            }
        }
        // measures that do not fit a smooth correction count less
        let mut e: Vec<f64> = rows.iter().map(|w| { let l = left(w, &x); l[0].hypot(l[1]) }).collect();
        let errors = e.clone();
        e.sort_by(f64::total_cmp);
        let s = (2.0 * e.get(e.len() / 2).copied().unwrap_or(1.0)).max(1.0);
        for (row, e) in rows.iter_mut().zip(errors) {
            row.w = 1.0 / (1.0 + (e / s).powi(2));
        }
    }
    for (i, m) in model.mesh.iter_mut().enumerate() {
        m.d.copy_from_slice(&x[first[i]..first[i + 1]]);
    }
}

// ---------------------------------------------------------------------------
// resampling

/// Where each point of the straightened picture is taken from, every `STEP`
/// pixels, as a displacement.
struct Field {
    nx: usize,
    ny: usize,
    d: Vec<[f32; 2]>,
}

const STEP: usize = 16;

impl Field {
    /// `l`: the lens the straightened picture will seem to have been taken with.
    fn of(model: &Model, i: usize, l: &Lens) -> Field {
        let (nx, ny) = (l.w as usize / STEP + 2, l.h as usize / STEP + 2);
        let d = (0..nx * ny)
            .into_par_iter()
            .map(|k| {
                let p = [(k % nx * STEP) as f64, (k / nx * STEP) as f64];
                let q = model.from_camera(i, l.unproject(p)).unwrap_or(p);
                let m = model.mesh[i].at(q);
                [(q[0] + m[0] - p[0]) as f32, (q[1] + m[1] - p[1]) as f32]
            })
            .collect();
        Field { nx, ny, d }
    }

    fn largest(&self) -> f32 {
        self.d.iter().map(|d| d[0].hypot(d[1])).fold(0.0, f32::max)
    }

    /// What would come from outside of the original (`w`×`h`), as polygons along
    /// the sides of the straightened picture (`ow`×`oh`): left out of the panorama.
    fn outside(&self, (w, h): (usize, usize), (ow, oh): (usize, usize)) -> Vec<Vec<[f32; 2]>> {
        let mut out = Vec::new();
        for side in 0..4 {
            // along the side, how deep it is missing: where the position in the
            // original comes back inside
            let (axis, n, m) = if side < 2 { (0, self.ny, self.nx) } else { (1, self.nx, self.ny) };
            let (size, whole) = if axis == 0 { (w as f32, ow as f32) } else { (h as f32, oh as f32) };
            let end = if axis == 0 { oh } else { ow } as f32;
            let missing = |k: usize| -> f32 {
                // distance to the side of the original, positive outside, from
                // the side of the picture inwards
                let at = |j: usize| -> (f32, f32) {
                    let o = if axis == 0 { k * self.nx + j } else { j * self.nx + k };
                    let p = (j * STEP) as f32;
                    let q = p + self.d[o][axis];
                    if side % 2 == 0 { (p, -q) } else { (whole - p, q - size) }
                };
                let steps: Vec<(f32, f32)> = if side % 2 == 0 { (0..m).map(at).collect() } else { (0..m).rev().map(at).collect() };
                let mut deep = 0f32;
                for v in steps.windows(2) {
                    let ((p0, o0), (p1, o1)) = (v[0], v[1]);
                    if o0 <= 0.0 && p0 >= 0.0 {
                        break;
                    }
                    deep = if o1 > 0.0 { p1 } else { p0 + (p1 - p0) * o0.max(0.0) / (o0.max(0.0) - o1).max(1e-6) };
                }
                deep.max(0.0)
            };
            let deep: Vec<f32> = (0..n).map(missing).collect();
            if deep.iter().all(|&v| v < 0.4) {
                continue;
            }
            let place = |along: f32, v: f32| match side {
                0 => [v, along],
                1 => [whole - v, along],
                2 => [along, v],
                _ => [along, whole - v],
            };
            let mut p = vec![place(-4.0, -4.0)];
            for (k, &v) in deep.iter().enumerate() {
                let along = ((k * STEP) as f32).min(end + 4.0);
                p.push(place(if k == 0 { -4.0 } else { along }, if v > 0.0 { v + 0.5 } else { -1.0 }));
            }
            p.push(place(end + 4.0, -4.0));
            out.push(p);
        }
        out
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 2] {
        let (i, j) = (x / STEP, y / STEP);
        let (a, b) = (((x % STEP) as f32 + 0.5) / STEP as f32, ((y % STEP) as f32 + 0.5) / STEP as f32);
        let k = j * self.nx + i;
        debug_assert!(j + 1 < self.ny);
        let (p, q, r, s) = (self.d[k], self.d[k + 1], self.d[k + self.nx], self.d[k + self.nx + 1]);
        [0, 1].map(|c| (p[c] * (1.0 - a) + q[c] * a) * (1.0 - b) + (r[c] * (1.0 - a) + s[c] * a) * b)
    }
}

/// Lanczos weights (3 lobes) for 256 positions between two pixels.
fn lanczos() -> Vec<[f32; 6]> {
    let sinc = |x: f64| if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
    (0..=256)
        .map(|k| {
            let t = k as f64 / 256.0;
            let mut w = [0f64; 6];
            for (i, v) in w.iter_mut().enumerate() {
                let x = i as f64 - 2.0 - t;
                *v = if x.abs() < 3.0 { sinc(x) * sinc(x / 3.0) } else { 0.0 };
            }
            let s: f64 = w.iter().sum();
            w.map(|v| (v / s) as f32)
        })
        .collect()
}

/// `src` (3 values for each pixel) taken along `field`.
fn resample<T: Copy + Send + Sync + Default>(src: &[T], (w, h): (usize, usize), (ow, oh): (usize, usize), field: &Field, get: impl Fn(T) -> f32 + Sync, put: impl Fn(f32) -> T + Sync) -> Vec<T> {
    let table = lanczos();
    let mut out = vec![T::default(); ow * oh * 3];
    out.par_chunks_mut(ow * 3).enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(3).enumerate() {
            let d = field.at(x, y);
            let (u, v) = (x as f32 + d[0], y as f32 + d[1]);
            let (i, j) = (u.floor(), v.floor());
            let (wx, wy) = (&table[((u - i) * 256.0 + 0.5) as usize], &table[((v - j) * 256.0 + 0.5) as usize]);
            let (i, j) = (i as isize - 2, j as isize - 2);
            let inside = i >= 0 && j >= 0 && i + 6 <= w as isize && j + 6 <= h as isize;
            let mut s = [0f32; 3];
            for (b, wb) in wy.iter().enumerate() {
                let line = (j + b as isize).clamp(0, h as isize - 1) as usize * w;
                let mut t = [0f32; 3];
                if inside {
                    let k = (line + i as usize) * 3;
                    for (p, wa) in src[k..k + 18].chunks_exact(3).zip(wx) {
                        for c in 0..3 {
                            t[c] += wa * get(p[c]);
                        }
                    }
                } else {
                    for (a, wa) in wx.iter().enumerate() {
                        let k = (line + (i + a as isize).clamp(0, w as isize - 1) as usize) * 3;
                        for c in 0..3 {
                            t[c] += wa * get(src[k + c]);
                        }
                    }
                }
                for c in 0..3 {
                    s[c] += wb * t[c];
                }
            }
            for c in 0..3 {
                o[c] = put(s[c]);
            }
        }
    });
    out
}

/// Writes the straightened copy of a picture; nothing lost but what JPEG at its
/// best loses, and nothing at all for the other formats.
fn straighten(from: &Path, to: &Path, field: &Field, (ow, oh): (u32, u32)) -> Result<PathBuf> {
    use image::codecs::{jpeg::JpegEncoder, tiff::TiffEncoder};
    use image::{ImageDecoder, ImageEncoder};
    let mut decoder = image::ImageReader::open(from)?.with_guessed_format()?.into_decoder()?;
    let icc = decoder.icc_profile().ok().flatten();
    // (the focal length, should the picture be assembled again)
    let exif = decoder.exif_metadata().ok().flatten();
    let img = image::DynamicImage::from_decoder(decoder).with_context(|| format!("lecture de {}", from.display()))?;
    let (w, h) = img.dimensions();
    let deep = matches!(img.color(), image::ColorType::Rgb16 | image::ColorType::Rgba16 | image::ColorType::L16 | image::ColorType::La16);
    let to = to.with_extension(if deep { "tif" } else { "jpg" });
    let mut file = std::io::BufWriter::new(std::fs::File::create(&to)?);
    if deep {
        let px = resample(img.to_rgb16().as_raw(), (w as usize, h as usize), (ow as usize, oh as usize), field, |v: u16| v as f32, |v| v.round().clamp(0.0, 65535.0) as u16);
        let bytes: Vec<u8> = px.iter().flat_map(|v| v.to_ne_bytes()).collect();
        TiffEncoder::new(file).write_image(&bytes, ow, oh, image::ExtendedColorType::Rgb16)?;
    } else {
        let px = resample(img.to_rgb8().as_raw(), (w as usize, h as usize), (ow as usize, oh as usize), field, |v: u8| v as f32, |v| v.round().clamp(0.0, 255.0) as u8);
        let mut e = JpegEncoder::new_with_quality(&mut file, 98);
        if let Some(icc) = icc {
            let _ = e.set_icc_profile(icc);
        }
        if let Some(exif) = exif {
            let _ = e.set_exif_metadata(exif);
        }
        e.write_image(&px, ow, oh, image::ExtendedColorType::Rgb8)?;
    }
    Ok(to)
}

// ---------------------------------------------------------------------------

/// Longest side of the grey pictures that are compared.
const LOOK: u32 = 2400;

fn grey(path: &Path) -> Result<(Grey, bool)> {
    let img = image::open(path).with_context(|| format!("lecture de {}", path.display()))?;
    let (w, h) = img.dimensions();
    // see-through parts would need their own treatment: such pictures are left as they are
    let see_through = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p[3] < 255);
    let mut g = Grey { w: w as usize, h: h as usize, s: 1.0, px: img.into_luma8().into_raw() };
    while g.w.max(g.h) as u32 > LOOK {
        g = g.half();
    }
    Ok((g, see_through))
}

/// Lenses of a project, which one took each picture, and the orientations.
pub(crate) fn read(pto: &Pto) -> Option<(Vec<Lens>, Vec<usize>, Vec<M3>)> {
    let mut lenses: Vec<Lens> = Vec::new();
    let mut owner: Vec<(usize, u32, u32)> = Vec::new();
    let (mut lens, mut cams) = (vec![], vec![]);
    for i in 0..pto.image_count() {
        let get = |k: &str| pto.image_f64(i, k);
        let ((w, h), v) = (pto.image_size(i)?, get("v")?);
        let kind = pto.images()[i].get("f").unwrap_or("0").to_string();
        if !matches!(kind.as_str(), "0" | "2" | "3") {
            return None;
        }
        // (a cropped picture among the others is given a lens of its own)
        let key = (pto.images()[i].link("v").unwrap_or(i), w as u32, h as u32);
        let k = owner.iter().position(|&o| o == key).unwrap_or_else(|| {
            owner.push(key);
            lenses.push(Lens { fisheye: kind != "0", w: w as f64, h: h as f64, p: [v, get("a").unwrap_or(0.0), get("b").unwrap_or(0.0), get("c").unwrap_or(0.0), get("d").unwrap_or(0.0), get("e").unwrap_or(0.0)] });
            lenses.len() - 1
        });
        lens.push(k);
        cams.push(rot::from_hugin(get("y").unwrap_or(0.0), get("p").unwrap_or(0.0), get("r").unwrap_or(0.0)));
    }
    Some((lenses, lens, cams))
}

/// Writes back in the project what [`read`] took from it.
pub(crate) fn write(pto: &mut Pto, model: &Model) {
    let from: Vec<Option<usize>> = pto.images().iter().map(|p| p.link("v")).collect();
    for (i, img) in pto.images_mut().into_iter().enumerate() {
        let (y, p, r) = rot::to_hugin(&model.cams[i]);
        for (k, v) in [("y", y), ("p", p), ("r", r)] {
            img.set_f64(k, v);
        }
        // the lens stays shared by reference where it is the same
        let shared = from[i].is_some_and(|o| model.lens[o] == model.lens[i]);
        for (k, v) in ["v", "a", "b", "c", "d", "e"].iter().zip(model.lenses[model.lens[i]].p) {
            if !shared || img.link(k).is_none() {
                img.set_f64(k, v);
            }
        }
    }
}

/// Makes the pictures `used` of the project `pto` agree. Sets their lens and
/// orientation; pictures that had to be straightened are written in `dir`, and
/// their new path is returned at their place.
pub fn refine(pto: &mut Pto, images: &[PathBuf], used: &[usize], turning: Option<&Turning>, dir: &Path, ctx: &JobCtx) -> Result<(Report, Vec<Option<PathBuf>>)> {
    const LABEL: &str = "Accord des images entre elles…";
    let n = pto.image_count();
    let mut report = Report::default();
    let none = vec![None; n];
    if n != images.len() || used.len() < 2 {
        return Ok((report, none));
    }
    ctx.report("align", LABEL, 0.0);
    let began = std::time::Instant::now();
    let tell = |what: &str, n: usize| {
        if std::env::var_os("PANOCRAFT_VERBOSE").is_some() {
            eprintln!("  accord : {what} ({n}) à {:.1} s", began.elapsed().as_secs_f32());
        }
    };
    // --- the project as a model
    let Some((lenses, lens, cams)) = read(pto) else { return Ok((report, none)) };
    let mesh = lens.iter().map(|&k| Mesh::new(lenses[k].w, lenses[k].h)).collect();
    let speed = turning.filter(|t| t.speed.len() == n).map(|t| t.speed.clone()).unwrap_or_else(|| vec![[0.0; 3]; n]);
    let turns = speed.iter().any(|s| rot::norm(*s) > 0.03);
    let mut model = Model { lenses, lens, cams, speed, sideways: turning.is_some_and(|t| t.sideways), readout: 0.0, mesh };
    // a lens badly known (one cropped picture, few matches) can come out with
    // its centre outside of the picture: start again from a plain one
    let hugin = model.clone();
    model.tame();
    let tamed = model.lenses != hugin.lenses;
    if !model.lenses.iter().all(sane) {
        return Ok((report, none));
    }

    // --- the pictures, in grey
    let done = std::sync::atomic::AtomicUsize::new(0);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(crate::merge::threads(images, 8.0)).build()?;
    let looked: Vec<(Grey, bool)> = pool.install(|| {
        images
            .par_iter()
            .map(|p| {
                ctx.check()?;
                let g = grey(p)?;
                ctx.sub(0.0, 0.2).count("align", LABEL, done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1, n, "images");
                Ok(g)
            })
            .collect::<Result<_>>()
    })?;
    let used: Vec<usize> = used.iter().copied().filter(|&i| i < n && !looked[i].1).collect();
    for i in (0..n).filter(|&i| looked[i].1) {
        // left as it is, with its lens
        model.lenses.push(model.lenses[model.lens[i]]);
        model.lens[i] = model.lenses.len() - 1;
    }
    let fine: Vec<Grey> = looked.into_iter().map(|g| g.0).collect();
    let coarse: Vec<Grey> = fine.iter().map(Grey::half).collect();
    // pixels per radian: of the original pictures, of the reduced ones
    let full = used.iter().map(|&i| model.lenses[model.lens[i]].focal()).fold(0.0, f64::max);
    let scale = used.iter().map(|&i| model.lenses[model.lens[i]].focal() * fine[i].s).fold(0.0, f64::max);
    // small pictures: points closer together, or there would be too few
    let side = used.iter().map(|&i| fine[i].w.max(fine[i].h)).max().unwrap_or(0);
    let step = |s: f64| 0.8 * PATCH as f64 / s * (side as f64 / 1200.0).clamp(0.45, 1.0);
    let (rough, rough_scale) = if side >= 1200 { (&coarse, scale / 2.0) } else { (&fine, scale) };

    // --- pictures far from their place (a sea that nothing links to the rest,
    // a drone's compass): from afar first
    let hugin = if tamed { hugin } else { model.clone() };
    {
        let far: Vec<Grey> = rough.iter().map(Grey::half).collect();
        let (s, dense) = (rough_scale / 2.0, 0.45);
        let look = |m: &Model| consistent(measure(m, &far, &used, step(s) * dense, s, 0.0, full, ctx), m, full);
        let seen = look(&model);
        ctx.check()?;
        if seen.len() >= 8 * used.len().max(4) && quantiles(&seen).1 > 4.0 / s * full {
            let mut moved = model.clone();
            fit(&mut moved, &seen, &used, false, false, false, full);
            let after = quantiles(&look(&moved));
            tell("vues de loin", seen.len());
            if after.1 < quantiles(&seen).1 {
                model = moved;
            }
        }
    }

    // (to follow one picture: how far it is from each of the others)
    let follow = |what: &str, set: &[Obs]| {
        let Some(i) = std::env::var("PANOCRAFT_IMAGE").ok().and_then(|v| v.parse::<usize>().ok()) else { return };
        let mut by: std::collections::BTreeMap<usize, Vec<f64>> = Default::default();
        set.iter().filter(|o| o.a == i || o.b == i).for_each(|o| by.entry(o.a + o.b - i).or_default().push(o.off));
        let text: Vec<String> = by.into_iter().map(|(k, mut v)| { v.sort_by(f64::total_cmp); format!("{k}: {} à {:.1}/{:.1}", v.len(), v[v.len() / 2], v[v.len() - 1]) }).collect();
        eprintln!("  {i} {what} : {}", text.join(", "));
    };
    'agree: {
        // --- lens, sensor, orientations
        let first = consistent(measure(&model, rough, &used, step(rough_scale) * 0.7, rough_scale, 0.0, full, ctx), &model, full);
        ctx.check()?;
        // too little in common to conclude anything
        if first.len() < 12 * used.len().max(4) {
            break 'agree;
        }
        report.before = quantiles(&first);
        if hugin.lenses.iter().all(sane) {
            report.before = quantiles(&consistent(measure(&hugin, rough, &used, step(rough_scale) * 0.7, rough_scale, 0.0, full, ctx), &hugin, full));
        }
        tell("premières mesures", first.len());
        follow("d'abord", &first);
        let original = model.clone();
        ctx.report("align", LABEL, 0.3);
        fit(&mut model, &first, &used, false, false, false, full);
        fit(&mut model, &first, &used, true, turns, false, full);
        let second = consistent(measure(&model, &fine, &used, step(scale), scale, 1.0, full, ctx), &model, full);
        ctx.check()?;
        ctx.report("align", LABEL, 0.45);
        tell("deuxièmes mesures", second.len());
        if second.len() >= 12 * used.len().max(4) {
            fit(&mut model, &second, &used, true, turns, false, full);
        }
        let mut last = consistent(measure(&model, &fine, &used, step(scale), scale, 2.0, full, ctx), &model, full);
        ctx.check()?;
        report.fitted = quantiles(&last);
        tell("troisièmes mesures", last.len());
        follow("ajusté", &last);
        // the measures are not the same ones: a fit that is no better is not kept
        if report.fitted.0 > report.before.0 * 0.98 && report.fitted.1 > report.before.1 * 0.98 {
            if hugin.lenses.iter().all(sane) {
                model = hugin;
                last = consistent(measure(&model, &fine, &used, step(scale), scale, 2.0, full, ctx), &model, full);
            } else {
                model = original;
                last = first;
            }
        }
        report.readout_ms = model.readout * 1000.0;

        // --- what no lens and no orientation explains
        ctx.report("align", LABEL, 0.55);
        {
            // pairs only seen agreeing from further away
            let mut close: std::collections::HashMap<(usize, usize), usize> = Default::default();
            last.iter().for_each(|o| *close.entry((o.a.min(o.b), o.a.max(o.b))).or_default() += 1);
            let wide = consistent(measure(&model, rough, &used, step(rough_scale) * 0.7, rough_scale, 0.5, full, ctx), &model, full);
            follow("de loin", &wide);
            last.extend(wide.into_iter().filter(|o| close.get(&(o.a.min(o.b), o.a.max(o.b))).copied().unwrap_or(0) < 5));
            ctx.check()?;
        }
        let mut turn = 2;
        loop {
            turn += 1;
            elastic(&mut model, &last, full);
            tell("élastique", last.len());
            ctx.check()?;
            let next = consistent(measure(&model, &fine, &used, step(scale) * 0.8, scale, turn as f64, full, ctx), &Model { ..model.clone() }, full);
            ctx.check()?;
            report.after = quantiles(&next);
            tell("mesures", next.len());
            follow("ensuite", &next);
            ctx.report("align", LABEL, 0.55 + 0.035 * (turn - 2) as f32);
            // pictures still apart somewhere (what is far off comes back by steps)
            let mut pairs: std::collections::HashMap<(usize, usize), Vec<f64>> = Default::default();
            next.iter().for_each(|o| pairs.entry((o.a.min(o.b), o.a.max(o.b))).or_default().push(o.off));
            let apart = pairs.into_values().filter(|v| v.len() >= 4).any(|mut v| {
                v.sort_by(f64::total_cmp);
                v[v.len() / 2] > 2.0 * full / scale
            });
            // the last measure only judges
            if turn == 8 || (turn >= 5 && !apart) {
                break;
            }
            last.extend(next);
        }

    }

    // --- the pictures, straightened
    let count = std::sync::atomic::AtomicUsize::new(0);
    let mut paths = none;
    let mut outside: Vec<Vec<Vec<[f32; 2]>>> = vec![vec![]; n];
    let straight: Vec<Lens> = model.lenses.iter().map(Lens::perfect).collect();
    // (all the pictures of a lens, or none: they share it)
    let needed: Vec<bool> = (0..model.lenses.len())
        .map(|k| {
            let l = &straight[k];
            used.iter().filter(|&&i| model.lens[i] == k).any(|&i| (l.w, l.h) != (model.lenses[k].w, model.lenses[k].h) || Field::of(&model, i, l).largest() > 0.5)
        })
        .collect();
    for (k, &i) in used.iter().enumerate() {
        ctx.check()?;
        let (was, l) = (&model.lenses[model.lens[i]], &straight[model.lens[i]]);
        if needed[model.lens[i]] {
            let field = Field::of(&model, i, l);
            let name = images[i].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| format!("{i:04}"));
            outside[i] = field.outside((was.w as usize, was.h as usize), (l.w as usize, l.h as usize));
            paths[i] = Some(straighten(&images[i], &dir.join(format!("{name}_r")), &field, (l.w as u32, l.h as u32))?);
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        ctx.sub(0.76, 1.0).count("align", "Redressement des images…", k + 1, used.len(), "images");
    }
    // the project now holds straight pictures
    let seen: Vec<bool> = (0..model.lenses.len()).map(|k| used.iter().any(|&i| model.lens[i] == k)).collect();
    for k in (0..model.lenses.len()).filter(|&k| seen[k]) {
        model.lenses[k] = if needed[k] { straight[k] } else { Lens { p: [model.lenses[k].p[0], 0.0, 0.0, 0.0, 0.0, 0.0], ..model.lenses[k] } };
    }
    report.changed = count.into_inner();
    write(pto, &model);
    for (i, img) in pto.images_mut().into_iter().enumerate() {
        if let Some(p) = &paths[i] {
            img.set_str("n", &p.to_string_lossy());
            let l = &model.lenses[model.lens[i]];
            img.set("w", (l.w as u32).to_string());
            img.set("h", (l.h as u32).to_string());
        }
    }
    for (i, polygons) in outside.iter().enumerate() {
        for p in polygons {
            let points: Vec<String> = p.iter().map(|q| format!("{:.1} {:.1}", q[0], q[1])).collect();
            pto.lines.push(Line::K(Params::parse(&format!("i{i} t0 p\"{}\"", points.join(" ")))));
        }
    }
    Ok((report, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something to look at in every direction, the same from all the pictures.
    fn scenery(d: V3) -> f64 {
        let dice = |x: i64, y: i64, z: i64| {
            let mut h = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663) ^ z.wrapping_mul(83_492_791)) as u64;
            h = (h ^ (h >> 13)).wrapping_mul(0x5851_f42d_4c95_7f2d);
            ((h >> 40) & 0xffff) as f64 / 65535.0 - 0.5
        };
        let mut v = 0.0;
        for f in [18.0, 41.0, 90.0] {
            let p = d.map(|c| c * f + 100.0);
            let (b, t) = (p.map(|c| c.floor() as i64), p.map(|c| { let u = c - c.floor(); u * u * (3.0 - 2.0 * u) }));
            for k in 0..8i64 {
                let o = [k & 1, k >> 1 & 1, k >> 2];
                v += (0..3).map(|c| if o[c] == 1 { t[c] } else { 1.0 - t[c] }).product::<f64>() * dice(b[0] + o[0], b[1] + o[1], b[2] + o[2]);
            }
        }
        128.0 + 110.0 * v
    }

    struct Scene {
        truth: Model,
        dir: PathBuf,
        files: Vec<PathBuf>,
    }

    /// Pictures of 640×480 taken as `truth` says; `near`: how much what is near
    /// moves in each of them.
    fn shoot(name: &str, truth: Model, near: impl Fn(usize, V3) -> V3 + Sync) -> Scene {
        let dir = std::env::temp_dir().join(format!("panocraft_refine_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<PathBuf> = (0..truth.cams.len())
            .into_par_iter()
            .map(|i| {
                let l = truth.lenses[truth.lens[i]];
                let img = image::RgbImage::from_fn(l.w as u32, l.h as u32, |x, y| {
                    let d = truth.unproject(i, [x as f64 + 0.5, y as f64 + 0.5]);
                    let v = scenery(rot::normalize(rot::add(d, near(i, d)))).round().clamp(0.0, 255.0) as u8;
                    image::Rgb([v, v, v])
                });
                let f = dir.join(format!("p{i}.png"));
                img.save(&f).unwrap();
                f
            })
            .collect();
        Scene { truth, dir, files }
    }

    fn camera(p: [f64; 6], cams: Vec<M3>) -> Model {
        let lens = Lens { fisheye: false, w: 640.0, h: 480.0, p };
        let n = cams.len();
        Model { lenses: vec![lens], lens: vec![0; n], cams, speed: vec![[0.0; 3]; n], sideways: false, readout: 0.0, mesh: vec![Mesh::new(640.0, 480.0); n] }
    }

    fn ring(n: usize) -> Vec<M3> {
        (0..n).map(|i| rot::from_hugin(i as f64 * 360.0 / n as f64, if i % 2 == 0 { 8.0 } else { -8.0 }, 0.0)).collect()
    }

    /// The project Hugin would have made of it, a little off.
    fn project(s: &Scene, v: f64) -> Pto {
        let mut t = String::from("p f2 w3000 h1500 v360  n\"TIFF_m\"\nm i0\n");
        for i in 0..s.files.len() {
            let off = |k: usize| 0.35 * ((i * 5 + k * 3) as f64).sin();
            let (y, p, r) = rot::to_hugin(&s.truth.cams[i]);
            t += &format!("i w640 h480 f0 v{} a0 b0 c0 d0 e0 y{} p{} r{} n\"{}\"\n", if i == 0 { v.to_string() } else { "=0".into() }, y + off(0), p + off(1), r + off(2), s.files[i].display());
        }
        Pto::parse(&t)
    }

    fn run(s: &Scene, v: f64, turning: Option<Turning>) -> (Report, Pto, Vec<Option<PathBuf>>) {
        let mut pto = project(s, v);
        let used: Vec<usize> = (0..s.files.len()).collect();
        let (r, paths) = refine(&mut pto, &s.files, &used, turning.as_ref(), &s.dir, &JobCtx::silent()).unwrap();
        (r, pto, paths)
    }

    #[test]
    fn finds_the_lens() {
        let s = shoot("lens", camera([70.0, -0.01, -0.06, 0.05, 3.0, -2.0], ring(12)), |_, _| [0.0; 3]);
        let (r, pto, paths) = run(&s, 71.5, None);
        assert!(r.before.0 > 1.0 && r.fitted.0 < 0.3 && r.after.1 < 0.6, "{r:?}");
        // nothing left of the distortion, the same focal length
        let get = |k: &str| pto.image_f64(5, k).unwrap();
        assert!(["a", "b", "c", "d", "e"].iter().all(|k| get(k) == 0.0));
        let focal = pto.image_size(5).unwrap().0 as f64 / 2.0 / (get("v").to_radians() / 2.0).tan();
        assert!((focal / s.truth.lenses[0].focal() - 1.0).abs() < 0.01, "{focal}");
        let f = image::open(paths[5].as_ref().unwrap()).unwrap();
        assert_eq!((f.width(), f.height()), pto.image_size(5).unwrap());
        // straightened pictures are what the project says they are
        assert!(paths.iter().flatten().count() == r.changed);
        std::fs::remove_dir_all(&s.dir).unwrap();
    }

    #[test]
    fn finds_the_time_the_sensor_takes() {
        let mut truth = camera([70.0, 0.0, 0.0, 0.0, 0.0, 0.0], ring(12));
        truth.speed = (0..12).map(|i| [0.2, if i % 3 == 0 { 1.2 } else { -0.7 }, 0.1]).collect();
        truth.readout = 0.018;
        let speed = truth.speed.clone();
        let s = shoot("sensor", truth, |_, _| [0.0; 3]);
        let (r, ..) = run(&s, 70.5, Some(Turning { speed, sideways: false }));
        assert!((r.readout_ms - 18.0).abs() < 2.5 && r.after.1 < 0.6, "{r:?}");
        std::fs::remove_dir_all(&s.dir).unwrap();
    }

    #[test]
    fn makes_up_for_what_is_near() {
        // the ground moves by a few pixels from one picture to the other
        let s = shoot("near", camera([70.0, 0.0, 0.0, 0.0, 0.0, 0.0], ring(12)), |i, d| {
            let near = (0.15 - d[2]).clamp(0.0, 0.4) * 0.035;
            [near * (i as f64 * 1.7).sin(), near * (i as f64 * 2.3).cos(), 0.0]
        });
        let (r, ..) = run(&s, 70.0, None);
        assert!(r.fitted.1 > 1.5 && r.after.0 < 0.35 && r.after.1 < 0.5 * r.fitted.1, "{r:?}");
        std::fs::remove_dir_all(&s.dir).unwrap();
    }

    #[test]
    fn leaves_plain_pictures_alone() {
        let dir = std::env::temp_dir().join(format!("panocraft_refine_plain_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<PathBuf> = (0..3).map(|i| dir.join(format!("{i}.png"))).collect();
        files.iter().for_each(|f| image::RgbImage::from_pixel(640, 480, image::Rgb([120, 150, 200])).save(f).unwrap());
        let text = |i: usize| format!("i w640 h480 f0 v60 a0 b0 c0 d0 e0 y{} p0 r0 n\"{}\"\n", i * 25, files[i].display());
        let mut pto = Pto::parse(&format!("p f2 w3000 h1500 v360\n{}{}{}", text(0), text(1), text(2)));
        let was = pto.to_text();
        let (r, paths) = refine(&mut pto, &files, &[0, 1, 2], None, &dir, &JobCtx::silent()).unwrap();
        assert!(r.changed == 0 && paths.iter().all(Option::is_none) && pto.to_text() == was);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
