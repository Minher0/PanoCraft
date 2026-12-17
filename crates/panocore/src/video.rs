//! Turning a video sweep into a set of panorama frames.
//!
//! 1. `probe`: size, duration, frame rate, rotation (ffmpeg).
//! 2. `analyze`: decodes a small grey version of every frame, measures the
//!    camera motion between consecutive frames (phase correlation) and the
//!    sharpness of each frame (variance of the Laplacian).
//! 3. `select`: keeps one frame every `step` × frame size of camera travel,
//!    picking the sharpest candidate around each target position.
//! 4. `extract`: decodes only the selected frames at full resolution.

use crate::engine::Engine;
use crate::job::{Cancelled, JobCtx};
use anyhow::{anyhow, bail, Context, Result};
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoInfo {
    pub duration: f64,
    /// Display size (rotation applied).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub rotation: i32,
    pub codec: String,
}

const VIDEO_EXTS: &[&str] = &["mp4", "mov", "m4v", "avi", "mkv", "webm", "mts", "m2ts", "3gp", "wmv", "insv", "lrv"];

pub fn is_video(path: &Path) -> bool {
    path.extension().map(|e| VIDEO_EXTS.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

/// Reads stream information from `ffmpeg -i` (no ffprobe needed).
pub fn probe(engine: &Engine, path: &Path) -> Result<VideoInfo> {
    if !path.is_file() {
        bail!("vidéo introuvable : {}", path.display());
    }
    let out = engine
        .command("ffmpeg")
        .args(["-hide_banner", "-i"])
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| anyhow!("impossible de lancer ffmpeg : {e}"))?;
    parse_probe(&String::from_utf8_lossy(&out.stderr)).with_context(|| format!("lecture de la vidéo {}", path.display()))
}

fn parse_probe(text: &str) -> Result<VideoInfo> {
    let mut duration = 0.0;
    if let Some(i) = text.find("Duration: ") {
        let t = &text[i + 10..];
        let t = &t[..t.find(',').unwrap_or(t.len())];
        let parts: Vec<f64> = t.split(':').filter_map(|x| x.trim().parse().ok()).collect();
        if parts.len() == 3 {
            duration = parts[0] * 3600.0 + parts[1] * 60.0 + parts[2];
        }
    }
    let line = text.lines().find(|l| l.contains("Video:")).ok_or_else(|| anyhow!("aucun flux vidéo"))?;
    let codec = line.split("Video:").nth(1).unwrap_or("").split_whitespace().next().unwrap_or("").trim_end_matches(',').to_string();
    let mut size = None;
    let mut fps = 0.0;
    let toks: Vec<&str> = line.split(|c: char| c == ',' || c.is_whitespace()).filter(|t| !t.is_empty()).collect();
    for (i, t) in toks.iter().enumerate() {
        if size.is_none() && !t.starts_with("0x") {
            if let Some((a, b)) = t.split_once('x') {
                if let (Ok(w), Ok(h)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    if w >= 16 && h >= 16 {
                        size = Some((w, h));
                    }
                }
            }
        }
        if (*t == "fps" || (*t == "tbr" && fps == 0.0)) && i > 0 {
            if let Ok(v) = toks[i - 1].trim_end_matches('k').parse::<f64>() {
                fps = v;
            }
        }
    }
    let (mut w, mut h) = size.ok_or_else(|| anyhow!("taille de la vidéo inconnue"))?;
    let mut rotation = 0;
    for l in text.lines() {
        let l = l.trim();
        if let Some(r) = l.strip_prefix("displaymatrix: rotation of ") {
            rotation = r.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0).round() as i32;
        } else if l.starts_with("rotate") {
            rotation = l.split(':').nth(1).and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0).round() as i32;
        }
    }
    if rotation.rem_euclid(180) == 90 {
        std::mem::swap(&mut w, &mut h);
    }
    Ok(VideoInfo { duration, width: w, height: h, fps: if fps > 0.0 { fps } else { 30.0 }, rotation, codec })
}

