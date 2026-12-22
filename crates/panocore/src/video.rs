//! Turning a video sweep into a set of panorama frames.
//!
//! 1. `probe`: size, duration, frame rate, rotation (ffmpeg).
//! 2. `analyze`: decodes a small grey version of the frames, measures their
//!    sharpness (variance of the Laplacian), the field of view if unknown, and
//!    the camera's 3-D orientation in every frame ([`crate::motion`]).
//! 3. `select`: keeps the sharpest frames that each add a share of new view
//!    on the sphere, whatever path the camera took.
//! 4. `extract`: decodes only the selected frames at full resolution.

use crate::engine::Engine;
use crate::job::{Cancelled, JobCtx};
use anyhow::{anyhow, bail, Context, Result};
use crate::motion::{self, Clip, Lens};
use crate::rot::{self, M3};
use crate::telemetry;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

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

/// One analysed frame.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FrameStat {
    /// Frame number in the video (within the analysed range).
    pub index: usize,
    /// Its time, seconds from the start of the range (NaN if unknown).
    #[serde(default)]
    pub time: f64,
    /// Camera orientation (world → camera, see [`crate::rot`]), levelled: the
    /// world's z axis points up.
    pub cam: M3,
    pub sharpness: f32,
    /// Reliability of the orientation estimate (0..1; 0: extrapolated).
    pub confidence: f32,
    /// Picture motion since the previous analysed frame, in frame widths.
    pub speed: f32,
    /// Parts of the picture (out of 15 or more) that show some detail; the
    /// others are plain sky, that nothing can match.
    pub detail: usize,
    /// Frames of the same stretch are placed relative to each other. A new
    /// stretch starts when the camera was lost for a while: its place among
    /// the others is unknown. None: lost.
    pub stretch: Option<usize>,
    /// Recorded whole (key frame). The others only hold what changed since: when
    /// the camera turns fast they have up to twice less detail.
    #[serde(default)]
    pub key: bool,
}

impl FrameStat {
    /// Nothing but plain sky (or its glare around the sun): any match found in
    /// such a picture is noise.
    pub fn plain(&self) -> bool {
        self.detail == 0 || self.sharpness < 8.0
    }
}

/// Camera motion through the video.
#[derive(Debug, Clone)]
pub struct Motion {
    pub frames: Vec<FrameStat>,
    /// Horizontal field of view of the frames, degrees.
    pub hfov: f64,
    /// `hfov` was measured from the motion (not given nor assumed).
    pub hfov_measured: bool,
    /// The orientations come from the drone's own record, not from the
    /// pictures only: good to a few degrees everywhere.
    pub recorded: bool,
    /// Camera model at the analysis size.
    pub lens: Lens,
}

impl Motion {
    pub fn cams(&self) -> Vec<M3> {
        self.frames.iter().map(|f| f.cam).collect()
    }

    /// How fast the camera turns at a frame, in its own axes, rad/s.
    pub fn speed(&self, i: usize, fps: f64) -> rot::V3 {
        // over about a tenth of a second, within one stretch
        let time = |k: usize| { let f = &self.frames[k]; if f.time.is_finite() { f.time } else { f.index as f64 / fps.max(1.0) } };
        let near = |k: usize| (time(k) - time(i)).abs() < 0.07 && self.frames[k].confidence > 0.0 && self.frames[k].stretch == self.frames[i].stretch;
        let a = (0..i).rev().take_while(|&k| near(k)).last().unwrap_or(i);
        let b = (i + 1..self.frames.len()).take_while(|&k| near(k)).last().unwrap_or(i);
        let dt = time(b) - time(a);
        if dt < 1e-3 {
            return [0.0; 3];
        }
        rot::scale(rot::log(&rot::mul(&self.frames[b].cam, &rot::transpose(&self.frames[a].cam))), 1.0 / dt)
    }

    /// Hugin's (yaw, pitch, roll) of a frame.
    pub fn hugin(&self, i: usize) -> [f64; 3] {
        let (y, p, r) = rot::to_hugin(&self.frames[i].cam);
        [y, p, r]
    }
}

pub const ANALYSIS_WIDTH: u32 = 256;
/// Most frames kept in memory for the analysis (longer videos are sampled).
const MAX_ANALYSIS_FRAMES: usize = 2400;

