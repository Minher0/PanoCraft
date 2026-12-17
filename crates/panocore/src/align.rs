//! Automatic alignment: drives Hugin's assistant tool chain.
//!
//! pto_gen → cpfind → cpclean → linefind → autooptimiser → (2nd pass for
//! sequences: cpfind --prealigned → cpclean → autooptimiser) → pano_modify.

use crate::engine::Engine;
use crate::job::JobCtx;
use crate::pto::Pto;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Lens model of the source images (maps to `pto_gen -p`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LensType {
    #[default]
    Rectilinear,
    /// Full-frame fisheye (action cams, phone "0.5x" lenses without correction).
    Fisheye,
}

impl LensType {
    fn pto_gen_code(self) -> u32 {
        match self {
            LensType::Rectilinear => 0,
            LensType::Fisheye => 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignOptions {
    /// Images are consecutive frames of a sweep (video): match neighbours only, then close loops.
    pub sequential: bool,
    pub lens: LensType,
    /// Horizontal field of view to assume when the files have no usable EXIF focal length.
    pub hfov: Option<f64>,
    /// Remove control points on clouds/sky (Celeste).
    pub celeste: bool,
}

impl Default for AlignOptions {
    fn default() -> Self {
        AlignOptions { sequential: false, lens: LensType::Rectilinear, hfov: None, celeste: true }
    }
}

/// Summary of a panorama project, sent to the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanoInfo {
    pub projection: i32,
    pub hfov: f64,
    pub vfov: f64,
    pub width: u32,
    pub height: u32,
    /// Covers the full 360° horizontally (seamless left/right wrap).
    pub is360: bool,
    /// Covers 360°×180° (full sphere, equirectangular).
    pub full_sphere: bool,
    pub image_count: usize,
    /// Images of the main connected group: the only ones rendered.
    pub used_images: Vec<usize>,
    /// Images that could not be linked to the main group.
    pub unconnected_images: Vec<usize>,
    pub control_points: usize,
}

/// Hugin projection numbers used by PanoCraft.
pub mod proj {
    pub const RECTILINEAR: i32 = 0;
    pub const CYLINDRICAL: i32 = 1;
    pub const EQUIRECTANGULAR: i32 = 2;
    pub const FISHEYE: i32 = 3;
    pub const STEREOGRAPHIC: i32 = 4;
    pub const MERCATOR: i32 = 5;
    pub const PANINI: i32 = 12;
    pub const ARCHITECTURAL: i32 = 13;
}

fn args(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Runs cpfind, reporting progress from its "Analyzing image…" / "Found N matches" lines.
fn run_cpfind(engine: &Engine, dir: &Path, extra: &[String], input: &str, output: &str, n_images: usize, ctx: &JobCtx) -> Result<()> {
    let mut a = extra.to_vec();
    a.extend(args(&["-o", output, input]));
    let expected_pairs = (n_images.max(2) * 2) as f32;
    let (mut analyzed, mut pairs) = (0usize, 0usize);
    ctx.report("match", "Recherche des points communs…", 0.0);
    engine.run("cpfind", &a, dir, ctx, &mut |l| {
        if l.contains("Analyzing image") {
            analyzed += 1;
        } else if l.contains("Found") && l.contains("matches") {
            pairs += 1;
        } else {
            return;
        }
        let p = 0.5 * analyzed as f32 / n_images.max(1) as f32 + 0.5 * (pairs as f32 / expected_pairs).min(0.95);
        ctx.report("match", "Recherche des points communs…", p);
    })
}

fn optimise(engine: &Engine, dir: &Path, input: &str, output: &str, ctx: &JobCtx) -> Result<()> {
    ctx.report("optimize", "Alignement des images…", 0.0);
    let mut it = 0f32;
    engine.run("autooptimiser", &args(&["-a", "-m", "-l", "-s", "-o", output, input]), dir, ctx, &mut |l| {
        if l.starts_with("Iteration") {
            it += 1.0;
            ctx.report("optimize", "Alignement des images…", 1.0 - 1.0 / (1.0 + it / 60.0));
        }
    })
}

/// Aligns `images` and writes the result to `<dir>/aligned.pto`.
pub fn align(engine: &Engine, dir: &Path, images: &[PathBuf], opts: &AlignOptions, ctx: &JobCtx) -> Result<(PathBuf, PanoInfo)> {
    if images.len() < 2 {
        bail!("Il faut au moins deux images pour créer un panorama.");
    }
    std::fs::create_dir_all(dir)?;
    let n = images.len();

    // 1. project
    ctx.report("match", "Lecture des images…", 0.0);
    let mut a = vec!["-o".to_string(), "p0.pto".into(), "-p".into(), opts.lens.pto_gen_code().to_string()];
    if let Some(f) = opts.hfov {
        a.push("-f".into());
        a.push(format!("{f:.3}"));
    }
    a.extend(images.iter().map(|p| p.to_string_lossy().into_owned()));
    engine.run("pto_gen", &a, dir, ctx, &mut |_| {})?;
    ensure_fov(&dir.join("p0.pto"), opts)?;

    // 2. control points, with a more thorough retry when images stay unconnected
    let base = if opts.sequential {
        args(&["--linearmatch", "--linearmatchlen=3"])
    } else {
        args(&["--multirow"])
    };
    let mut cp = base.clone();
    if opts.celeste {
        cp.push("--celeste".into());
    }
    let (w_cp, w_opt) = if opts.sequential { (0.35, 0.5) } else { (0.6, 0.85) };
    run_cpfind(engine, dir, &cp, "p0.pto", "p1.pto", n, &ctx.sub(0.02, w_cp))?;
    let mut groups = Pto::load(&dir.join("p1.pto"))?.connected_groups();
    if groups.len() > 1 {
        let mut retry = base;
        retry.extend(args(&["--fullscale", "--sieve1size=200", "--ransaciter=2000"]));
        if opts.sequential {
            retry = args(&["--linearmatch", "--linearmatchlen=5", "--fullscale", "--sieve1size=200"]);
        }
        run_cpfind(engine, dir, &retry, "p0.pto", "p1b.pto", n, &ctx.sub(w_cp, w_cp + 0.05))?;
        let g2 = Pto::load(&dir.join("p1b.pto"))?.connected_groups();
        if g2[0].len() > groups[0].len() || (g2[0].len() == groups[0].len() && g2.len() < groups.len()) {
            std::fs::rename(dir.join("p1b.pto"), dir.join("p1.pto"))?;
            groups = g2;
        }
    }
    if groups[0].len() < 2 {
        bail!("Aucune correspondance trouvée entre les images : vérifiez qu'elles se chevauchent (30 % minimum).");
    }

    // 3. clean + verticals + optimise
    ctx.check()?;
    engine.run("cpclean", &args(&["-o", "p2.pto", "p1.pto"]), dir, ctx, &mut |_| {})?;
    ctx.report("optimize", "Détection des verticales…", w_cp + 0.05);
    if engine.run("linefind", &args(&["-o", "p3.pto", "p2.pto"]), dir, ctx, &mut |_| {}).is_err() {
        std::fs::copy(dir.join("p2.pto"), dir.join("p3.pto"))?;
    }
    optimise(engine, dir, "p3.pto", "p4.pto", &ctx.sub(w_cp + 0.05, w_opt))?;

    // 4. sequences: now that frames are roughly placed, match every overlapping
    //    pair (closes 360° loops and links rows), then optimise again.
    let mut last = "p4.pto";
    if opts.sequential {
        let ok = run_cpfind(engine, dir, &args(&["--prealigned"]), "p4.pto", "p5.pto", n, &ctx.sub(w_opt, 0.75)).is_ok()
            && engine.run("cpclean", &args(&["-o", "p6.pto", "p5.pto"]), dir, ctx, &mut |_| {}).is_ok()
            && optimise(engine, dir, "p6.pto", "p7.pto", &ctx.sub(0.75, 0.92)).is_ok();
        if ok {
            last = "p7.pto";
        }
        ctx.check()?;
    }

    // 5. output parameters
    ctx.report("optimize", "Redressement…", 0.95);
    engine.run("pano_modify", &args(&["--straighten", "--center", "--fov=AUTO", "--canvas=AUTO", "-o", "p8.pto", last]), dir, ctx, &mut |_| {})?;
    let out = dir.join("aligned.pto");
    let info = finalize(engine, dir, "p8.pto", &out, ctx)?;
    ctx.report("optimize", "Alignement terminé", 1.0);
    Ok((out, info))
}

/// pto_gen falls back to 50° (or refuses) without EXIF data: force the requested/default FOV.
fn ensure_fov(path: &Path, opts: &AlignOptions) -> Result<()> {
    let mut pto = Pto::load(path)?;
    let default = opts.hfov.unwrap_or(match opts.lens {
        LensType::Rectilinear => 60.0,
        LensType::Fisheye => 150.0,
    });
    let mut changed = false;
    for img in pto.images_mut() {
        let v = img.get_f64("v");
        if img.link("v").is_none() && v.map_or(true, |v| !(1.0..=360.0).contains(&v)) {
            img.set_f64("v", default);
            changed = true;
        }
    }
    if changed {
        pto.save(path)?;
    }
    Ok(())
}

/// Normalises the output (crop removed, 360° snapped) and returns its summary.
fn finalize(engine: &Engine, dir: &Path, input: &str, out: &Path, ctx: &JobCtx) -> Result<PanoInfo> {
    // Hugin's own projection choice (autooptimiser -s) is not stable from one run
    // to the next: measure the real angular extent in equirectangular, then decide.
    let measured = dir.join("measure.pto");
    engine.run(
        "pano_modify",
        &args(&["--projection=2", "--fov=AUTO", "--canvas=AUTO", "-o", "measure.pto", input]),
        dir,
        ctx,
        &mut |_| {},
    )?;
    let m = Pto::load(&measured)?;
    let (mw, mh) = m.canvas();
    let hfov = m.hfov();
    let vfov = if mw > 0 { hfov * mh as f64 / mw as f64 } else { 0.0 };
    let projection = auto_projection(hfov, vfov);
    engine.run(
        "pano_modify",
        &[format!("--projection={projection}"), "--fov=AUTO".into(), "--canvas=AUTO".into(), "-o".into(), "auto.pto".into(), "measure.pto".into()],
        dir,
        ctx,
        &mut |_| {},
    )?;
    let mut pto = Pto::load(&dir.join("auto.pto"))?;
    pto.set_crop(None);
    pto.set_output_format("TIFF_m c:LZW r:CROP");
    let tmp = dir.join("final_in.pto");
    pto.save(&tmp)?;
    let snapped = snap_360(engine, dir, &tmp, ctx)?;
    let mut pto = Pto::load(&snapped)?;
    cap_canvas(&mut pto, MAX_CANVAS_PIXELS);
    pto.save(out).with_context(|| "copie du projet aligné")?;
    info_of(&pto)
}

/// Largest canvas PanoCraft will render (pixels): beyond that the tools run out of memory.
pub const MAX_CANVAS_PIXELS: u64 = 600_000_000;

/// Scales the canvas down so that it holds at most `max_px` pixels.
pub fn cap_canvas(pto: &mut Pto, max_px: u64) {
    let (w, h) = pto.canvas();
    if (w as u64) * (h as u64) > max_px {
        let s = ((max_px as f64) / (w as f64 * h as f64)).sqrt();
        pto.set_canvas(((w as f64 * s) as u32).max(16), ((h as f64 * s) as u32).max(16));
    }
}

/// Projection for a panorama covering `hfov`×`vfov` degrees (equirectangular measure).
pub fn auto_projection(hfov: f64, vfov: f64) -> i32 {
    if hfov >= 300.0 {
        if vfov >= 120.0 {
            proj::EQUIRECTANGULAR
        } else {
            proj::CYLINDRICAL
        }
    } else if vfov > 110.0 {
        proj::EQUIRECTANGULAR
    } else if hfov <= 95.0 && vfov <= 95.0 {
        proj::RECTILINEAR
    } else if vfov <= 100.0 {
        proj::CYLINDRICAL
    } else {
        proj::EQUIRECTANGULAR
    }
}

/// If a cylindrical/equirectangular panorama covers (almost) 360°, make it exactly
/// 360° wide (the missing sliver will be completed), and 180° tall when it covers
/// most of the sphere.
pub fn snap_360(engine: &Engine, dir: &Path, pto_path: &Path, ctx: &JobCtx) -> Result<PathBuf> {
    let pto = Pto::load(pto_path)?;
    let proj = pto.projection();
    let hfov = pto.hfov();
    if !(proj == proj::CYLINDRICAL || proj == proj::EQUIRECTANGULAR) || hfov < 330.0 {
        return Ok(pto_path.to_path_buf());
    }
    let (w, h) = pto.canvas();
    let vfov = vfov_of(proj, hfov, w, h);
    let fov = if proj == proj::EQUIRECTANGULAR && vfov >= 120.0 { "360x180".to_string() } else { "360".to_string() };
    let out = dir.join(format!("{}_360.pto", pto_path.file_stem().unwrap().to_string_lossy()));
    let out_name = file_name(&out);
    let input = pto_path.to_string_lossy().into_owned();
    engine.run("pano_modify", &[format!("--fov={fov}"), "--canvas=AUTO".into(), "-o".into(), out_name, input], dir, ctx, &mut |_| {})?;
    Ok(out)
}

/// Vertical field of view of the canvas, in degrees.
pub fn vfov_of(proj: i32, hfov: f64, w: u32, h: u32) -> f64 {
    if w == 0 {
        return 0.0;
    }
    let (w, h) = (w as f64, h as f64);
    let hf = hfov.to_radians();
    let v = match proj {
        proj::EQUIRECTANGULAR => hf * h / w,
        proj::CYLINDRICAL => {
            // y = tan(lat), x = lon
            2.0 * ((hf / 2.0) * h / w).atan()
        }
        proj::RECTILINEAR => 2.0 * ((hf / 2.0).tan() * h / w).atan(),
        _ => hf * h / w,
    };
    v.to_degrees()
}

pub fn info_of(pto: &Pto) -> Result<PanoInfo> {
    let (w, h) = pto.canvas();
    let proj = pto.projection();
    let hfov = pto.hfov();
    let vfov = vfov_of(proj, hfov, w, h);
    let groups = pto.connected_groups();
    let used = groups.first().cloned().unwrap_or_default();
    let unconnected: Vec<usize> = groups.iter().skip(1).flatten().copied().collect();
    let is360 = (proj == proj::CYLINDRICAL || proj == proj::EQUIRECTANGULAR) && hfov >= 359.9;
    Ok(PanoInfo {
        projection: proj,
        hfov,
        vfov,
        width: w,
        height: h,
        is360,
        full_sphere: is360 && proj == proj::EQUIRECTANGULAR && vfov >= 179.9,
        image_count: pto.image_count(),
        used_images: used,
        unconnected_images: unconnected,
        control_points: pto.control_point_count(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_choice() {
        assert_eq!(auto_projection(60.0, 45.0), proj::RECTILINEAR);
        assert_eq!(auto_projection(212.0, 53.0), proj::CYLINDRICAL);
        assert_eq!(auto_projection(360.0, 57.0), proj::CYLINDRICAL);
        assert_eq!(auto_projection(360.0, 180.0), proj::EQUIRECTANGULAR);
        assert_eq!(auto_projection(150.0, 130.0), proj::EQUIRECTANGULAR);
        assert_eq!(vfov_of(proj::EQUIRECTANGULAR, 360.0, 2000, 1000), 180.0);
    }

    #[test]
    fn canvas_cap() {
        let mut pto = Pto::parse("p f0 w300000 h300000 v179\n");
        cap_canvas(&mut pto, MAX_CANVAS_PIXELS);
        let (w, h) = pto.canvas();
        assert!((w as u64) * (h as u64) <= MAX_CANVAS_PIXELS && w > 20_000);
    }
}