/// Part of the video to use, in seconds.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: Option<f64>,
    pub end: Option<f64>,
}

impl TimeRange {
    fn ffmpeg_input_args(&self) -> Vec<String> {
        match self.start {
            Some(s) if s > 0.0 => vec!["-ss".into(), format!("{s:.3}")],
            _ => vec![],
        }
    }
    fn ffmpeg_output_args(&self) -> Vec<String> {
        match self.end {
            Some(e) => vec!["-t".into(), format!("{:.3}", (e - self.start.unwrap_or(0.0)).max(0.05))],
            None => vec![],
        }
    }
}

/// Per-frame measurements.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FrameStat {
    /// Cumulated camera travel, in frame widths/heights.
    pub x: f32,
    pub y: f32,
    pub sharpness: f32,
    /// Reliability of the motion estimate between this frame and the previous one (0..1).
    pub confidence: f32,
}

pub const ANALYSIS_WIDTH: u32 = 256;

/// Decodes a small grey version of the video and measures motion and sharpness.
pub fn analyze(engine: &Engine, path: &Path, info: &VideoInfo, range: TimeRange, ctx: &JobCtx) -> Result<Vec<FrameStat>> {
    let aw = ANALYSIS_WIDTH.min(info.width.max(16)) & !1;
    let ah = (((aw as f64) * info.height as f64 / info.width as f64).round() as u32).max(16) & !1;
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into()];
    args.extend(range.ffmpeg_input_args());
    args.push("-i".into());
    args.push(path.to_string_lossy().into_owned());
    args.extend(range.ffmpeg_output_args());
    args.extend(["-an", "-sn", "-vf"].iter().map(|s| s.to_string()));
    args.push(format!("scale={aw}:{ah}:flags=area,format=gray"));
    args.extend(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "gray", "-"].iter().map(|s| s.to_string()));
    let mut child = engine.command("ffmpeg").args(&args).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| anyhow!("impossible de lancer ffmpeg : {e}"))?;
    let mut stdout = child.stdout.take().unwrap();
    let span = range.end.unwrap_or(info.duration) - range.start.unwrap_or(0.0);
    let expected = (span.max(0.1) * info.fps).max(1.0) as f32;

    let pc = PhaseCorrelator::new(aw as usize, ah as usize);
    let frame_len = (aw * ah) as usize;
    let mut buf = vec![0u8; frame_len];
    let mut stats = Vec::new();
    let mut prev: Option<Vec<Complex32>> = None;
    let (mut x, mut y) = (0f32, 0f32);
    let mut last_motion = (0f32, 0f32);
    loop {
        if ctx.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Cancelled.into());
        }
        match stdout.read_exact(&mut buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        let sharp = laplacian_variance(&buf, aw as usize, ah as usize);
        let spec = pc.spectrum(&buf);
        let mut conf = 1.0;
        if let Some(p) = &prev {
            let (dx, dy, c) = pc.correlate(p, &spec);
            conf = c;
            // an unreliable estimate (blur, featureless sky…) keeps the previous velocity
            let m = if c >= 0.03 { (dx / aw as f32, dy / ah as f32) } else { last_motion };
            last_motion = m;
            x += m.0;
            y += m.1;
        }
        prev = Some(spec);
        stats.push(FrameStat { x, y, sharpness: sharp, confidence: conf });
        if stats.len() % 10 == 0 {
            ctx.report("video", "Analyse du mouvement de la caméra…", stats.len() as f32 / expected);
        }
    }
    let _ = child.wait();
    if stats.is_empty() {
        bail!("Impossible de décoder la vidéo (format non pris en charge ?)");
    }
    ctx.report("video", "Analyse du mouvement de la caméra…", 1.0);
    Ok(stats)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SelectOptions {
    /// Share of each kept frame that must be new (not seen in the frames kept
    /// so far). 0.4 → each frame overlaps what is already covered by ~60 %.
    pub step: f32,
    pub max_frames: usize,
}

impl Default for SelectOptions {
    fn default() -> Self {
        SelectOptions { step: 0.4, max_frames: 80 }
    }
}