/// Decodes a small grey version of the video and measures sharpness, field
/// of view (when `hfov` is None) and the camera orientation of each frame.
pub fn analyze(engine: &Engine, path: &Path, info: &VideoInfo, range: TimeRange, fisheye: bool, hfov: Option<f64>, ctx: &JobCtx) -> Result<Motion> {
    let aw = ANALYSIS_WIDTH.min(info.width.max(16)) & !1;
    let ah = (((aw as f64) * info.height as f64 / info.width as f64).round() as u32).max(16) & !1;
    let span = range.end.unwrap_or(info.duration) - range.start.unwrap_or(0.0);
    let expected = (span.max(0.1) * info.fps).max(1.0);
    let every = ((expected / MAX_ANALYSIS_FRAMES as f64).ceil() as usize).max(1);
    let (w, h) = (aw as usize, ah as usize);
    let decode = ctx.sub(0.0, 0.6);
    let telemetry = {
        let (engine, path, fps) = (engine.clone(), path.to_path_buf(), info.fps);
        std::thread::spawn(move || telemetry::read(&engine, &path, fps))
    };
    // the graphics card decodes 4K HEVC much faster; plain decoding if it fails
    let (data, sharpness, times, keys) = match decode_small(engine, path, range, w, h, every, expected, true, &decode) {
        Ok(d) if !d.1.is_empty() => d,
        Err(e) if crate::job::is_cancelled(&e) => return Err(e),
        _ => decode_small(engine, path, range, w, h, every, expected, false, &decode)?,
    };
    let n = sharpness.len();
    if n == 0 {
        bail!("Impossible de décoder la vidéo (format non pris en charge ?)");
    }
    let clip = Clip { w, h, data, len: n };

    ctx.report("track", "Mesure du champ de vision…", 0.6);
    let measured = if hfov.is_none() && n >= 10 { motion::estimate_hfov(&clip, fisheye) } else { None };
    ctx.check()?;
    let hfov_used = hfov.or(measured).unwrap_or_else(|| hfov_for(info, if fisheye { 120.0 } else { PHONE_VIDEO_HFOV }));
    let lens = Lens::new(fisheye, hfov_used, w as f64, h as f64);

    let tracking = ctx.sub(0.7, 0.85);
    let mut track = motion::track(&clip, lens, &|p| tracking.count("track", "Suivi du mouvement de la caméra…", (p * n as f32) as usize, n, "images"));
    ctx.check()?;
    // a few % off on the field of view and a full turn drifts by 20°: measure
    // it again on frames far apart, now that the motion is known
    ctx.report("track", "Mesure du champ de vision…", 0.85);
    let mut hfov_used = hfov_used;
    let mut lens = lens;
    let mut measured = measured.is_some();
    if let Some(f) = motion::refine_hfov(&clip, fisheye, hfov_used, &track) {
        if (f / hfov_used - 1.0).abs() > 0.01 {
            hfov_used = f;
            lens = Lens::new(fisheye, f, w as f64, h as f64);
            let tracking = ctx.sub(0.88, 1.0);
            track = motion::track(&clip, lens, &|p| tracking.count("track", "Suivi du mouvement de la caméra…", (p * n as f32) as usize, n, "images"));
        }
        measured = true;
    }
    ctx.check()?;
    let sure: Vec<bool> = track.confidence.iter().map(|&c| c > 0.0).collect();
    let (mut stretch, mut recorded) = (stretches(&track, info.fps / every as f64), false);
    if let Ok(Some(t)) = telemetry.join() {
        let start = range.start.unwrap_or(0.0).max(0.0);
        let at: Vec<f64> = if times.len() == n { times.iter().map(|t| start + t).collect() } else { (0..n).map(|i| start + (i * every) as f64 / info.fps).collect() };
        if let Some(cams) = t.orientations(&at, info.fps, &track.cams, &sure) {
            track.cams = telemetry::fuse(&track.cams, &sure, &cams, &at);
            track.speed = motion::speeds(&track.cams, &lens);
            stretch = vec![Some(0); n];
            recorded = true;
        }
    }
    // level the world: z up
    let up = rot::level_up(&track.cams);
    let m = rot::align_vectors(up, rot::UP);
    let mt = rot::transpose(&m);
    let frames = (0..n)
        .map(|i| FrameStat {
            // (key frames are looked at too when the video is sampled)
            index: if every > 1 && times.len() == n { (times[i] * info.fps).round().max(0.0) as usize } else { i * every },
            time: if times.len() == n { times[i] } else { f64::NAN },
            cam: rot::orthonormalize(&rot::mul(&track.cams[i], &mt)),
            sharpness: sharpness[i],
            confidence: track.confidence[i],
            speed: track.speed[i],
            detail: track.detail[i],
            stretch: stretch[i],
            key: keys.len() == n && keys[i],
        })
        .collect();
    ctx.report("track", "Suivi du mouvement de la caméra…", 1.0);
    Ok(Motion { frames, hfov: hfov_used, hfov_measured: measured, recorded, lens })
}

/// Cuts the video where the tracking was lost for long enough (a third of a
/// second, or a fifth of the picture) that the guess in between is worthless.
fn stretches(track: &motion::Track, fps: f64) -> Vec<Option<usize>> {
    let n = track.cams.len();
    let mut out = vec![Some(0); n];
    let (mut current, mut i) = (0, 0);
    while i < n {
        let end = (i..n).find(|&k| track.confidence[k] > 0.0).unwrap_or(n);
        if end > i {
            let moved: f32 = track.speed[i..end].iter().sum();
            if (end - i) as f64 > fps / 3.0 || moved > 0.2 {
                out[i..end].fill(None);
                current += 1;
            } else {
                out[i..end].fill(Some(current));
            }
        }
        if end < n {
            out[end] = Some(current);
        }
        i = end + 1;
    }
    out
}

/// Threads for a decoder without graphics card. Each one works on a frame, but
/// waits for those it is predicted from: with one thread for each core, as
/// ffmpeg chooses, half of the cores have nothing to do. The pictures are the
/// same; it takes more memory (about 60 MB for each thread in 4K).
fn decoding_threads() -> Option<usize> {
    if cfg!(any(windows, target_os = "macos")) {
        return None;
    }
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let roomy = crate::job::free_memory().is_some_and(|m| m > 3 << 30);
    (cores >= 4 && roomy).then_some((cores * 3).min(16))
}

