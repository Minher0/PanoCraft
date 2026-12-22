//! Rendering: nona (remap) + enblend/verdandi (blend), and reading the result
//! back into a full-canvas RGBA image.

use crate::blend;
use crate::engine::Engine;
use crate::imageops::{self, Canvas};
use crate::job::JobCtx;
use crate::mend;
use crate::pto::{CropLrtb, Pto};
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blender {
    /// Own quick blender, used for previews (falls back to verdandi).
    Fast,
    /// enblend: multi-resolution seams, used for exports (falls back to verdandi).
    Quality,
}

/// With more images than this, enblend's graph-cut seams get very slow (minutes
/// for a video) for no visible gain: its older seams are used, which also keep
/// to the middle of the images, where they are sharpest.
const MANY_LAYERS: usize = 12;

pub struct RenderJob<'a> {
    /// Project to render (canvas size, projection, crop are taken from it).
    pub pto: &'a Pto,
    /// Images to render (main connected group).
    pub images: &'a [usize],
    pub blender: Blender,
    /// Seamless left/right border (360° panoramas).
    pub wrap: bool,
    /// Working directory for the intermediate layers.
    pub dir: &'a Path,
}

/// Renders the project and returns the blended image placed on its canvas
/// (or on its crop rectangle when the project has an `S` crop).
pub fn render(engine: &Engine, job: &RenderJob, ctx: &JobCtx) -> Result<Canvas> {
    std::fs::create_dir_all(job.dir)?;
    for e in std::fs::read_dir(job.dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("layer") || name.starts_with("blend") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mut pto = job.pto.clone();
    pto.set_output_format("TIFF_m c:LZW r:CROP");
    let (cw, ch) = pto.canvas();
    let crop = pto.crop().unwrap_or(CropLrtb { left: 0, right: cw as i64, top: 0, bottom: ch as i64 });

    // nona: one remapped layer per image
    let w_project = if job.blender == Blender::Fast { 0.7 } else { 0.22 };
    project_images(engine, job.dir, &pto, job.images, &ctx.sub(0.0, w_project))?;
    let layers = layers(job.dir)?;
    if layers.is_empty() {
        bail!("Aucune image n'est visible dans le cadre choisi.");
    }

    if std::env::var_os("PANOCRAFT_ENBLEND").is_none() {
        // (what follows is the way out should this one fail)
        match crate::merge::merge(&layers, crop, job.wrap, &ctx.sub(w_project, 1.0)) {
            Ok(img) => {
                for l in &layers {
                    let _ = std::fs::remove_file(l);
                }
                ctx.report("blend", "Fusion des images…", 1.0);
                return Ok(Canvas { img, x: crop.left, y: crop.top });
            }
            Err(e) if crate::job::is_cancelled(&e) => return Err(e),
            Err(e) => eprintln!("fusion : {e:#}"),
        }
    }
    let out = job.dir.join("blend.tif");
    if job.blender == Blender::Fast {
        let bctx = ctx.sub(w_project, 1.0);
        bctx.report("blend", "Fusion des images…", 0.0);
        if let Ok(all) = blend::blend_files(&layers, cw, ch, job.wrap, &|k| bctx.count("blend", "Fusion des images…", k, layers.len(), "images")) {
            ctx.check()?;
            let (x, y) = (crop.left.clamp(0, cw as i64), crop.top.clamp(0, ch as i64));
            let (w, h) = ((crop.right.min(cw as i64) - x).max(1) as u32, (crop.bottom.min(ch as i64) - y).max(1) as u32);
            let img = if (w, h) == (cw, ch) { all } else { image::imageops::crop_imm(&all, x as u32, y as u32, w, h).to_image() };
            for l in &layers {
                let _ = std::fs::remove_file(l);
            }
            ctx.report("blend", "Fusion des images…", 1.0);
            return Ok(Canvas { img: image::DynamicImage::ImageRgba8(img), x, y });
        }
    }
    let layer_names: Vec<String> = layers.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    let bctx = ctx.sub(w_project, 0.95);
    // Graph-cut seams follow the pictures best but, now and then, one of them is
    // absurd and leaves a wide black hole. The older seams never do: the images
    // are then blended again with them.
    let quality = job.blender == Blender::Quality;
    let mut old_seams = layers.len() > MANY_LAYERS;
    let canvas = loop {
        if layers.len() == 1 {
            std::fs::copy(&layers[0], &out)?;
        } else if !(quality && enblend(engine, job, &layer_names, old_seams, &out, &bctx)?) {
            bctx.report("blend", "Fusion des images…", 0.0);
            let mut a = vec!["--compression=LZW".to_string(), "--output=blend.tif".into()];
            if job.wrap {
                a.insert(0, "-w".into());
            }
            a.extend(layer_names.iter().cloned());
            engine.run("verdandi", &a, job.dir, &bctx, &mut |_| {})?;
        }
        ctx.report("blend", "Vérification des raccords…", 0.95);
        let mut canvas = imageops::read_positioned_tiff(&out, crop)?;
        if layers.len() > 1 {
            let retry = quality && !old_seams;
            // a hole left is no reason to lose the panorama
            let found = mend::mend(&mut canvas, &layers, retry, &|k| ctx.sub(0.95, 1.0).count("blend", "Vérification des raccords…", k, layers.len(), "images"));
            ctx.check()?;
            if let Ok(mend::Outcome::BadSeam) = found {
                old_seams = true;
                let _ = std::fs::remove_file(&out);
                continue;
            }
        }
        break canvas;
    };
    for l in &layers {
        let _ = std::fs::remove_file(l);
    }
    let _ = std::fs::remove_file(&out);
    ctx.report("blend", "Fusion des images…", 1.0);
    Ok(canvas)
}

/// Blends the layers with enblend into `out`. False when it gives up (for
/// instance "excessive image overlap"): verdandi copes with it.
fn enblend(engine: &Engine, job: &RenderJob, layers: &[String], old_seams: bool, out: &Path, ctx: &JobCtx) -> Result<bool> {
    ctx.report("blend", "Fusion des images…", 0.0);
    let mut a = vec!["--compression=LZW".to_string(), "-o".into(), "blend.tif".into()];
    if job.wrap {
        a.insert(0, "-w".into());
    }
    if old_seams {
        a.insert(0, "--primary-seam-generator=nearest-feature-transform".into());
    }
    a.extend(layers.iter().cloned());
    let mut loaded = 0usize;
    let done = engine.run("enblend", &a, job.dir, ctx, &mut |l| {
        if l.contains("loading next image") {
            // blending the one just loaded starts now
            ctx.count("blend", "Fusion des images…", loaded, layers.len(), "images");
            loaded += 1;
        } else if l.contains("writing final output") {
            ctx.report("blend", "Écriture du panorama…", 1.0);
        }
    });
    match done {
        Ok(()) => Ok(out.is_file()),
        Err(e) if crate::job::is_cancelled(&e) => Err(e),
        Err(_) => Ok(false),
    }
}

/// The files written by [`project_images`], in order.
pub(crate) fn layers(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut layers: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.starts_with("layer") && n.ends_with(".tif")
        })
        .collect();
    layers.sort();
    Ok(layers)
}