/// Angular geometry of a video frame.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FrameGeom {
    /// Field of view of the frame, degrees.
    pub hfov: f64,
    pub vfov: f64,
    /// Rotation that moves the image content by one frame width / height
    /// (measured at the centre of the frame), degrees.
    pub deg_per_width: f64,
    pub deg_per_height: f64,
}

impl FrameGeom {
    pub fn new(info: &VideoInfo, hfov: f64, fisheye: bool) -> FrameGeom {
        let aspect = info.height as f64 / info.width.max(1) as f64;
        let h = hfov.to_radians();
        let (vfov, dpw) = if fisheye {
            (hfov * aspect, hfov)
        } else {
            ((2.0 * ((h / 2.0).tan() * aspect).atan()).to_degrees(), (2.0 * (h / 2.0).tan()).to_degrees())
        };
        FrameGeom { hfov, vfov, deg_per_width: dpw, deg_per_height: dpw * aspect }
    }
}

/// Camera orientation (yaw, pitch in degrees, Hugin's convention: yaw to the
/// right and pitch up are positive) of every frame, from the image motion: a
/// yaw step moves the image less when the camera looks up or down.
pub fn orientations(stats: &[FrameStat], g: FrameGeom) -> Vec<(f64, f64)> {
    let mut out = Vec::with_capacity(stats.len());
    let mut yaw = 0.0;
    for (i, s) in stats.iter().enumerate() {
        // the measured shift is positive when the camera tilts down
        let pitch = (-s.y as f64 * g.deg_per_height).clamp(-90.0, 90.0);
        if i > 0 {
            let c = pitch.to_radians().cos().max(0.15);
            yaw += (s.x - stats[i - 1].x) as f64 * g.deg_per_width / c;
        }
        out.push((yaw, pitch));
    }
    out
}

fn dist(a: &FrameStat, b: &FrameStat) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// Total camera travel, in frame sizes.
pub fn travel(stats: &[FrameStat]) -> f32 {
    stats.windows(2).map(|w| dist(&w[0], &w[1])).sum()
}

/// What the kept frames already show, on a yaw/pitch grid.
struct Coverage {
    cell: f64,
    yaw0: f64,
    w: usize,
    h: usize,
    wrap: bool,
    grid: Vec<bool>,
    g: FrameGeom,
}

impl Coverage {
    fn new(ori: &[(f64, f64)], g: FrameGeom) -> Coverage {
        let cell = 1.5;
        let (lo, hi) = ori.iter().fold((f64::MAX, f64::MIN), |(lo, hi), o| (lo.min(o.0), hi.max(o.0)));
        // a full turn: yaw wraps around
        let wrap = hi - lo + g.hfov >= 360.0;
        let (yaw0, span) = if wrap { (0.0, 360.0) } else { (lo - g.hfov * 2.0, hi - lo + g.hfov * 4.0) };
        let w = (span / cell).ceil() as usize;
        let h = (180.0 / cell).ceil() as usize;
        Coverage { cell, yaw0, w, h, wrap, grid: vec![false; w * h], g }
    }

    /// Cells seen by a frame looking at (yaw, pitch).
    fn cells(&self, yaw: f64, pitch: f64, mut f: impl FnMut(usize)) {
        let (top, bottom) = ((pitch + self.g.vfov / 2.0).min(90.0), (pitch - self.g.vfov / 2.0).max(-90.0));
        let r0 = ((90.0 - top) / self.cell) as usize;
        let r1 = (((90.0 - bottom) / self.cell) as usize).min(self.h - 1);
        // the frame spans more yaw away from the horizon
        let half = (self.g.hfov / 2.0 / pitch.to_radians().cos().max(0.05)).min(180.0);
        let c0 = ((yaw - half - self.yaw0) / self.cell).floor() as i64;
        let c1 = ((yaw + half - self.yaw0) / self.cell).floor() as i64;
        for r in r0..=r1 {
            for c in c0..=c1 {
                let c = if self.wrap { c.rem_euclid(self.w as i64) } else { c.clamp(0, self.w as i64 - 1) };
                f(r * self.w + c as usize);
            }
        }
    }