/// Decodes every `every`-th frame as a small grey picture: pixels, sharpness
/// and time of each.
#[allow(clippy::too_many_arguments)]
fn decode_small(engine: &Engine, path: &Path, range: TimeRange, w: usize, h: usize, every: usize, expected: f64, hw: bool, ctx: &JobCtx) -> Result<(Vec<u8>, Vec<f32>, Vec<f64>, Vec<bool>)> {
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-nostats".into(), "-loglevel".into(), "info".into()];
    if hw {
        args.extend(["-hwaccel".into(), "auto".into()]);
    }
    if let Some(n) = decoding_threads() {
        args.extend(["-threads".into(), n.to_string()]);
    }
    args.extend(range.ffmpeg_input_args());
    args.push("-i".into());
    args.push(path.to_string_lossy().into_owned());
    args.extend(range.ffmpeg_output_args());
    args.extend(["-an", "-sn", "-vf"].iter().map(|s| s.to_string()));
    // showinfo: the time of each frame, to extract the chosen ones by seeking
    // (after the reduction, without checksums: on whole 4K frames it costs a lot)
    let scale = format!("scale={w}:{h}:flags=area,format=gray,showinfo=checksum=0");
    args.push(if every > 1 { format!("select='not(mod(n,{every}))+eq(pict_type,I)',{scale}") } else { scale });
    args.extend(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "gray", "-"].iter().map(|s| s.to_string()));
    let mut child = engine.command("ffmpeg").args(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| anyhow!("impossible de lancer ffmpeg : {e}"))?;
    let mut stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let times_reader = std::thread::spawn(move || {
        let (mut times, mut keys) = (Vec::new(), Vec::new());
        let mut r = std::io::BufReader::new(stderr);
        let mut line = Vec::new();
        while let Ok(n) = std::io::BufRead::read_until(&mut r, b'\n', &mut line) {
            if n == 0 {
                break;
            }
            let l = String::from_utf8_lossy(&line);
            if l.contains("showinfo") {
                if let Some(t) = l.split("pts_time:").nth(1).and_then(|v| v.split_whitespace().next()).and_then(|v| v.parse::<f64>().ok()) {
                    times.push(t);
                    keys.push(l.contains("iskey:1") || l.contains("type:I"));
                }
            }
            line.clear();
        }
        (times, keys)
    });
    let mut buf = vec![0u8; w * h];
    let mut data = Vec::new();
    let mut sharpness = Vec::new();
    loop {
        if ctx.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Cancelled.into());
        }
        match stdout.read_exact(&mut buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
        sharpness.push(laplacian_variance(&buf, w, h));
        data.extend_from_slice(&buf);
        if sharpness.len() % 10 == 0 {
            ctx.count("read", "Lecture de la vidéo…", sharpness.len() * every, (expected as usize).max(1), "images");
        }
    }
    let status = child.wait()?;
    let (times, keys) = times_reader.join().unwrap_or_default();
    if !status.success() {
        bail!("ffmpeg a échoué");
    }
    Ok((data, sharpness, times, keys))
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

/// Total picture motion, in frame widths.
pub fn travel(frames: &[FrameStat]) -> f32 {
    frames.iter().skip(1).map(|f| f.speed).sum()
}

/// The sphere of view directions, cut in cells of `CELL` degrees.
const CELL: f64 = 1.5;

struct Sphere {
    dirs: Vec<rot::V3>,
    area: Vec<f32>,
}

impl Sphere {
    fn new() -> Sphere {
        let cols = (360.0 / CELL) as usize;
        let rows = (180.0 / CELL) as usize;
        let mut dirs = Vec::with_capacity(cols * rows);
        let mut area = Vec::with_capacity(cols * rows);
        for r in 0..rows {
            let lat = 90.0 - (r as f64 + 0.5) * CELL;
            for c in 0..cols {
                let lon = -180.0 + (c as f64 + 0.5) * CELL;
                dirs.push(rot::direction(lon, lat));
                area.push(lat.to_radians().cos() as f32);
            }
        }
        Sphere { dirs, area }
    }

    /// Cells within `d` cells of one not in `seen` (longitude wraps).
    fn near_unseen(&self, seen: &[bool], d: i64) -> Vec<bool> {
        let cols = (360.0 / CELL) as i64;
        let rows = (180.0 / CELL) as i64;
        let mut out = vec![false; seen.len()];
        for r in 0..rows {
            for c in 0..cols {
                if seen[(r * cols + c) as usize] {
                    continue;
                }
                for dr in -d..=d {
                    let rr = r + dr;
                    if rr < 0 || rr >= rows {
                        continue;
                    }
                    for dc in -d..=d {
                        out[(rr * cols + (c + dc).rem_euclid(cols)) as usize] = true;
                    }
                }
            }
        }
        out
    }

    /// Cells seen by each camera.
    fn footprints(&self, cams: &[M3], lens: &Lens) -> Vec<Vec<u16>> {
        self.footprints_within(cams, lens, 0.0)
    }

