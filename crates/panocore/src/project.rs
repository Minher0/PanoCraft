//! A panorama project: from source files to an exported panorama.
//!
//! ```text
//! Project::create(files)        photos, or one video
//!   .prepare(engine, …)         copies with ASCII names / video frame selection, proxies
//!   .align(engine, …)           Hugin pipeline → aligned.pto
//!   .set_view(engine, view)     projection + rotation → current pto
//!   .preview(engine, width)     fast render on proxies + automatic crop
//!   .export(engine, options)    full resolution render, completion, file
//! ```

use crate::align::{self, proj, AlignOptions, LensType, PanoInfo};
use crate::crop::{self, NRect};
use crate::engine::Engine;
use crate::export::{self, Format, GPano};
use crate::fill;
use crate::imageops;
use crate::job::JobCtx;
use crate::pto::{CropLrtb, Pto};
use crate::render::{self, Blender, RenderJob};
use crate::sphere::Sphere;
use crate::motion::Lens;
use crate::video::{self, SelectOptions, TimeRange, VideoInfo};
use anyhow::{anyhow, bail, Context, Result};
use image::{DynamicImage, RgbaImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff"];

pub fn is_image(p: &Path) -> bool {
    p.extension().map(|e| IMAGE_EXTS.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    Photos { files: Vec<PathBuf> },
    Video { file: PathBuf, info: VideoInfo },
}

/// Settings of the stitching step (all optional for the user).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StitchSettings {
    pub lens: LensType,
    /// Horizontal field of view of the source images; `None` = EXIF / camera default.
    pub hfov: Option<f64>,
    /// Video only.
    pub range: TimeRange,
    pub video_step: f32,
    pub max_frames: usize,
}

impl Default for StitchSettings {
    fn default() -> Self {
        StitchSettings { lens: LensType::Rectilinear, hfov: None, range: TimeRange::default(), video_step: 0.4, max_frames: 80 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    #[default]
    Auto,
    Rectilinear,
    Cylindrical,
    Spherical,
    Panini,
    Mercator,
    Fisheye,
    LittlePlanet,
}

impl Projection {
    fn hugin(self) -> Option<i32> {
        Some(match self {
            Projection::Auto => return None,
            Projection::Rectilinear => proj::RECTILINEAR,
            Projection::Cylindrical => proj::CYLINDRICAL,
            Projection::Spherical => proj::EQUIRECTANGULAR,
            Projection::Panini => proj::PANINI,
            Projection::Mercator => proj::MERCATOR,
            Projection::Fisheye => proj::FISHEYE,
            Projection::LittlePlanet => proj::STEREOGRAPHIC,
        })
    }
}

/// How the panorama is presented: projection and orientation (degrees, applied to the aligned panorama).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct View {
    pub projection: Projection,
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preview {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Largest rectangle without empty pixels.
    pub autocrop: NRect,
    /// Same, once the holes inside the picture are filled. Equal to `autocrop`
    /// when there are none.
    pub autocrop_filled: NRect,
    /// Bounding box of the image content.
    pub bounds: NRect,
    /// Share of the canvas covered by images.
    pub coverage: f32,
    /// Low resolution coverage mask (one byte per cell: 255 = image, 0 = empty), base64.
    pub mask: String,
    pub mask_width: u32,
    pub mask_height: u32,
    pub info: PanoInfo,
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Downsamples a coverage mask: a cell is empty if any pixel in it is empty.
fn small_mask(mask: &[bool], w: u32, h: u32, max_w: u32) -> (Vec<u8>, u32, u32) {
    let mw = w.min(max_w).max(1);
    let mh = ((h as u64 * mw as u64) / w.max(1) as u64).max(1) as u32;
    let mut out = vec![255u8; (mw * mh) as usize];
    for y in 0..h {
        let my = (y as u64 * mh as u64 / h as u64) as u32;
        for x in 0..w {
            if !mask[(y * w + x) as usize] {
                let mx = (x as u64 * mw as u64 / w as u64) as u32;
                out[(my * mw + mx) as usize] = 0;
            }
        }
    }
    (out, mw, mh)
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_reference() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
        let (m, w, h) = super::small_mask(&[true, false, true, true], 2, 2, 1);
        assert_eq!((m, w, h), (vec![0], 1, 1));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FillMode {
    /// Leave empty areas transparent (PNG/TIFF) or black (JPEG).
    #[default]
    None,
    /// Smooth interpolation, instantaneous.
    /// (`ai`: in projects made before 0.5, which could ask a model instead)
    #[serde(alias = "ai")]
    Fast,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOptions {
    pub path: PathBuf,
    pub format: Format,
    pub jpeg_quality: u8,
    /// Output size relative to the optimal (100 %) size.
    pub scale: f64,
    pub crop: NRect,
    pub fill: FillMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportResult {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub filled_pixels: usize,
}

/// Root of PanoCraft's working files (`%LOCALAPPDATA%\PanoCraft\work` on Windows).
///
/// Hugin's tools are not reliable with non-ASCII paths on Windows, so when the
/// user profile path contains accents (C:\Users\Élodie\…) an ASCII location
/// is used instead (`C:\Users\Public\PanoCraft\work`).
pub fn work_root() -> PathBuf {
    if let Some(p) = std::env::var_os("PANOCRAFT_WORK") {
        return PathBuf::from(p);
    }
    let preferred = dirs::cache_dir().or_else(dirs::data_local_dir).unwrap_or_else(std::env::temp_dir).join("PanoCraft").join("work");
    if preferred.to_string_lossy().is_ascii() {
        return preferred;
    }
    let mut fallbacks: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("PUBLIC") {
        fallbacks.push(PathBuf::from(p).join("PanoCraft").join("work"));
    }
    if let Some(d) = std::env::var_os("SystemDrive") {
        fallbacks.push(PathBuf::from(format!("{}\\", d.to_string_lossy())).join("PanoCraftWork"));
    }
    fallbacks.push(std::env::temp_dir().join("PanoCraft").join("work"));
    fallbacks
        .into_iter()
        .find(|p| p.to_string_lossy().is_ascii() && std::fs::create_dir_all(p).is_ok())
        .unwrap_or(preferred)
}

/// Until 0.4, holes could be filled by a model of 200 MB, fetched on demand:
/// nothing uses it any more, its room is given back.
pub fn forget_model() {
    let Some(dir) = dirs::data_local_dir().map(|d| d.join("PanoCraft").join("models")) else { return };
    for f in ["lama_fp32.onnx", "lama_fp32.part", "lama_graph.onnx"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    // (only if empty)
    let _ = std::fs::remove_dir(dir);
}

/// Removes working folders older than `days`.
pub fn cleanup_old_projects(days: u64) {
    let Ok(rd) = std::fs::read_dir(work_root()) else { return };
    let limit = std::time::Duration::from_secs(days * 86_400);
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map_or(false, |d| d > limit);
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

static COUNTER: AtomicU64 = AtomicU64::new(0);
pub const PROXY_EDGE: u32 = 1280;

pub struct Project {
    pub dir: PathBuf,
    pub source: Source,
    /// Working copies (ASCII paths) or extracted frames, in order.
    pub images: Vec<PathBuf>,
    proxies: Vec<(String, f64)>,
    pub aligned: Option<PathBuf>,
    pub view: View,
    current: Option<PathBuf>,
    pub info: Option<PanoInfo>,
    /// Connectivity found by the alignment (kept across view changes).
    align_info: Option<PanoInfo>,
    /// Video: camera orientation (Hugin's yaw, pitch, roll) estimated for each extracted frame.
    initial: Option<Vec<[f64; 3]>>,
    /// How fast the camera turned at each frame.
    turning: Option<crate::refine::Turning>,
    /// Video: field of view of the frames (measured or assumed) and camera
    /// model of the motion analysis.
    video_lens: Option<(f64, Lens)>,
    /// Video: time (s) and tracking segment of each extracted frame.
    frame_times: Option<(Vec<f64>, Vec<usize>)>,
    /// Video: stretch of each extracted frame, and whether the camera itself
    /// recorded the orientations.
    stretches: Option<(Vec<Option<usize>>, bool)>,
    /// Video: extracted frames of plain sky, that nothing can match.
    plain: Vec<usize>,
    /// Video: extracted frames taken during a quick swing (motion blur).
    blurred: Option<Vec<bool>>,
    /// The panorama already blended, for quick changes of view.
    sphere: Option<Sphere>,
    revision: AtomicUsize,
}

/// See [`Project::assembled`].
pub(crate) struct Assembled<'a> {
    pub proxies: &'a [(String, f64)],
    pub aligned: &'a Path,
    pub current: &'a Path,
    pub info: &'a PanoInfo,
    pub align_info: &'a PanoInfo,
    pub sphere: Option<&'a Sphere>,
}

/// Horizontal field of view chosen for a video (no EXIF in videos): None to
/// measure it from the motion.
fn video_hfov(settings: &StitchSettings, info: &VideoInfo) -> Option<f64> {
    settings.hfov.map(|long_side| video::hfov_for(info, long_side))
}

impl Project {
    /// Creates a project from dropped files: one video, or several photos.
    pub fn create(engine: &Engine, files: &[PathBuf]) -> Result<Project> {
        // tools run from the working folder: relative paths would break
        // (`std::path::absolute` does not add Windows' \\?\ prefix, unlike canonicalize)
        let files: Vec<PathBuf> = files.iter().map(|f| std::path::absolute(f).unwrap_or_else(|_| f.clone())).collect();
        let files = &files[..];
        let videos: Vec<&PathBuf> = files.iter().filter(|p| video::is_video(p)).collect();
        let source = if let Some(v) = videos.first() {
            if files.len() > 1 {
                bail!("Choisissez soit une vidéo, soit des photos (pas les deux).");
            }
            let info = video::probe(engine, v)?;
            Source::Video { file: (*v).clone(), info }
        } else {
            let mut photos: Vec<PathBuf> = files.iter().filter(|p| is_image(p)).cloned().collect();
            if photos.len() < 2 {
                bail!("Ajoutez au moins deux photos (JPEG, PNG ou TIFF) ou une vidéo.");
            }
            photos.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
            Source::Photos { files: photos }
        };
        Project::empty(source)
    }

    /// A project with its working folder, nothing done yet.
    pub(crate) fn empty(source: Source) -> Result<Project> {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let dir = work_root().join(format!("p{stamp}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).with_context(|| format!("création de {}", dir.display()))?;
        Ok(Project { dir, source, images: vec![], proxies: vec![], aligned: None, view: View::default(), current: None, info: None, align_info: None, initial: None, turning: None, video_lens: None, frame_times: None, stretches: None, plain: vec![], blurred: None, sphere: None, revision: AtomicUsize::new(0) })
    }

    /// What makes an assembled panorama, to save it.
    pub(crate) fn assembled(&self) -> Option<Assembled<'_>> {
        Some(Assembled { proxies: &self.proxies, aligned: self.aligned.as_deref()?, current: self.current.as_deref()?, info: self.info.as_ref()?, align_info: self.align_info.as_ref()?, sphere: self.sphere.as_ref() })
    }

    /// The panorama of a saved project.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restore(&mut self, images: Vec<PathBuf>, proxies: Vec<(String, f64)>, aligned: PathBuf, current: PathBuf, view: View, info: PanoInfo, align_info: PanoInfo, sphere: Option<Sphere>) {
        self.images = images;
        self.proxies = proxies;
        self.aligned = Some(aligned);
        self.current = Some(current);
        self.view = view;
        self.info = Some(info);
        self.align_info = Some(align_info);
        self.sphere = sphere;
    }

    pub(crate) fn sphere_dir(&self) -> PathBuf {
        self.dir.join("sphere")
    }

    fn rev(&self) -> usize {
        self.revision.fetch_add(1, Ordering::Relaxed)
    }

    /// Copies photos to ASCII paths (Hugin tools choke on some Unicode paths on
    /// Windows) or extracts the best video frames, then builds proxies.
    pub fn prepare(&mut self, engine: &Engine, settings: &StitchSettings, ctx: &JobCtx) -> Result<()> {
        let src_dir = self.dir.join("src");
        let _ = std::fs::remove_dir_all(&src_dir);
        std::fs::create_dir_all(&src_dir)?;
        self.images = match &self.source {
            Source::Photos { files } => {
                let n = files.len();
                files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        ctx.check()?;
                        ctx.sub(0.0, 0.5).count("prepare", "Préparation des photos…", i, n, "photos");
                        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "jpg".into());
                        let dst = src_dir.join(format!("img_{i:04}.{ext}"));
                        if let Some(plain) = imageops::in_colour(f, &dst)? {
                            return Ok(plain);
                        }
                        if std::fs::hard_link(f, &dst).is_err() {
                            std::fs::copy(f, &dst).with_context(|| format!("copie de {}", f.display()))?;
                        }
                        Ok(dst)
                    })
                    .collect::<Result<Vec<_>>>()?
            }
            Source::Video { file, info } => {
                let fisheye = settings.lens == LensType::Fisheye;
                let motion = video::analyze(engine, file, info, settings.range, fisheye, video_hfov(settings, info), &ctx.sub(0.0, 0.7))?;
                let sel = video::select(&motion, SelectOptions { step: settings.video_step, max_frames: settings.max_frames })?;
                let index: Vec<usize> = sel.iter().map(|&i| motion.frames[i].index).collect();
                let times: Vec<f64> = sel.iter().map(|&i| motion.frames[i].time).collect();
                let frames = video::extract(engine, file, settings.range, &index, Some(&times), info.fps, &src_dir, &ctx.sub(0.7, 0.95))?;
                // frames come out in index order, like `sel`
                self.initial = (frames.len() == sel.len()).then(|| sel.iter().map(|&i| motion.hugin(i)).collect());
                let blur = video::motion_blurred(&motion.frames);
                self.blurred = (frames.len() == sel.len()).then(|| sel.iter().map(|&i| blur[i]).collect());
                self.video_lens = Some((motion.hfov, motion.lens));
                self.turning = (frames.len() == sel.len()).then(|| crate::refine::Turning { speed: sel.iter().map(|&i| motion.speed(i, info.fps)).collect(), sideways: info.rotation.rem_euclid(180) == 90 });
                // a new tracking segment wherever the tracking was lost between two kept frames
                let mut segments = Vec::with_capacity(sel.len());
                let mut seg = 0;
                for (k, &i) in sel.iter().enumerate() {
                    if k > 0 && !motion.recorded && motion.frames[sel[k - 1] + 1..=i].iter().any(|f| f.confidence == 0.0) {
                        seg += 1;
                    }
                    segments.push(seg);
                }
                let t: Vec<f64> = sel.iter().map(|&i| { let f = &motion.frames[i]; if f.time.is_finite() { f.time } else { f.index as f64 / info.fps.max(1.0) } }).collect();
                self.frame_times = (frames.len() == sel.len()).then_some((t, segments));
                self.stretches = (frames.len() == sel.len()).then(|| (sel.iter().map(|&i| motion.frames[i].stretch).collect(), motion.recorded));
                self.plain = if frames.len() == sel.len() { (0..sel.len()).filter(|&k| motion.frames[sel[k]].plain()).collect() } else { vec![] };
                frames
            }
        };
        // proxies for fast previews
        let proxy_dir = self.dir.join("proxy");
        std::fs::create_dir_all(&proxy_dir)?;
        let done = AtomicUsize::new(0);
        let n = self.images.len();
        let (stage, base) = if matches!(self.source, Source::Video { .. }) { ("extract", 0.95) } else { ("prepare", 0.5) };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(crate::merge::threads(&self.images, 8.0)).build()?;
        self.proxies = pool.install(|| self
            .images
            .par_iter()
            .enumerate()
            .map(|(i, img)| -> Result<(String, f64)> {
                let dst = proxy_dir.join(format!("prx_{i:04}.jpg"));
                let s = imageops::make_proxy(img, &dst, PROXY_EDGE)?;
                let k = done.fetch_add(1, Ordering::Relaxed) + 1;
                ctx.sub(base, 1.0).count(stage, "Préparation des aperçus…", k, n, "images");
                Ok(if s < 1.0 { (dst.to_string_lossy().into_owned(), s) } else { (img.to_string_lossy().into_owned(), 1.0) })
            })
            .collect::<Result<Vec<_>>>())?;
        ctx.check()
    }

    pub fn align(&mut self, engine: &Engine, settings: &StitchSettings, ctx: &JobCtx) -> Result<PanoInfo> {
        if self.images.is_empty() {
            bail!("projet non préparé");
        }
        let (sequential, hfov) = match &self.source {
            Source::Photos { .. } => (false, settings.hfov),
            Source::Video { info, .. } => (true, self.video_lens.map(|l| l.0).or_else(|| video_hfov(settings, info)).or(Some(video::hfov_for(info, video::PHONE_VIDEO_HFOV)))),
        };
        let initial = if sequential { self.initial.clone() } else { None };
        let unreliable: Vec<usize> = match (&self.blurred, sequential) {
            (Some(b), true) => (0..b.len()).filter(|&i| b[i] || self.plain.contains(&i)).collect(),
            _ => vec![],
        };
        let (times, segments) = if sequential { self.frame_times.clone().unwrap_or_default() } else { Default::default() };
        let (stretches, recorded) = if sequential { self.stretches.clone().unwrap_or_default() } else { Default::default() };
        let opts = AlignOptions { sequential, lens: settings.lens, hfov, celeste: true, initial, unreliable, times, segments, stretches, recorded, turning: self.turning.clone() };
        let (pto, mut info, straight) = align::align(engine, &self.dir.join("align"), &self.images, &opts, ctx)?;
        self.take_straight(&straight)?;
        // video: blurred frames already shown by sharp ones are not rendered
        if let (Some((_, lens)), Some(blur)) = (&self.video_lens, &self.blurred) {
            let aligned = Pto::load(&pto)?;
            let cams: Vec<crate::rot::M3> = (0..aligned.image_count())
                .map(|i| crate::rot::from_hugin(aligned.image_f64(i, "y").unwrap_or(0.0), aligned.image_f64(i, "p").unwrap_or(0.0), aligned.image_f64(i, "r").unwrap_or(0.0)))
                .collect();
            let skip = video::redundant_blurry(&cams, blur, lens);
            if skip.len() < info.used_images.len() {
                info.used_images.retain(|i| !skip.contains(i));
            }
        }
        if recorded {
            // plain sky a few degrees off shows nowhere: not worth a warning
            info.approx_images.retain(|i| !self.plain.contains(i));
        }
        self.sphere = None;
        self.aligned = Some(pto.clone());
        self.current = Some(pto);
        self.view = View::default();
        self.info = Some(info.clone());
        self.align_info = Some(info.clone());
        Ok(info)
    }

    /// The pictures that were straightened replace those they come from.
    fn take_straight(&mut self, straight: &[Option<PathBuf>]) -> Result<()> {
        let changed: Vec<usize> = (0..self.images.len()).filter(|&i| straight.get(i).is_some_and(Option::is_some)).collect();
        for &i in &changed {
            let Some(new) = &straight[i] else { continue };
            if std::env::var_os("PANOCRAFT_VERBOSE").is_none() {
                let _ = std::fs::remove_file(&self.images[i]);
            }
            self.images[i] = new.clone();
        }
        let proxy_dir = self.dir.join("proxy");
        let pool = rayon::ThreadPoolBuilder::new().num_threads(crate::merge::threads(&self.images, 8.0)).build()?;
        let fresh = pool.install(|| changed
            .par_iter()
            .map(|&i| {
                let dst = proxy_dir.join(format!("prx_{i:04}.jpg"));
                let s = imageops::make_proxy(&self.images[i], &dst, PROXY_EDGE)?;
                Ok(if s < 1.0 { (dst.to_string_lossy().into_owned(), s) } else { (self.images[i].to_string_lossy().into_owned(), 1.0) })
            })
            .collect::<Result<Vec<_>>>())?;
        for (i, p) in changed.into_iter().zip(fresh) {
            self.proxies[i] = p;
        }
        // (what they were corrected for is no longer in them)
        self.turning = None;
        Ok(())
    }

    pub fn current_pto(&self) -> Result<Pto> {
        Pto::load(self.current.as_ref().ok_or_else(|| anyhow!("panorama non assemblé"))?)
    }

    /// Path of the current Hugin project (for "Open in Hugin").
    pub fn current_pto_path(&self) -> Option<&Path> {
        self.current.as_deref()
    }

    /// Applies a projection/orientation to the aligned panorama.
    pub fn set_view(&mut self, engine: &Engine, view: View, ctx: &JobCtx) -> Result<PanoInfo> {
        let aligned = self.aligned.clone().ok_or_else(|| anyhow!("panorama non assemblé"))?;
        let base = align::info_of(&Pto::load(&aligned)?)?;
        let dir = self.dir.join("align");
        let r = self.rev();
        let mut a: Vec<String> = vec![];
        let target = view.projection.hugin();
        if view.projection == Projection::Rectilinear && base.hfov > 150.0 {
            bail!("Ce panorama est trop large ({:.0}°) pour la projection plane : choisissez Cylindrique ou Panini.", base.hfov);
        }
        if let Some(p) = target {
            a.push(format!("--projection={p}"));
        }
        let (mut y, mut p, rr) = (view.yaw, view.pitch, view.roll);
        if view.projection == Projection::LittlePlanet {
            p += 90.0;
        }
        if y.abs() > 1e-6 || p.abs() > 1e-6 || rr.abs() > 1e-6 {
            y = (y + 180.0).rem_euclid(360.0) - 180.0;
            a.push(format!("--rotate={y:.4},{p:.4},{rr:.4}"));
        }
        if a.is_empty() {
            self.current = Some(aligned.clone());
        } else {
            if view.projection == Projection::LittlePlanet {
                a.push("--fov=270x270".into());
            } else if !(base.is360 && matches!(view.projection, Projection::Auto | Projection::Spherical | Projection::Cylindrical)) {
                a.push("--fov=AUTO".into());
            }
            a.push("--canvas=AUTO".into());
            let out = dir.join(format!("view_{r}.pto"));
            a.push("-o".into());
            a.push(out.to_string_lossy().into_owned());
            a.push(aligned.to_string_lossy().into_owned());
            engine.run("pano_modify", &a, &dir, ctx, &mut |_| {})?;
            let mut pto = Pto::load(&out)?;
            pto.set_crop(None);
            pto.save(&out)?;
            let snapped = if view.projection == Projection::LittlePlanet { out } else { align::snap_360(engine, &dir, &out, ctx)? };
            // flat views of a wide scene stretch without limit towards the edges: cap them
            let mut pto = Pto::load(&snapped)?;
            let widest = match pto.projection() {
                proj::RECTILINEAR => Some((140.0, 140)),
                proj::PANINI => Some((220.0, 200)),
                _ => None,
            };
            if let Some((_, cap)) = widest.filter(|w| pto.hfov() > w.0) {
                let capped = dir.join(format!("view_{r}_cap.pto"));
                engine.run("pano_modify", &[format!("--fov={cap}"), "--canvas=AUTO".into(), "-o".into(), capped.to_string_lossy().into_owned(), snapped.to_string_lossy().into_owned()], &dir, ctx, &mut |_| {})?;
                pto = Pto::load(&capped)?;
            }
            if pto.projection() == proj::PANINI {
                // so do the zenith and the nadir of a sphere, upwards and downwards
                let (w, h) = pto.canvas();
                pto.set_canvas(w, h.min(w * 3 / 4));
            }
            if view.projection == Projection::LittlePlanet {
                // round: as tall as wide, whatever the shape of the panorama;
                // at that size the horizon is as sharp as in the full panorama
                let side = pto.canvas().0.min(8192);
                pto.set_canvas(side, side);
            }
            // keep outputs reasonable (huge canvases come from extreme projections)
            align::cap_canvas(&mut pto, align::MAX_CANVAS_PIXELS);
            let path = dir.join(format!("view_{r}_final.pto"));
            pto.save(&path)?;
            self.current = Some(path);
        }
        // keep the connectivity information of the alignment
        let mut info = align::info_of(&self.current_pto()?)?;
        let base = self.align_info.clone().unwrap_or(base);
        info.used_images = base.used_images;
        info.unconnected_images = base.unconnected_images;
        info.approx_images = base.approx_images;
        self.view = view;
        self.info = Some(info.clone());
        Ok(info)
    }

    fn used_images(&self) -> Vec<usize> {
        self.info.as_ref().map(|i| i.used_images.clone()).unwrap_or_default()
    }

    /// Blends the panorama once for all, so that the previews of its other views
    /// come quickly. Without it they are rendered from the images.
    pub fn prepare_views(&mut self, engine: &Engine, max_width: u32, ctx: &JobCtx) -> Result<()> {
        let info = self.align_info.clone().ok_or_else(|| anyhow!("panorama non assemblé"))?;
        let aligned = Pto::load(self.aligned.as_ref().ok_or_else(|| anyhow!("panorama non assemblé"))?)?;
        let pto = aligned.with_proxies(&self.proxies);
        self.sphere = Some(Sphere::build(engine, &self.sphere_dir(), &pto, &info.used_images, info.hfov, info.vfov, max_width, ctx)?);
        Ok(())
    }

    fn preview_image(&self, engine: &Engine, pto: &Pto, is360: bool, ctx: &JobCtx) -> Result<RgbaImage> {
        if let (Some(s), Some(aligned)) = (&self.sphere, &self.aligned) {
            ctx.report("preview", "Calcul de l'aperçu…", 0.0);
            match Pto::load(aligned).and_then(|a| s.show(engine, &self.sphere_dir(), &a, pto, ctx)) {
                Ok(img) => return Ok(img),
                Err(e) if crate::job::is_cancelled(&e) => return Err(e),
                Err(_) => {} // from the images, then
            }
        }
        let job = RenderJob { pto, images: &self.used_images(), blender: Blender::Fast, wrap: is360, dir: &self.dir.join("preview") };
        Ok(render::render(engine, &job, ctx)?.to_rgba8())
    }

    /// Renders a quick preview about `max_width` wide.
    pub fn preview(&self, engine: &Engine, max_width: u32, ctx: &JobCtx) -> Result<Preview> {
        let info = self.info.clone().ok_or_else(|| anyhow!("panorama non assemblé"))?;
        let mut pto = self.current_pto()?.with_proxies(&self.proxies);
        let (w, h) = pto.canvas();
        let s = (max_width as f64 / w.max(1) as f64).min(1.0);
        let (pw, ph) = (((w as f64 * s).round() as u32).max(16), ((h as f64 * s).round() as u32).max(16));
        pto.set_canvas(pw, ph);
        pto.set_crop(None);
        let dir = self.dir.join("preview");
        std::fs::create_dir_all(&dir)?;
        let img = self.preview_image(engine, &pto, info.is360, ctx)?;
        let mask = imageops::valid_mask(&img, 255);
        let coverage = mask.iter().filter(|&&b| b).count() as f32 / mask.len().max(1) as f32;
        let full = crop::PxRect { x: 0, y: 0, w: pw, h: ph };
        // inset a little (the mask comes from a low resolution render), except along canvas borders
        let margin = if self.sphere.is_some() { 2 } else { 1 };
        let largest = |mask: &[bool]| crop::largest_valid_rect(mask, pw, ph).map(|r| crop::inset(r, margin, pw, ph)).unwrap_or(full);
        let auto = largest(&mask);
        let mut closed = mask.clone();
        let auto_filled = if crop::close_holes(&mut closed, pw, ph, info.is360) > 0 { largest(&closed) } else { auto };
        let bounds = crop::content_bounds(&mask, pw, ph).unwrap_or(crop::PxRect { x: 0, y: 0, w: pw, h: ph });
        let path = dir.join(format!("preview_{}.png", self.rev()));
        img.save(&path)?;
        let (small, mask_width, mask_height) = small_mask(&imageops::valid_mask(&img, 200), pw, ph, 400);
        Ok(Preview {
            path,
            width: pw,
            height: ph,
            autocrop: NRect::from_px(auto, pw, ph),
            autocrop_filled: NRect::from_px(auto_filled, pw, ph),
            bounds: NRect::from_px(bounds, pw, ph),
            coverage,
            mask: base64(&small),
            mask_width,
            mask_height,
            info,
        })
    }

    /// Completes the empty areas of a preview inside `crop`; returns the PNG of the cropped result.
    pub fn preview_fill(&self, preview: &Preview, crop: NRect, ctx: &JobCtx) -> Result<PathBuf> {
        let img = image::open(&preview.path)?.to_rgba8();
        let r = crop.to_px(img.width(), img.height());
        let mut sub = image::imageops::crop_imm(&img, r.x, r.y, r.w, r.h).to_image();
        fill::fill(&mut sub, preview.info.is360 && crop.is_full_width(), ctx)?;
        let path = self.dir.join("preview").join(format!("fill_{}.png", self.rev()));
        sub.save(&path)?;
        Ok(path)
    }

    /// Optimal (100 %) output size of the current view.
    pub fn full_size(&self) -> Result<(u32, u32)> {
        Ok(self.current_pto()?.canvas())
    }

    /// Renders at full quality, completes empty areas if asked, writes the file.
    pub fn export(&self, engine: &Engine, opts: &ExportOptions, ctx: &JobCtx) -> Result<ExportResult> {
        let info = self.info.clone().ok_or_else(|| anyhow!("panorama non assemblé"))?;
        let mut pto = self.current_pto()?;
        let (w, h) = pto.canvas();
        let s = opts.scale.clamp(0.05, 1.0);
        let (cw, ch) = (((w as f64) * s).round().max(16.0) as u32, ((h as f64) * s).round().max(16.0) as u32);
        pto.set_canvas(cw, ch);
        let r = opts.crop.to_px(cw, ch);
        let full = r.x == 0 && r.y == 0 && r.w == cw && r.h == ch;
        pto.set_crop(if full { None } else { Some(CropLrtb { left: r.x as i64, right: (r.x + r.w) as i64, top: r.y as i64, bottom: (r.y + r.h) as i64 }) });
        let full_width = opts.crop.is_full_width();
        let wrap = info.is360 && full_width;
        let has_fill = opts.fill != FillMode::None;
        // shares of the time
        let (w_render, w_fill) = match opts.fill {
            FillMode::None => (0.93, 0.93),
            FillMode::Fast => (0.88, 0.93),
        };
        let canvas = render::render(
            engine,
            &RenderJob { pto: &pto, images: &self.used_images(), blender: Blender::Quality, wrap, dir: &self.dir.join("export") },
            &ctx.sub(0.0, w_render),
        )?;
        let mut img = canvas.img;
        let mut filled = 0;
        if has_fill {
            let fctx = ctx.sub(w_render, w_fill);
            img = match img {
                DynamicImage::ImageRgba16(mut img16) => {
                    let mut rgba8: RgbaImage = DynamicImage::ImageRgba16(img16.clone()).to_rgba8();
                    let holes: Vec<bool> = rgba8.pixels().map(|p| p[3] < 250).collect();
                    filled = fill::fill(&mut rgba8, wrap, &fctx)?;
                    // write the completed pixels back at 16 bits
                    for (i, (p16, p8)) in img16.pixels_mut().zip(rgba8.pixels()).enumerate() {
                        if holes[i] || p16[3] < 65535 {
                            for k in 0..3 {
                                p16[k] = p8[k] as u16 * 257;
                            }
                            p16[3] = 65535;
                        }
                    }
                    DynamicImage::ImageRgba16(img16)
                }
                other => {
                    let mut rgba8 = other.to_rgba8();
                    filled = fill::fill(&mut rgba8, wrap, &fctx)?;
                    DynamicImage::ImageRgba8(rgba8)
                }
            };
        }
        let gpano = (info.projection == proj::EQUIRECTANGULAR && info.is360 && full_width).then(|| {
            // the canvas is centred on the horizon: place it on the full 2:1 sphere
            let full_h = cw / 2;
            let top = ((full_h as i64 - ch as i64) / 2).max(0) as u32 + r.y;
            GPano { full_width: cw, full_height: full_h, left: r.x, top, width: r.w, height: r.h }
        });
        export::save(&img, &opts.path, opts.format, opts.jpeg_quality, gpano, &ctx.sub(w_fill, 1.0))?;
        ctx.report("save", "Panorama enregistré", 1.0);
        Ok(ExportResult { path: opts.path.clone(), width: img.width(), height: img.height(), filled_pixels: filled })
    }

    /// Deletes the working folder.
    pub fn discard(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
