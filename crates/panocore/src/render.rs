//! Rendering: nona (remap) + enblend/verdandi (blend), and reading the result
//! back into a full-canvas RGBA image.

use crate::blend;
use crate::engine::Engine;
use crate::imageops::{self, Canvas};
use crate::job::JobCtx;
use crate::mend;
use crate::pto::{CropLrtb, Pto};
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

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
    let pto_path = job.dir.join("render.pto");
    pto.save(&pto_path)?;

    // nona: one remapped layer per image
    ctx.report("render", "Projection des images…", 0.0);
    let mut a: Vec<String> = vec!["-m".into(), "TIFF_m".into(), "-z".into(), "LZW".into(), "-o".into(), "layer".into()];
    for i in job.images {
        a.push("-i".into());
        a.push(i.to_string());
    }
    a.push("render.pto".into());
    engine.run("nona", &a, job.dir, &ctx.sub(0.0, 0.5), &mut |_| {})?;
    ctx.report("render", "Projection des images…", 0.5);
    let mut layers: Vec<PathBuf> = std::fs::read_dir(job.dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.starts_with("layer") && n.ends_with(".tif")
        })
        .collect();
    layers.sort();
    if layers.is_empty() {
        bail!("Aucune image n'est visible dans le cadre choisi.");
    }

    let out = job.dir.join("blend.tif");
    if job.blender == Blender::Fast {
        ctx.report("blend", "Fusion des images…", 0.5);
        if let Ok(all) = blend::blend_files(&layers, cw, ch, job.wrap) {
            ctx.check()?;
            let (x, y) = (crop.left.clamp(0, cw as i64), crop.top.clamp(0, ch as i64));
            let (w, h) = ((crop.right.min(cw as i64) - x).max(1) as u32, (crop.bottom.min(ch as i64) - y).max(1) as u32);
            let img = if (w, h) == (cw, ch) { all } else { image::imageops::crop_imm(&all, x as u32, y as u32, w, h).to_image() };
            for l in &layers {
                let _ = std::fs::remove_file(l);
            }
            ctx.report("render", "Rendu terminé", 1.0);
            return Ok(Canvas { img: image::DynamicImage::ImageRgba8(img), x, y });
        }
    }
    let layer_names: Vec<String> = layers.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    let bctx = ctx.sub(0.5, 0.95);
    if layers.len() == 1 {
        std::fs::copy(&layers[0], &out)?;
    } else {
        let mut ok = false;
        if job.blender == Blender::Quality {
            bctx.report("blend", "Fusion des images…", 0.0);
            let mut a = vec!["--compression=LZW".to_string(), "-o".into(), "blend.tif".into()];
            if job.wrap {
                a.insert(0, "-w".into());
            }
            if layers.len() > MANY_LAYERS {
                a.insert(0, "--primary-seam-generator=nearest-feature-transform".into());
            }
            a.extend(layer_names.iter().cloned());
            let mut loaded = 0f32;
            match engine.run("enblend", &a, job.dir, &bctx, &mut |l| {
                if l.contains("loading next image") {
                    loaded += 1.0;
                    bctx.report("blend", "Fusion des images…", loaded / layers.len() as f32);
                }
            }) {
                Ok(()) => ok = out.is_file(),
                Err(e) if crate::job::is_cancelled(&e) => return Err(e),
                Err(_) => {} // e.g. "excessive image overlap": verdandi copes with it
            }
        }
        if !ok {
            bctx.report("blend", "Fusion des images…", 0.0);
            let mut a = vec!["--compression=LZW".to_string(), "--output=blend.tif".into()];
            if job.wrap {
                a.insert(0, "-w".into());
            }
            a.extend(layer_names.iter().cloned());
            engine.run("verdandi", &a, job.dir, &bctx, &mut |_| {})?;
        }
    }
    ctx.report("render", "Lecture du résultat…", 0.96);
    let mut canvas = imageops::read_positioned_tiff(&out, crop)?;
    if layers.len() > 1 {
        // a hole left is no reason to lose the panorama
        let _ = mend::mend(&mut canvas, &layers);
        ctx.check()?;
    }
    for l in &layers {
        let _ = std::fs::remove_file(l);
    }
    let _ = std::fs::remove_file(&out);
    ctx.report("render", "Rendu terminé", 1.0);
    Ok(canvas)
}