    /// Cells seen by each camera at least `margin` pixels inside the picture.
    fn footprints_within(&self, cams: &[M3], lens: &Lens, margin: f64) -> Vec<Vec<u16>> {
        let reach = (lens.corner_angle() + (CELL * 1.5).to_radians()).min(std::f64::consts::PI).cos();
        cams.par_iter()
            .map(|c| {
                let fwd = rot::forward(c);
                (0..self.dirs.len())
                    .filter(|&k| {
                        let d = self.dirs[k];
                        rot::dot(d, fwd) >= reach && lens.project(rot::apply(c, d)).is_some_and(|p| p.0 >= margin && p.1 >= margin && p.0 <= lens.w - margin && p.1 <= lens.h - margin)
                    })
                    .map(|k| k as u16)
                    .collect()
            })
            .collect()
    }
}

/// What the kept frames already show.
struct Coverage<'a> {
    sphere: &'a Sphere,
    fps: &'a [Vec<u16>],
    covered: Vec<bool>,
}

impl<'a> Coverage<'a> {
    fn new(sphere: &'a Sphere, fps: &'a [Vec<u16>]) -> Self {
        Coverage { sphere, fps, covered: vec![false; sphere.dirs.len()] }
    }

    /// Share (by area) of frame `i`'s view not covered yet.
    fn new_fraction(&self, i: usize) -> f64 {
        let (mut all, mut new) = (0f64, 0f64);
        for &k in &self.fps[i] {
            let a = self.sphere.area[k as usize] as f64;
            all += a;
            if !self.covered[k as usize] {
                new += a;
            }
        }
        if all <= 0.0 {
            0.0
        } else {
            new / all
        }
    }

    fn mark(&mut self, i: usize) {
        for &k in &self.fps[i] {
            self.covered[k as usize] = true;
        }
    }
}

