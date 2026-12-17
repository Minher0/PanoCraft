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
    /// Estimated camera orientation (yaw, pitch in degrees) of each image, from
    /// the video's motion analysis: used to find overlapping frames whatever the
    /// order they were filmed in, and to place frames no feature could link.
    #[serde(default)]
    pub initial: Option<Vec<(f64, f64)>>,
    /// Images whose matches are not trusted (motion blur): with `initial`, their
    /// control points are dropped and they are placed from the motion estimate.
    #[serde(default)]
    pub unreliable: Vec<usize>,
}

impl Default for AlignOptions {
    fn default() -> Self {
        AlignOptions { sequential: false, lens: LensType::Rectilinear, hfov: None, celeste: true, initial: None, unreliable: vec![] }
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
    /// Images that could not be linked to the main group (not rendered).
    pub unconnected_images: Vec<usize>,
    /// Images rendered at the position estimated from the video motion because
    /// no control point links them to the rest (seams may be visible there).
    #[serde(default)]
    pub approx_images: Vec<usize>,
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
    let initial = opts.initial.as_ref().filter(|v| v.len() == n);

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
    if let Some(init) = initial {
        let mut pto = Pto::load(&dir.join("p0.pto"))?;
        for (img, &(y, p)) in pto.images_mut().into_iter().zip(init) {
            img.set_f64("y", wrap180(y));
            img.set_f64("p", p.clamp(-90.0, 90.0));
        }
        pto.save(&dir.join("p0.pto"))?;
    }

    // 2. control points
    let celeste = |mut v: Vec<String>| {
        if opts.celeste {
            v.push("--celeste".into());
        }
        v
    };
    let (w_cp, w_opt) = if opts.sequential { (0.35, 0.5) } else { (0.6, 0.85) };
    let mut groups;
    if opts.sequential {
        // neighbours in time, plus (with the motion estimate) neighbours in space:
        // rows, going back, coming full circle…
        run_cpfind(engine, dir, &celeste(args(&["--linearmatch", "--linearmatchlen=3"])), "p0.pto", "p1.pto", n, &ctx.sub(0.02, w_cp * 0.5))?;
        if initial.is_some() {
            run_cpfind(engine, dir, &celeste(args(&["--prealigned"])), "p0.pto", "p1s.pto", n, &ctx.sub(w_cp * 0.5, w_cp))?;
            merge_control_points(&dir.join("p1.pto"), &dir.join("p1s.pto"))?;
        }
        groups = Pto::load(&dir.join("p1.pto"))?.connected_groups();
        if groups.len() > 1 {
            // links missing (blur, fast move): look harder at close neighbours
            run_cpfind(engine, dir, &args(&["--linearmatch", "--linearmatchlen=6", "--fullscale", "--sieve1size=200"]), "p0.pto", "p1b.pto", n, &ctx.sub(w_cp, w_cp + 0.05))?;
            merge_control_points(&dir.join("p1.pto"), &dir.join("p1b.pto"))?;
            groups = Pto::load(&dir.join("p1.pto"))?.connected_groups();
        }
    } else {
        run_cpfind(engine, dir, &celeste(args(&["--multirow"])), "p0.pto", "p1.pto", n, &ctx.sub(0.02, w_cp))?;
        groups = Pto::load(&dir.join("p1.pto"))?.connected_groups();
        if groups.len() > 1 {
            run_cpfind(engine, dir, &args(&["--multirow", "--fullscale", "--sieve1size=200", "--ransaciter=2000"]), "p0.pto", "p1b.pto", n, &ctx.sub(w_cp, w_cp + 0.05))?;
            let g2 = Pto::load(&dir.join("p1b.pto"))?.connected_groups();
            if g2[0].len() > groups[0].len() || (g2[0].len() == groups[0].len() && g2.len() < groups.len()) {
                std::fs::rename(dir.join("p1b.pto"), dir.join("p1.pto"))?;
                groups = g2;
            }
        }
    }
    if initial.is_some() && !opts.unreliable.is_empty() {
        // smeared frames give imprecise matches that bend the panorama: the
        // motion estimate places them better
        groups = drop_control_points(&dir.join("p1.pto"), &opts.unreliable)?;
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

    // 4. sequences: with frames now placed, match every overlapping pair
    //    (closes 360° loops, links rows), then optimise again
    let mut last = "p4.pto".to_string();
    // With the motion estimate, the first pass already matched every overlapping
    // pair: a second pass is only worth it when some frames are still unlinked.
    let unlinked = Pto::load(&dir.join("p4.pto"))?.connected_groups().len() > 1;
    if opts.sequential && (initial.is_none() || unlinked) {
        if let Some(init) = initial {
            // frames nothing linked yet: put them where the camera motion says
            let mut pto = Pto::load(&dir.join("p4.pto"))?;
            if !place_groups(&mut pto, init).is_empty() {
                pto.save(&dir.join("p4.pto"))?;
            }
        }
        let ok = run_cpfind(engine, dir, &celeste(args(&["--prealigned"])), "p4.pto", "p5.pto", n, &ctx.sub(w_opt, 0.75)).is_ok()
            && merge_control_points(&dir.join("p5.pto"), &dir.join("p4.pto")).is_ok()
            && (initial.is_none() || opts.unreliable.is_empty() || drop_control_points(&dir.join("p5.pto"), &opts.unreliable).is_ok())
            && engine.run("cpclean", &args(&["-o", "p6.pto", "p5.pto"]), dir, ctx, &mut |_| {}).is_ok()
            && optimise(engine, dir, "p6.pto", "p7.pto", &ctx.sub(0.75, 0.92)).is_ok();
        // keep it only if it did not wreck the alignment (hand-held video: little roll)
        if ok && plausible(&Pto::load(&dir.join("p4.pto"))?, &Pto::load(&dir.join("p7.pto"))?) {
            last = "p7.pto".into();
        }
        ctx.check()?;
    }
    let mut placed = Vec::new();
    if let Some(init) = initial {
        let mut pto = Pto::load(&dir.join(&last))?;
        placed = place_groups(&mut pto, init);
        if !placed.is_empty() {
            pto.save(&dir.join("placed.pto"))?;
            last = "placed.pto".into();
        }
    }

    // 5. output parameters
    ctx.report("optimize", "Redressement…", 0.95);
    engine.run("pano_modify", &args(&["--straighten", "--center", "--fov=AUTO", "--canvas=AUTO", "-o", "p8.pto", &last]), dir, ctx, &mut |_| {})?;
    let out = dir.join("aligned.pto");
    let info = finalize(engine, dir, "p8.pto", &out, &placed, ctx)?;
    ctx.report("optimize", "Alignement terminé", 1.0);
    Ok((out, info))
}

/// Removes the control points touching `images`; returns the new connected groups.
fn drop_control_points(path: &Path, images: &[usize]) -> Result<Vec<Vec<usize>>> {
    let mut pto = Pto::load(path)?;
    pto.lines.retain(|l| match l {
        crate::pto::Line::C(c) => {
            let a = c.get_f64("n").map(|v| v as usize);
            let b = c.get_f64("N").map(|v| v as usize);
            !(a.is_some_and(|a| images.contains(&a)) || b.is_some_and(|b| images.contains(&b)))
        }
        _ => true,
    });
    pto.save(path)?;
    Ok(pto.connected_groups())
}

/// Mean absolute roll of the images, degrees.
fn mean_roll(pto: &Pto) -> f64 {
    let r: Vec<f64> = (0..pto.image_count()).filter_map(|i| pto.image_f64(i, "r")).map(|r| wrap180(r).abs()).collect();
    if r.is_empty() {
        0.0
    } else {
        r.iter().sum::<f64>() / r.len() as f64
    }
}

/// The second pass is kept only if it linked more frames without making the
/// frames of the sweep roll a lot more (a sign of false matches).
fn plausible(before: &Pto, after: &Pto) -> bool {
    let (gb, ga) = (before.connected_groups(), after.connected_groups());
    let linked_more = ga.len() < gb.len() || ga[0].len() > gb[0].len();
    linked_more && mean_roll(after) <= mean_roll(before) + 5.0
}

fn wrap180(a: f64) -> f64 {
    (a + 180.0).rem_euclid(360.0) - 180.0
}

/// Adds the control points of `extra` to the project `base` (same images).
fn merge_control_points(base: &Path, extra: &Path) -> Result<()> {
    let mut b = Pto::load(base)?;
    let e = Pto::load(extra)?;
    let known: std::collections::HashSet<String> = b.lines.iter().filter_map(|l| if let crate::pto::Line::C(c) = l { Some(format!("{c:?}")) } else { None }).collect();
    let add: Vec<crate::pto::Line> = e.lines.into_iter().filter(|l| matches!(l, crate::pto::Line::C(c) if !known.contains(&format!("{c:?}")))).collect();
    if !add.is_empty() {
        b.lines.extend(add);
        b.save(base)?;
    }
    Ok(())
}

/// Moves every group of images not linked to the main one so that it sits,
/// relative to the main group, where the motion estimate put it. Returns the
/// moved images.
pub fn place_groups(pto: &mut Pto, initial: &[(f64, f64)]) -> Vec<usize> {
    let groups = pto.connected_groups();
    if groups.len() < 2 {
        return vec![];
    }
    // mean (optimised − estimated) orientation of a group
    let offset = |pto: &Pto, g: &[usize]| -> (f64, f64) {
        let d: Vec<(f64, f64)> = g
            .iter()
            .filter_map(|&i| Some((wrap180(pto.image_f64(i, "y")? - initial.get(i)?.0), pto.image_f64(i, "p")? - initial[i].1)))
            .collect();
        if d.is_empty() {
            return (0.0, 0.0);
        }
        let r = d[0].0;
        let yaw = d.iter().map(|x| r + wrap180(x.0 - r)).sum::<f64>() / d.len() as f64;
        let pitch = d.iter().map(|x| x.1).sum::<f64>() / d.len() as f64;
        (yaw, pitch)
    };
    let main = offset(pto, &groups[0]);
    let mut moved = Vec::new();
    for g in &groups[1..] {
        let o = offset(pto, g);
        let (dy, dp) = (wrap180(main.0 - o.0), main.1 - o.1);
        let mut imgs = pto.images_mut();
        for &i in g {
            if let Some(img) = imgs.get_mut(i) {
                if let (Some(y), Some(p)) = (img.get_f64("y"), img.get_f64("p")) {
                    img.set_f64("y", wrap180(y + dy));
                    img.set_f64("p", (p + dp).clamp(-90.0, 90.0));
                    moved.push(i);
                }
            }
        }
    }
    moved.sort_unstable();
    moved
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
fn finalize(engine: &Engine, dir: &Path, input: &str, out: &Path, placed: &[usize], ctx: &JobCtx) -> Result<PanoInfo> {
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
    let mut info = info_of(&pto)?;
    if !placed.is_empty() {
        let extra: Vec<usize> = placed.iter().copied().filter(|i| !info.used_images.contains(i)).collect();
        info.used_images.extend(extra);
        info.used_images.sort_unstable();
        info.unconnected_images.retain(|i| !placed.contains(i));
        info.approx_images = placed.to_vec();
    }
    Ok(info)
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
        approx_images: vec![],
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
    fn groups_placed_from_motion() {
        // images 0-1 linked (optimised 10° off their estimate), image 2 alone
        let mut pto = Pto::parse("p f1 w100 h50 v90\ni w10 h10 y10 p0 r0 n\"a\"\ni w10 h10 y40 p0 r0 n\"b\"\ni w10 h10 y0 p0 r0 n\"c\"\nc n0 N1 x1 y1 X1 Y1 t0\n");
        let moved = place_groups(&mut pto, &[(0.0, 0.0), (30.0, 0.0), (60.0, 5.0)]);
        assert_eq!(moved, vec![2]);
        assert!((pto.image_f64(2, "y").unwrap() - 70.0).abs() < 1e-9);
        assert!((pto.image_f64(2, "p").unwrap() - 5.0).abs() < 1e-9);
    }

    #[test]
    fn canvas_cap() {
        let mut pto = Pto::parse("p f0 w300000 h300000 v179\n");
        cap_canvas(&mut pto, MAX_CANVAS_PIXELS);
        let (w, h) = pto.canvas();
        assert!((w as u64) * (h as u64) <= MAX_CANVAS_PIXELS && w > 20_000);
    }
}