/// Runs nona on `images` of the project `pto`: `layerP_NNNN.tif` in `dir` for
/// each one seen on the canvas. The images do not depend on each other: they
/// are shared between a few processes (nona reads and writes its files with
/// one thread), each with a project of its own (with nona's option to choose
/// images, one outside of the canvas is an error).
pub(crate) fn project_images(engine: &Engine, dir: &Path, pto: &Pto, images: &[usize], ctx: &JobCtx) -> Result<()> {
    const LABEL: &str = "Projection des images…";
    ctx.count("project", LABEL, 0, images.len(), "images");
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
    let parts = (images.len() / 4).min(cores / 2).clamp(1, 4);
    let done = AtomicUsize::new(0);
    std::thread::scope(|s| {
        let runs: Vec<_> = (0..parts)
            .map(|k| {
                let (done, ctx) = (&done, &ctx);
                s.spawn(move || {
                    // neighbours together: the layers stay in the order of the images
                    let mine = &images[k * images.len() / parts..(k + 1) * images.len() / parts];
                    let (name, prefix) = (format!("render{k}.pto"), format!("layer{k}_"));
                    pto.only(mine).save(&dir.join(&name))?;
                    let a = ["-v", "-m", "TIFF_m", "-z", "LZW", "-o", &prefix, &name];
                    engine.run("nona", &a, dir, ctx, &mut |l| {
                        // the image is remapped, only its file remains to be written
                        if l.starts_with("saving") {
                            let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                            ctx.count("project", LABEL, d, images.len(), "images");
                        }
                    })
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap_or_else(|_| Err(anyhow!("nona interrompu")))).collect::<Result<Vec<()>>>()
    })?;
    ctx.report("project", LABEL, 1.0);
    Ok(())
}