/// Frames taken while the camera moved much faster than the rest of the sweep
/// (a quick swing): they are smeared by motion blur, their features unreliable.
pub fn motion_blurred(frames: &[FrameStat]) -> Vec<bool> {
    let n = frames.len();
    if n < 3 {
        return vec![false; n];
    }
    let speed: Vec<f32> = (0..n).map(|i| frames[i].speed.max(frames[(i + 1).min(n - 1)].speed)).collect();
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
/// `cams`: final orientation of each frame, `blurred`: from [`motion_blurred`].
pub fn redundant_blurry(cams: &[M3], blurred: &[bool], lens: &Lens) -> Vec<usize> {
    if cams.len() != blurred.len() || cams.len() < 3 {
        return vec![];
    }
    let sphere = Sphere::new();
    let fps = sphere.footprints(cams, lens);
    let mut cov = Coverage::new(&sphere, &fps);
    for i in (0..cams.len()).filter(|&i| !blurred[i]) {
        cov.mark(i);
    }
    (0..cams.len()).filter(|&i| blurred[i] && cov.new_fraction(i) < 0.2).collect()
}

/// Share of the sphere seen somewhere in the video but by none of `sel`
/// (with the frames' estimated orientations).
pub fn missed_view(motion: &Motion, sel: &[usize]) -> f64 {
    let sphere = Sphere::new();
    let fps = sphere.footprints(&motion.cams(), &motion.lens);
    let mut all = Coverage::new(&sphere, &fps);
    (0..motion.frames.len()).for_each(|i| all.mark(i));
    let mut some = Coverage::new(&sphere, &fps);
    sel.iter().for_each(|&i| some.mark(i));
    let total: f64 = sphere.area.iter().map(|&a| a as f64).sum();
    (0..sphere.dirs.len()).filter(|&k| all.covered[k] && !some.covered[k]).map(|k| sphere.area[k] as f64).sum::<f64>() / total
}

/// Chooses the frames to stitch (sorted positions in `motion.frames`).
///
/// Works on what the camera *saw*, not on the path it took: a frame is kept
/// when ~`step` of it is new while still overlapping what is covered, so going
/// back and forth, pausing, changing speed, sweeping several rows or looking
/// straight up and down neither leaves gaps nor piles up duplicates. Quick
/// swings are sampled more densely.
///
/// Each stretch of the video ([`FrameStat::stretch`]) is covered on its own:
/// what it shows compared with the others is only known once they are matched.
pub fn select(motion: &Motion, opts: SelectOptions) -> Result<Vec<usize>> {
    let frames = &motion.frames;
    if frames.len() < 2 || travel(frames) < 0.3 {
        bail!("La vidéo ne contient pas assez de mouvement : balayez la scène lentement en tournant sur vous-même.");
    }
    let sphere = Sphere::new();
    let fps = sphere.footprints(&motion.cams(), &motion.lens);
    // the matching moves the frames a little from where they were tracked:
    // edges that just touch would open
    let margin = if motion.recorded { 0.09 } else { 0.06 } * motion.lens.w.min(motion.lens.h);
    let inner = sphere.footprints_within(&motion.cams(), &motion.lens, margin);
    let mut stretches: Vec<Vec<usize>> = Vec::new();
    for i in 0..frames.len() {
        if let Some(k) = frames[i].stretch {
            stretches.resize(stretches.len().max(k + 1), vec![]);
            stretches[k].push(i);
        }
    }
    // key frames told apart, and rare enough to matter
    let keys = frames.iter().filter(|f| f.key).count();
    let choosy = keys >= 2 && keys * 3 < frames.len();
    let mut step = opts.step.clamp(0.05, 0.9) as f64;
    loop {
        let mut sel: Vec<usize> = stretches.iter().filter(|s| !s.is_empty()).flat_map(|ids| if choosy { select_best(frames, ids, &sphere, &fps, &inner, 0.72 * step) } else { select_coverage(frames, ids, &motion.lens, &sphere, &fps, &inner, step) }).collect();
        sel.sort_unstable();
        if sel.len() <= opts.max_frames.max(2) || step >= 0.85 {
            return Ok(sel);
        }
        step = (step * (sel.len() as f64 / opts.max_frames as f64).sqrt() * 1.05).min(0.85);
    }
}

/// How much taking a frame costs, compared with the best ones: the pictures
/// recorded whole keep their detail, a camera that turns fast smears it.
fn cost(f: &FrameStat, blurred: bool, sharpest: f32) -> f64 {
    let kind = if f.key { 1.0 } else { 1.0 + (f.speed as f64 / 0.03).min(1.0) };
    let dull = 1.0 - (f.sharpness / sharpest.max(1e-3)).clamp(0.0, 1.0) as f64;
    kind * (1.0 + 0.3 * dull) * (1.0 + (f.speed as f64 / 0.06).min(1.0) * 0.3) * if blurred { 3.0 } else { 1.0 }
}

/// Same as [`select_coverage`] for a video whose key frames are known: covers
/// all that was seen, each frame overlapping the others enough to be matched,
/// with as many of the best frames as possible.
fn select_best(frames: &[FrameStat], ids: &[usize], sphere: &Sphere, fps: &[Vec<u16>], inner: &[Vec<u16>], step: f64) -> Vec<usize> {
    let blurred = motion_blurred(frames);
    let mut order: Vec<f32> = ids.iter().map(|&i| frames[i].sharpness).collect();
    order.sort_by(f32::total_cmp);
    let sharp = order[order.len() * 9 / 10];
    // four frames a move are enough to choose from, with all the key frames
    let mut last: Option<usize> = None;
    let pool: Vec<usize> = ids
        .iter()
        .copied()
        .filter(|&i| {
            let far = last.map_or(true, |l| rot::angle_between(&frames[l].cam, &frames[i].cam) > 0.035);
            if far {
                last = Some(i);
            }
            far || frames[i].key
        })
        .collect();
    let price: Vec<f64> = pool.iter().map(|&i| cost(&frames[i], blurred[i], sharp)).collect();
    let area = |cells: &[u16], f: &dyn Fn(usize) -> bool| -> f64 { cells.iter().filter(|&&k| f(k as usize)).map(|&k| sphere.area[k as usize] as f64).sum() };
    let whole: Vec<f64> = pool.par_iter().map(|&i| area(&fps[i], &|_| true)).collect();
    // the first one: a good one with much around it to go on from
    let seen_often: Vec<u16> = {
        let mut c = vec![0u16; sphere.dirs.len()];
        pool.iter().flat_map(|&i| &fps[i]).for_each(|&k| c[k as usize] = c[k as usize].saturating_add(1));
        c
    };
    let start = (0..pool.len())
        .max_by(|&a, &b| {
            let v = |k: usize| fps[pool[k]].iter().map(|&c| seen_often[c as usize].min(40) as f64).sum::<f64>() / fps[pool[k]].len().max(1) as f64 / price[k];
            v(a).total_cmp(&v(b))
        })
        .unwrap_or(0);
    let mut sel = vec![pool[start]];
    let mut cov = Coverage::new(sphere, fps);
    cov.mark(pool[start]);
    let mut taken = vec![false; pool.len()];
    taken[start] = true;
    let whole_sphere: f64 = sphere.area.iter().map(|&a| a as f64).sum();
    // overlap asked for, relaxed when nothing else reaches further
    let mut least = (1.0 - 1.5 * step).max(0.25);
    while sel.len() < 400 {
        let best = (0..pool.len())
            .into_par_iter()
            .filter(|&k| !taken[k])
            .filter_map(|k| {
                let new = area(&fps[pool[k]], &|c| !cov.covered[c]);
                if whole[k] <= 0.0 || new / whole[k] < 0.06 || 1.0 - new / whole[k] < least {
                    return None;
                }
                Some((new.min(whole[k] * step * 1.3) / price[k], k))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
        match best {
            Some((_, k)) => {
                taken[k] = true;
                sel.push(pool[k]);
                cov.mark(pool[k]);
            }
            None if least > 0.05 => least = (least - 0.1).max(0.04),
            None => break,
        }
    }
    // holes left between them, seen with a margin (as in `select_coverage`)
    let mut seen = vec![false; sphere.dirs.len()];
    ids.iter().flat_map(|&i| &fps[i]).for_each(|&k| seen[k as usize] = true);
    let near_edge = sphere.near_unseen(&seen, 5);
    let mut cov = Coverage::new(sphere, inner);
    sel.iter().for_each(|&i| cov.mark(i));
    for _ in 0..40 {
        let gains: Vec<f64> = pool.par_iter().map(|&i| area(&inner[i], &|c| !cov.covered[c] && !near_edge[c])).collect();
        let Some((k, top)) = gains.iter().zip(&price).map(|(g, p)| g / p).enumerate().max_by(|a, b| a.1.total_cmp(&b.1)) else { break };
        // (about two cells: a hole that small already shows)
        if gains[k] < 0.00008 * whole_sphere || top <= 0.0 {
            break;
        }
        sel.push(pool[k]);
        cov.mark(pool[k]);
    }
    // one that the others, taken later, made useless
    let mut k = 0;
    while k < sel.len() && sel.len() > 2 {
        let mut cov = Coverage::new(sphere, inner);
        sel.iter().enumerate().filter(|(j, _)| *j != k).for_each(|(_, &i)| cov.mark(i));
        if !frames[sel[k]].key && cov.new_fraction(sel[k]) < 0.004 {
            sel.remove(k);
        } else {
            k += 1;
        }
    }
    sel.sort_unstable();
    sel.dedup();
    sel
}

/// `ids`: the frames to choose from, in order; `fps`: what each frame shows,
/// `inner`: the same less a margin.
fn select_coverage(frames: &[FrameStat], ids: &[usize], lens: &Lens, sphere: &Sphere, fps: &[Vec<u16>], inner: &[Vec<u16>], step: f64) -> Vec<usize> {
    let blurred = motion_blurred(frames);
    let mut cov = Coverage::new(sphere, fps);
    let sharper = |a: usize, b: usize| frames[a].sharpness > frames[b].sharpness;
    // start: sharpest frame while the camera has barely moved
    let still = 0.1 * lens.hfov().min(lens.vfov()).to_radians();
    let first = ids.iter().copied().take_while(|&i| rot::angle_between(&frames[i].cam, &frames[ids[0]].cam) < still).fold(ids[0], |b, i| if sharper(i, b) { i } else { b });
    let mut sel = vec![first];
    cov.mark(first);
    // best candidate since the last kept frame (enough new content, sharpest),
    // and the latest frame adding a little (fallback when the camera jumps);
    // each with the share of new content it had
    let mut best: Option<(usize, f64)> = None;
    let mut last_small: Option<(usize, f64)> = None;
    for &i in ids {
        if i == first {
            continue;
        }
        // motion-blurred frames match poorly: keep them closer together
        let t = if blurred[i] { step * 0.5 } else { step };
        let nf = cov.new_fraction(i);
        // the camera turns back towards what is covered: keep the frame that
        // reached furthest, or that end of the scene would be lost
        let pending = best.or(last_small);
        if let Some((p, pnf)) = pending {
            if pnf > 0.08 && nf < 0.5 * pnf {
                sel.push(p);
                cov.mark(p);
                best = None;
                last_small = None;
                continue;
            }
        }
        if nf > t {
            let pick = best.or(last_small).map(|c| c.0).unwrap_or(i);
            sel.push(pick);
            cov.mark(pick);
            best = None;
            last_small = None;
            if pick != i {
                let nf2 = cov.new_fraction(i);
                if nf2 > t {
                    // still too far (fast move): keep this one as well
                    sel.push(i);
                    cov.mark(i);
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
        if cov.new_fraction(c.0) > 0.05 {
            sel.push(c.0);
            cov.mark(c.0);
        }
    }
    // holes no single frame made worth taking (a corner of sky between
    // rows…): add the frames that show most of what is still missing. Only
    // holes count, not the scalloped edge of what the video saw.
    let mut seen = vec![false; sphere.dirs.len()];
    ids.iter().flat_map(|&i| &fps[i]).for_each(|&k| seen[k as usize] = true);
    let mut cov = Coverage::new(sphere, inner);
    sel.iter().for_each(|&i| cov.mark(i));
    let near_edge = sphere.near_unseen(&seen, 5);
    let sphere_area: f64 = sphere.area.iter().map(|&a| a as f64).sum();
    for _ in 0..40 {
        let gains: Vec<f64> = ids
            .par_iter()
            .map(|&i| inner[i].iter().filter(|&&k| !cov.covered[k as usize] && !near_edge[k as usize]).map(|&k| sphere.area[k as usize] as f64).sum())
            .collect();
        let top = gains.iter().copied().fold(0.0, f64::max);
        // 0.02 % of the sphere: a 3° patch
        if top < 0.0002 * sphere_area {
            break;
        }
        // the sharpest of the frames that bring nearly as much
        let pick = ids.iter().zip(&gains).filter(|(_, &g)| g >= 0.8 * top).map(|(&i, _)| i).fold(None, |b: Option<usize>, i| match b {
            Some(b) if !sharper(i, b) => Some(b),
            _ => Some(i),
        });
        let Some(p) = pick else { break };
        sel.push(p);
        cov.mark(p);
    }
    sel.sort_unstable();
    sel.dedup();
    sel
}

/// Decodes the selected frames at full resolution into `out_dir`
/// (frame_0000.jpg…): `frames` are frame numbers within the range, `times`
/// their times when known (each frame is then reached by seeking, instead of
/// decoding the whole video again).
pub fn extract(engine: &Engine, path: &Path, range: TimeRange, frames: &[usize], times: Option<&[f64]>, fps: f64, out_dir: &Path, ctx: &JobCtx) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(out_dir)?;
    let clear = || -> Result<()> {
        for e in std::fs::read_dir(out_dir)?.flatten() {
            if e.file_name().to_string_lossy().starts_with("frame_") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        Ok(())
    };
    clear()?;
    ctx.report("extract", "Extraction des images…", 0.0);
    if let Some(times) = times.filter(|t| t.len() == frames.len() && t.iter().all(|x| x.is_finite())) {
        match extract_by_seeking(engine, path, range, times, fps, out_dir, ctx) {
            Ok(out) => return Ok(out),
            Err(e) if crate::job::is_cancelled(&e) => return Err(e),
            Err(_) => clear()?,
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
    args.extend(["-fps_mode", "passthrough", "-qmin", "1", "-q:v", "1", "-progress", "pipe:1", "frame_%04d.jpg"].iter().map(|s| s.to_string()));
    engine.run("ffmpeg", &args, out_dir, ctx, &mut |l| {
        // -progress reports the number of *output* frames; good enough as a hint
        if let Some(v) = l.strip_prefix("frame=") {
            if let Ok(f) = v.trim().parse::<f32>() {
                ctx.count("extract", "Extraction des images…", f as usize, frames.len(), "images");
            }
        }
    })?;
    let out = list_frames(out_dir)?;
    if out.len() < 2 {
        bail!("L'extraction des images de la vidéo a échoué.");
    }
    ctx.report("extract", "Extraction des images…", 1.0);
    Ok(out)
}

fn list_frames(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("frame_"))
        .collect();
    out.sort();
    Ok(out)
}

/// One ffmpeg per frame, a few at a time: each seeks to the key frame before
/// the wanted time and decodes from there (a second of video at most).
fn extract_by_seeking(engine: &Engine, path: &Path, range: TimeRange, times: &[f64], fps: f64, out_dir: &Path, ctx: &JobCtx) -> Result<Vec<PathBuf>> {
    let start = range.start.unwrap_or(0.0).max(0.0);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(3).build()?;
    pool.install(|| {
        times.par_iter().enumerate().try_for_each(|(k, &t)| -> Result<()> {
            ctx.check()?;
            // a quarter frame early: the first frame at or after that time is the one
            let at = (start + t - 0.25 / fps.max(1.0)).max(0.0);
            let name = format!("frame_{k:04}.jpg");
            let args: Vec<String> = vec![
                "-hide_banner".into(),
                "-loglevel".into(),
                "error".into(),
                "-ss".into(),
                format!("{at:.4}"),
                "-i".into(),
                path.to_string_lossy().into_owned(),
                "-an".into(),
                "-sn".into(),
                "-frames:v".into(),
                "1".into(),
                // the best JPEG there is: these pictures are worked on again
                "-qmin".into(),
                "1".into(),
                "-q:v".into(),
                "1".into(),
                "-y".into(),
                name.clone(),
            ];
            engine.run("ffmpeg", &args, out_dir, ctx, &mut |_| {})?;
            if !out_dir.join(&name).is_file() {
                bail!("image {k} non extraite");
            }
            let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            ctx.count("extract", "Extraction des images…", d, times.len(), "images");
            Ok(())
        })
    })?;
    let out = list_frames(out_dir)?;
    if out.len() != times.len() {
        bail!("extraction incomplète");
    }
    ctx.report("extract", "Extraction des images…", 1.0);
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

    fn lens() -> Lens {
        Lens::new(false, 65.0, 256.0, 144.0)
    }

    /// A video following `path` (yaw, pitch, roll in degrees).
    fn sweep(path: &[(f64, f64, f64)], lens: Lens) -> Motion {
        let cams: Vec<M3> = path.iter().map(|&(y, p, r)| rot::from_hugin(y, p, r)).collect();
        let frames = (0..cams.len())
            .map(|i| FrameStat {
                index: i,
                time: i as f64 / 30.0,
                cam: cams[i],
                sharpness: 100.0 + (i % 7) as f32,
                confidence: 1.0,
                speed: if i == 0 { 0.0 } else { (rot::angle_between(&cams[i], &cams[i - 1]) * lens.f / lens.w) as f32 },
                detail: 15,
                stretch: Some(0),
                key: false,
            })
            .collect();
        Motion { frames, hfov: lens.hfov(), hfov_measured: false, recorded: false, lens }
    }

    fn yaw(m: &Motion, i: usize) -> f64 {
        m.hugin(i)[0]
    }

    #[test]
    fn steady_pan_keeps_regular_frames() {
        let path: Vec<(f64, f64, f64)> = (0..200).map(|i| (i as f64 * 1.2, 0.0, 0.0)).collect();
        let m = sweep(&path, lens());
        let sel = select(&m, SelectOptions::default()).unwrap();
        assert!(sel.len() >= 8 && sel.len() <= 14, "{sel:?}");
        assert!(*sel.last().unwrap() >= 185, "end not covered: {sel:?}");
        let few = select(&m, SelectOptions { step: 0.4, max_frames: 5 }).unwrap();
        // fewer frames, but never so few that neighbours stop overlapping
        assert!(few.len() < sel.len() && few.len() <= 8, "{few:?}");
    }

    #[test]
    fn going_back_adds_no_duplicates() {
        // right 120°, back to the start, then 60° further left
        let mut path: Vec<(f64, f64, f64)> = (0..100).map(|i| (i as f64 * 1.2, 0.0, 0.0)).collect();
        path.extend((0..150).map(|i| (120.0 - i as f64 * 1.2, 0.0, 0.0)));
        let m = sweep(&path, lens());
        let sel = select(&m, SelectOptions::default()).unwrap();
        let back: Vec<usize> = sel.iter().copied().filter(|&i| i >= 100 && yaw(&m, i) > 0.0).collect();
        assert!(back.len() <= 1, "duplicates on the way back: {back:?}");
        assert!(sel.iter().any(|&i| yaw(&m, i) < -45.0), "left end missing: {sel:?}");
        assert!(sel.iter().any(|&i| yaw(&m, i) > 110.0), "right end (where the camera turned back) missing: {sel:?}");
    }

    #[test]
    fn quick_swing_is_flagged() {
        let mut path: Vec<(f64, f64, f64)> = (0..60).map(|i| (i as f64 * 1.2, 0.0, 0.0)).collect();
        path.extend((1..10).map(|i| (72.0 + i as f64 * 7.0, 0.0, 0.0)));
        path.extend((1..60).map(|i| (135.0 + i as f64 * 1.2, 0.0, 0.0)));
        let b = motion_blurred(&sweep(&path, lens()).frames);
        assert!(b[60..68].iter().all(|&x| x) && !b[10] && !b[100], "{b:?}");
    }

    #[test]
    fn rows_are_both_covered() {
        // horizon row to the right, tilt up, row back to the left
        let mut path: Vec<(f64, f64, f64)> = (0..100).map(|i| (i as f64 * 1.5, 0.0, 0.0)).collect();
        path.extend((0..30).map(|i| (150.0, i as f64 * 1.2, 0.0)));
        path.extend((0..100).map(|i| (150.0 - i as f64 * 1.2, 36.0, 0.0)));
        let m = sweep(&path, lens());
        let sel = select(&m, SelectOptions::default()).unwrap();
        let upper = sel.iter().filter(|&&i| m.hugin(i)[1] > 20.0).count();
        assert!(upper >= 5, "upper row under-sampled: {sel:?}");
    }

    /// Share of what the whole video saw that the selected frames show.
    fn coverage_of(m: &Motion, sel: &[usize]) -> f64 {
        let sphere = Sphere::new();
        let fps = sphere.footprints(&m.cams(), &m.lens);
        let mut all = Coverage::new(&sphere, &fps);
        (0..m.frames.len()).for_each(|i| all.mark(i));
        let mut some = Coverage::new(&sphere, &fps);
        sel.iter().for_each(|&i| some.mark(i));
        let area = |c: &Coverage| (0..sphere.dirs.len()).filter(|&k| c.covered[k]).map(|k| sphere.area[k] as f64).sum::<f64>();
        area(&some) / area(&all)
    }

    #[test]
    fn whole_sphere_from_a_drone_spin() {
        // straight down, spinning while tilting up to the sky (camera rolls a bit)
        let lens = Lens::new(false, 95.0, 256.0, 192.0);
        let path: Vec<(f64, f64, f64)> = (0..900)
            .map(|i| {
                let t = i as f64 / 899.0;
                (t * 1100.0, -90.0 + t * 180.0, (t * 20.0).sin() * 8.0)
            })
            .collect();
        let m = sweep(&path, lens);
        let sel = select(&m, SelectOptions::default()).unwrap();
        let cov = coverage_of(&m, &sel);
        assert!(cov > 0.995, "{cov:.3} with {} frames", sel.len());
        assert!(missed_view(&m, &sel) < 0.0005);
        assert!(sel.len() >= 12 && sel.len() <= 60, "{}", sel.len());
        // the sky and the ground are both there
        assert!(sel.iter().any(|&i| m.hugin(i)[1] > 70.0) && sel.iter().any(|&i| m.hugin(i)[1] < -70.0));
    }

    #[test]
    fn lost_frames_cut_the_video_in_stretches() {
        // 100 frames right, lost for 2 s in the sky, then 100 frames somewhere
        let path: Vec<(f64, f64, f64)> = (0..260).map(|i| (i as f64 * 1.2, 0.0, 0.0)).collect();
        let mut m = sweep(&path, lens());
        let confidence: Vec<f32> = (0..260).map(|i| if (100..160).contains(&i) || i == 50 { 0.0 } else { 1.0 }).collect();
        let track = motion::Track { cams: m.cams(), confidence, speed: m.frames.iter().map(|f| f.speed).collect(), detail: vec![15; 260] };
        let s = stretches(&track, 30.0);
        assert_eq!((s[50], s[99], s[130], s[160], s[259]), (Some(0), Some(0), None, Some(1), Some(1)));
        for (f, s) in m.frames.iter_mut().zip(&s) {
            f.stretch = *s;
        }
        let sel = select(&m, SelectOptions::default()).unwrap();
        assert!(sel.iter().all(|i| !(100..160).contains(i)), "a lost frame was kept: {sel:?}");
        // each stretch is covered whole
        for (a, b) in [(0, 99), (160, 259)] {
            assert!(sel.iter().any(|&i| i >= a && i < a + 15) && sel.iter().any(|&i| i <= b && i > b - 15), "{sel:?}");
        }
    }
}
