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
    /// Camera travel between kept frames, as a fraction of the frame size.
    /// 0.4 → consecutive frames overlap by ~60 %.
    pub step: f32,
    pub max_frames: usize,
}

impl Default for SelectOptions {
    fn default() -> Self {
        SelectOptions { step: 0.4, max_frames: 80 }
    }
}

fn dist(a: &FrameStat, b: &FrameStat) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// Total camera travel, in frame sizes.
pub fn travel(stats: &[FrameStat]) -> f32 {
    stats.windows(2).map(|w| dist(&w[0], &w[1])).sum()
}

/// Chooses the frames to stitch (indices into `stats`).
pub fn select(stats: &[FrameStat], opts: SelectOptions) -> Result<Vec<usize>> {
    let n = stats.len();
    if n < 2 || travel(stats) < 0.3 {
        bail!("La vidéo ne contient pas assez de mouvement : balayez la scène lentement en tournant sur vous-même.");
    }
    let mut step = opts.step.max(0.05);
    loop {
        let sel = select_with_step(stats, step);
        if sel.len() <= opts.max_frames.max(2) {
            return Ok(sel);
        }
        step *= sel.len() as f32 / opts.max_frames as f32 * 1.02;
    }
}

fn sharpest(stats: &[FrameStat], cands: impl Iterator<Item = usize>) -> Option<usize> {
    cands.max_by(|&a, &b| stats[a].sharpness.total_cmp(&stats[b].sharpness))
}

fn select_with_step(stats: &[FrameStat], step: f32) -> Vec<usize> {
    let n = stats.len();
    let first = sharpest(stats, (0..n).take_while(|&i| dist(&stats[0], &stats[i]) < 0.15 * step)).unwrap_or(0);
    let mut sel = vec![first];
    let mut last = first;
    loop {
        let mut cands = Vec::new();
        let mut k = last + 1;
        let mut exceeded = None;
        while k < n {
            let d = dist(&stats[last], &stats[k]);
            if d > step {
                exceeded = Some(k);
                break;
            }
            if d >= 0.7 * step {
                cands.push(k);
            }
            k += 1;
        }
        let Some(ex) = exceeded else { break };
        let next = sharpest(stats, cands.into_iter()).unwrap_or(if ex > last + 1 { ex - 1 } else { ex });
        sel.push(next);
        last = next;
    }
    // cover the end of the sweep
    let end = &stats[n - 1];
    if dist(&stats[last], end) > 0.35 * step {
        let tail = sharpest(stats, (last + 1..n).filter(|&k| dist(&stats[k], end) < 0.15 * step)).unwrap_or(n - 1);
        sel.push(tail);
    }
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

    #[test]
    fn selection_spacing() {
        // constant pan of 0.02 frame/frame over 200 frames → 4 frame widths
        let stats: Vec<FrameStat> = (0..200).map(|i| FrameStat { x: i as f32 * 0.02, y: 0.0, sharpness: (i % 7) as f32, confidence: 1.0 }).collect();
        let sel = select(&stats, SelectOptions { step: 0.4, max_frames: 80 }).unwrap();
        assert!(sel.len() >= 10 && sel.len() <= 13, "{sel:?}");
        for w in sel.windows(2) {
            let d = stats[w[1]].x - stats[w[0]].x;
            assert!(d > 0.2 && d <= 0.41, "{d}");
        }
        assert!(*sel.last().unwrap() >= 190);
        let few = select(&stats, SelectOptions { step: 0.4, max_frames: 5 }).unwrap();
        assert!(few.len() <= 5);
    }
}