    fn new_fraction(&self, o: (f64, f64)) -> f64 {
        let (mut n, mut new) = (0usize, 0usize);
        self.cells(o.0, o.1, |i| {
            n += 1;
            if !self.grid[i] {
                new += 1;
            }
        });
        if n == 0 {
            0.0
        } else {
            new as f64 / n as f64
        }
    }

    fn mark(&mut self, o: (f64, f64)) {
        let mut cells = Vec::new();
        self.cells(o.0, o.1, |i| cells.push(i));
        for i in cells {
            self.grid[i] = true;
        }
    }
}

/// Frames taken while the camera moved much faster than the rest of the sweep
/// (a quick swing): they are smeared by motion blur, their features unreliable.
pub fn motion_blurred(stats: &[FrameStat]) -> Vec<bool> {
    let n = stats.len();
    if n < 3 {
        return vec![false; n];
    }
    let step: Vec<f32> = (0..n).map(|i| if i == 0 { dist(&stats[0], &stats[1]) } else { dist(&stats[i - 1], &stats[i]) }).collect();
    let speed: Vec<f32> = (0..n).map(|i| step[i].max(step[(i + 1).min(n - 1)])).collect();
    let mut moving: Vec<f32> = speed.iter().copied().filter(|&v| v > 0.002).collect();
    if moving.is_empty() {
        return vec![false; n];
    }
    moving.sort_by(|a, b| a.total_cmp(b));
    let median = moving[moving.len() / 2];
    let limit = (3.0 * median).max(0.05);
    speed.iter().map(|&v| v > limit).collect()
}

/// Blurry frames (e.g. during a quick swing) whose view is already shown by
/// sharp frames: useful to link the sweep, but better left out of the render.
/// `ori`: final orientation of each frame, `blurred`: from [`motion_blurred`].
pub fn redundant_blurry(ori: &[(f64, f64)], blurred: &[bool], geom: FrameGeom) -> Vec<usize> {
    if ori.len() != blurred.len() || ori.len() < 3 {
        return vec![];
    }
    let sharp = |i: usize| !blurred[i];
    let mut cov = Coverage::new(ori, geom);
    for i in (0..ori.len()).filter(|&i| sharp(i)) {
        cov.mark(ori[i]);
    }
    (0..ori.len()).filter(|&i| !sharp(i) && cov.new_fraction(ori[i]) < 0.2).collect()
}

/// Chooses the frames to stitch (sorted indices into `stats`).
///
/// Works on what the camera *saw*, not on the path it took: a frame is kept
/// when ~`step` of it is new while still overlapping what is covered, so going
/// back and forth, pausing, changing speed or sweeping several rows neither
/// leaves gaps nor piles up duplicates. Quick swings are sampled more densely.
pub fn select(stats: &[FrameStat], opts: SelectOptions, geom: FrameGeom) -> Result<Vec<usize>> {
    let n = stats.len();
    if n < 2 || travel(stats) < 0.3 {
        bail!("La vidéo ne contient pas assez de mouvement : balayez la scène lentement en tournant sur vous-même.");
    }
    let ori = orientations(stats, geom);
    let mut step = opts.step.clamp(0.05, 0.9) as f64;
    loop {
        let sel = select_coverage(stats, &ori, geom, step);
        if sel.len() <= opts.max_frames.max(2) || step >= 0.85 {
            return Ok(sel);
        }
        step = (step * (sel.len() as f64 / opts.max_frames as f64).sqrt() * 1.05).min(0.85);
    }
}

fn select_coverage(stats: &[FrameStat], ori: &[(f64, f64)], geom: FrameGeom, step: f64) -> Vec<usize> {
    let n = stats.len();
    let blurred = motion_blurred(stats);
    let mut cov = Coverage::new(ori, geom);
    let sharper = |a: usize, b: usize| stats[a].sharpness > stats[b].sharpness;
    // start: sharpest frame while the camera has barely moved
    let first = (0..n)
        .take_while(|&i| (ori[i].0 - ori[0].0).abs() < geom.hfov * 0.1 && (ori[i].1 - ori[0].1).abs() < geom.vfov * 0.1)
        .fold(0, |b, i| if sharper(i, b) { i } else { b });
    let mut sel = vec![first];
    cov.mark(ori[first]);
    // best candidate since the last kept frame (enough new content, sharpest),
    // and the latest frame adding a little (fallback when the camera jumps);
    // each with the share of new content it had
    let mut best: Option<(usize, f64)> = None;
    let mut last_small: Option<(usize, f64)> = None;
    for i in 0..n {
        if i == first {
            continue;
        }
        // motion-blurred frames match poorly: keep them closer together
        let t = if blurred[i] { step * 0.5 } else { step };
        let nf = cov.new_fraction(ori[i]);
        // the camera turns back towards what is covered: keep the frame that
        // reached furthest, or that end of the scene would be lost
        let pending = best.or(last_small);
        if let Some((p, pnf)) = pending {
            if pnf > 0.08 && nf < 0.5 * pnf {
                sel.push(p);
                cov.mark(ori[p]);
                best = None;
                last_small = None;
                continue;
            }
        }
        if nf > t {
            let pick = best.or(last_small).map(|c| c.0).unwrap_or(i);
            sel.push(pick);
            cov.mark(ori[pick]);
            best = None;
            last_small = None;
            if pick != i {
                let nf2 = cov.new_fraction(ori[i]);
                if nf2 > t {
                    // still too far (fast move): keep this one as well
                    sel.push(i);
                    cov.mark(ori[i]);
                } else if nf2 >= 0.75 * t {
                    best = Some((i, nf2));
                } else if nf2 > 0.02 {
                    last_small = Some((i, nf2));
                }
            }
        } else if nf >= 0.75 * t {
            if best.map_or(true, |(b, _)| sharper(i, b)) {
                best = Some((i, nf));
            }
        } else if nf > 0.02 && last_small.map_or(true, |(_, lnf)| nf >= lnf * 0.9) {
            last_small = Some((i, nf));
        }
    }
    // whatever is left at the end of the video
    for c in [best, last_small].into_iter().flatten() {
        if cov.new_fraction(ori[c.0]) > 0.05 {
            sel.push(c.0);
            cov.mark(ori[c.0]);
        }
    }
    sel.sort_unstable();
    sel.dedup();
    sel
}

/// Decodes the selected frames at full resolution into `out_dir` (frame_0000.jpg…).
pub fn extract(engine: &Engine, path: &Path, range: TimeRange, frames: &[usize], out_dir: &Path, ctx: &JobCtx) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(out_dir)?;
    for e in std::fs::read_dir(out_dir)?.flatten() {
        if e.file_name().to_string_lossy().starts_with("frame_") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let expr: Vec<String> = frames.iter().map(|f| format!("eq(n,{f})")).collect();
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-nostats".into(), "-loglevel".into(), "info".into()];
    args.extend(range.ffmpeg_input_args());
    args.push("-i".into());
    args.push(path.to_string_lossy().into_owned());
    args.extend(range.ffmpeg_output_args());
    args.extend(["-an", "-sn", "-vf"].iter().map(|s| s.to_string()));
    args.push(format!("select='{}'", expr.join("+")));
    args.extend(["-fps_mode", "passthrough", "-q:v", "2", "-progress", "pipe:1", "frame_%04d.jpg"].iter().map(|s| s.to_string()));
    let max = *frames.iter().max().unwrap_or(&1) as f32;
    ctx.report("video", "Extraction des images…", 0.0);
    engine.run("ffmpeg", &args, out_dir, ctx, &mut |l| {
        // -progress reports the number of *output* frames; good enough as a hint
        if let Some(v) = l.strip_prefix("frame=") {
            if let Ok(f) = v.trim().parse::<f32>() {
                ctx.report("video", "Extraction des images…", f / frames.len().max(1) as f32);
            }
        }
    })?;
    let _ = max;
    let mut out: Vec<PathBuf> = std::fs::read_dir(out_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("frame_"))
        .collect();
    out.sort();
    if out.len() < 2 {
        bail!("L'extraction des images de la vidéo a échoué.");
    }
    ctx.report("video", "Extraction des images…", 1.0);
    Ok(out)
}

/// A small JPEG of the frame at `time` (for the import screen).
pub fn thumbnail(engine: &Engine, path: &Path, time: f64, out: &Path, width: u32) -> Result<()> {
    let st = engine
        .command("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-ss", &format!("{time:.3}"), "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-vf", &format!("scale={width}:-2"), "-q:v", "4"])
        .arg(out)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !st.success() || !out.is_file() {
        bail!("miniature impossible");
    }
    Ok(())
}

/// Default horizontal field of view of a phone's main camera in video mode.
pub const PHONE_VIDEO_HFOV: f64 = 65.0;

/// Horizontal FOV of the frame given the FOV across its long side.
pub fn hfov_for(info: &VideoInfo, long_side_fov: f64) -> f64 {
    if info.width >= info.height {
        long_side_fov
    } else {
        let t = (long_side_fov.to_radians() / 2.0).tan() * info.width as f64 / info.height as f64;
        (2.0 * t.atan()).to_degrees()
    }
}

// ---------------------------------------------------------------------------

fn laplacian_variance(g: &[u8], w: usize, h: usize) -> f32 {
    let (mut s, mut s2, mut n) = (0f64, 0f64, 0f64);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let l = 4.0 * g[i] as f64 - g[i - 1] as f64 - g[i + 1] as f64 - g[i - w] as f64 - g[i + w] as f64;
            s += l;
            s2 += l * l;
            n += 1.0;
        }
    }
    let m = s / n;
    (s2 / n - m * m) as f32
}

struct PhaseCorrelator {
    w: usize,
    h: usize,
    window: Vec<f32>,
    row_f: Arc<dyn Fft<f32>>,
    col_f: Arc<dyn Fft<f32>>,
    row_i: Arc<dyn Fft<f32>>,
    col_i: Arc<dyn Fft<f32>>,
}

impl PhaseCorrelator {
    fn new(w: usize, h: usize) -> Self {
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

    /// 2-D spectrum, stored column-major (transposed).
    fn spectrum(&self, g: &[u8]) -> Vec<Complex32> {
        let mean = g.iter().map(|&v| v as f32).sum::<f32>() / g.len() as f32;
        let mut buf: Vec<Complex32> = g.iter().zip(&self.window).map(|(&v, &w)| Complex32::new((v as f32 - mean) * w, 0.0)).collect();
        self.row_f.process(&mut buf);
        let mut t = Self::transpose(&buf, self.w, self.h);
        self.col_f.process(&mut t);
        t
    }

    /// Translation between two frames (pixels) and the correlation peak height.
    fn correlate(&self, a: &[Complex32], b: &[Complex32]) -> (f32, f32, f32) {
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
        (dx, dy, best / n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_phone_probe() {
        let t = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'a.mp4':\n  Duration: 00:00:12.50, start: 0.000000, bitrate: 17000 kb/s\n  Stream #0:0[0x1](und): Video: hevc (Main) (hvc1 / 0x31637668), yuv420p(tv, bt709), 1920x1080, 16000 kb/s, 29.97 fps, 29.97 tbr, 600 tbn (default)\n    Side data:\n      displaymatrix: rotation of -90.00 degrees\n";
        let i = parse_probe(t).unwrap();
        assert_eq!((i.width, i.height), (1080, 1920));
        assert!((i.duration - 12.5).abs() < 1e-6);
        assert!((i.fps - 29.97).abs() < 1e-6);
        assert_eq!(i.codec, "hevc");
    }

    #[test]
    fn phase_correlation_finds_shift() {
        let (w, h) = (64usize, 48usize);
        let img = |ox: i32, oy: i32| -> Vec<u8> {
            (0..w * h)
                .map(|i| {
                    let (x, y) = ((i % w) as i32 + ox, (i / w) as i32 + oy);
                    (((x * 7919 + y * 104729) ^ (x * y)).rem_euclid(251)) as u8
                })
                .collect()
        };
        let pc = PhaseCorrelator::new(w, h);
        let (dx, dy, c) = pc.correlate(&pc.spectrum(&img(0, 0)), &pc.spectrum(&img(5, -3)));
        assert!((dx.abs() - 5.0).abs() < 0.6 && (dy.abs() - 3.0).abs() < 0.6, "{dx} {dy}");
        assert!(c > 0.1);
    }

    fn geom() -> FrameGeom {
        FrameGeom::new(&VideoInfo { duration: 0.0, width: 1280, height: 720, fps: 30.0, rotation: 0, codec: String::new() }, 65.0, false)
    }

    fn sweep(path: &[(f32, f32)]) -> Vec<FrameStat> {
        path.iter().enumerate().map(|(i, &(x, y))| FrameStat { x, y, sharpness: 100.0 + (i % 7) as f32, confidence: 1.0 }).collect()
    }

    #[test]
    fn steady_pan_keeps_regular_frames() {
        let path: Vec<(f32, f32)> = (0..200).map(|i| (i as f32 * 0.02, 0.0)).collect();
        let stats = sweep(&path);
        let sel = select(&stats, SelectOptions::default(), geom()).unwrap();
        assert!(sel.len() >= 9 && sel.len() <= 14, "{sel:?}");
        assert!(*sel.last().unwrap() >= 185, "end not covered: {sel:?}");
        let few = select(&stats, SelectOptions { step: 0.4, max_frames: 5 }, geom()).unwrap();
        // fewer frames, but never so few that neighbours stop overlapping
        assert!(few.len() < sel.len() && few.len() <= 8, "{few:?}");
    }

    #[test]
    fn going_back_adds_no_duplicates() {
        // right 2 widths, back to the start, then 1 width further left
        let mut path: Vec<(f32, f32)> = (0..100).map(|i| (i as f32 * 0.02, 0.0)).collect();
        path.extend((0..150).map(|i| (2.0 - i as f32 * 0.02, 0.0)));
        let stats = sweep(&path);
        let sel = select(&stats, SelectOptions::default(), geom()).unwrap();
        let back: Vec<usize> = sel.iter().copied().filter(|&i| i >= 100 && stats[i].x > 0.0).collect();
        assert!(back.len() <= 1, "duplicates on the way back: {back:?}");
        assert!(sel.iter().any(|&i| stats[i].x < -0.8), "left end missing: {sel:?}");
        assert!(sel.iter().any(|&i| stats[i].x > 1.85), "right end (where the camera turned back) missing: {sel:?}");
    }

    #[test]
    fn quick_swing_is_flagged() {
        let mut path: Vec<(f32, f32)> = (0..60).map(|i| (i as f32 * 0.02, 0.0)).collect();
        path.extend((1..10).map(|i| (1.2 + i as f32 * 0.12, 0.0)));
        path.extend((1..60).map(|i| (2.28 + i as f32 * 0.02, 0.0)));
        let b = motion_blurred(&sweep(&path));
        assert!(b[60..68].iter().all(|&x| x) && !b[10] && !b[100], "{b:?}");
    }

    #[test]
    fn rows_are_both_covered() {
        // horizon row to the right, tilt up one height, row back to the left
        let mut path: Vec<(f32, f32)> = (0..100).map(|i| (i as f32 * 0.025, 0.0)).collect();
        path.extend((0..30).map(|i| (2.5, i as f32 * 0.03)));
        path.extend((0..100).map(|i| (2.5 - i as f32 * 0.025 * 0.8, 0.9)));
        let stats = sweep(&path);
        let sel = select(&stats, SelectOptions::default(), geom()).unwrap();
        let upper = sel.iter().filter(|&&i| stats[i].y > 0.5).count();
        assert!(upper >= 5, "upper row under-sampled: {sel:?}");
    }
}
