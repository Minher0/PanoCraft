//! Automatic alignment: drives Hugin's assistant tool chain.
//!
//! pto_gen → cpfind → cpclean → linefind → autooptimiser → (2nd pass for
//! sequences: cpfind --prealigned → cpclean → autooptimiser) → pano_modify.

use crate::engine::Engine;
use crate::job::JobCtx;
use crate::pto::Pto;
use crate::rot::{self, M3};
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
    /// Estimated camera orientation (Hugin's yaw, pitch, roll in degrees) of
    /// each image, from the video's motion analysis: used to find overlapping
    /// frames whatever the order they were filmed in, to place frames no
    /// feature could link, and to level the result.
    #[serde(default)]
    pub initial: Option<Vec<[f64; 3]>>,
    /// Images whose matches are not trusted (motion blur): with `initial`, their
    /// control points are dropped and they are placed from the motion estimate.
    #[serde(default)]
    pub unreliable: Vec<usize>,
    /// Video, with `initial`: time of each image (seconds) and its tracking
    /// segment (a new one starts wherever the motion tracking was lost).
    /// Matches that contradict the motion estimate are dropped (frames next
    /// to each other in time that do not overlap, repeated patterns…).
    #[serde(default)]
    pub times: Vec<f64>,
    #[serde(default)]
    pub segments: Vec<usize>,
}

impl Default for AlignOptions {
    fn default() -> Self {
        AlignOptions { sequential: false, lens: LensType::Rectilinear, hfov: None, celeste: true, initial: None, unreliable: vec![], times: vec![], segments: vec![] }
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

/// autooptimiser: positions, then lens and exposure when the matches allow.
/// `fov`: the field of view is known (measured from a video): if the lens
/// optimisation wanders far from it (false matches in a featureless sky can
/// shrink it to half), only the positions are optimised.
fn optimise(engine: &Engine, dir: &Path, input: &str, output: &str, fov: Option<f64>, ctx: &JobCtx) -> Result<()> {
    ctx.report("optimize", "Alignement des images…", 0.0);
    let run = |mode: &str| -> Result<()> {
        let mut it = 0f32;
        engine.run("autooptimiser", &args(&[mode, "-m", "-l", "-s", "-o", output, input]), dir, ctx, &mut |l| {
            if l.starts_with("Iteration") {
                it += 1.0;
                ctx.report("optimize", "Alignement des images…", 1.0 - 1.0 / (1.0 + it / 60.0));
            }
        })
    };
    run("-a")?;
    if let Some(f) = fov {
        let v = Pto::load(&dir.join(output))?.image_f64(0, "v").unwrap_or(f);
        if !(0.8..=1.25).contains(&(v / f)) {
            run("-p")?;
        }
    }
    Ok(())
}

/// Images with few control points, or not linked to the main group.
fn needy_images(pto: &Pto) -> Vec<usize> {
    let n = pto.image_count();
    let mut count = vec![0usize; n];
    for (a, b) in pto.control_point_pairs() {
        if a < n && b < n {
            count[a] += 1;
            count[b] += 1;
        }
    }
    let main = pto.connected_groups().into_iter().next().unwrap_or_default();
    (0..n).filter(|i| !main.contains(i) || count[*i] < 20).collect()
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
        for (img, &[y, p, r]) in pto.images_mut().into_iter().zip(init) {
            img.set_f64("y", wrap180(y));
            img.set_f64("p", p.clamp(-90.0, 90.0));
            img.set_f64("r", wrap180(r));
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
    let fov_guard = if opts.sequential { opts.hfov } else { None };
    let mut groups;
    if opts.sequential {
        // neighbours in time, plus (with the motion estimate) neighbours in space:
        // rows, going back, coming full circle…
        run_cpfind(engine, dir, &celeste(args(&["--linearmatch", "--linearmatchlen=3"])), "p0.pto", "p1.pto", n, &ctx.sub(0.02, w_cp * 0.4))?;
        if initial.is_some() {
            run_cpfind(engine, dir, &celeste(args(&["--prealigned"])), "p0.pto", "p1s.pto", n, &ctx.sub(w_cp * 0.4, w_cp * 0.8))?;
            merge_control_points(&dir.join("p1.pto"), &dir.join("p1s.pto"))?;
        }
        // frames of sky that Celeste left (nearly) bare: their own matches on
        // the clouds, only for them (elsewhere, matches in a featureless sky
        // do more harm than good)
        let needy = needy_images(&Pto::load(&dir.join("p1.pto"))?);
        if opts.celeste && !needy.is_empty() {
            let mode = if initial.is_some() { args(&["--prealigned"]) } else { args(&["--linearmatch", "--linearmatchlen=3"]) };
            run_cpfind(engine, dir, &mode, "p0.pto", "p1n.pto", n, &ctx.sub(w_cp * 0.8, w_cp))?;
            merge_control_points_touching(&dir.join("p1.pto"), &dir.join("p1n.pto"), &needy)?;
        }
        groups = Pto::load(&dir.join("p1.pto"))?.connected_groups();
        if groups.len() > 1 {
            // links missing (blur, fast move): look harder at close neighbours
            run_cpfind(engine, dir, &args(&["--linearmatch", "--linearmatchlen=6", "--fullscale", "--sieve1size=200"]), "p0.pto", "p1b.pto", n, &ctx.sub(w_cp, w_cp + 0.05))?;
            let outside: Vec<usize> = (0..n).filter(|i| !groups[0].contains(i)).collect();
            merge_control_points_touching(&dir.join("p1.pto"), &dir.join("p1b.pto"), &outside)?;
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
    if let Some(init) = initial {
        if let Some(g) = drop_inconsistent(&dir.join("p1.pto"), init, opts)? {
            groups = g;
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
    optimise(engine, dir, "p3.pto", "p4.pto", fov_guard, &ctx.sub(w_cp + 0.05, w_opt))?;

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
            && initial.map_or(true, |init| drop_inconsistent(&dir.join("p5.pto"), init, opts).is_ok())
            && (initial.is_none() || opts.unreliable.is_empty() || drop_control_points(&dir.join("p5.pto"), &opts.unreliable).is_ok())
            && engine.run("cpclean", &args(&["-o", "p6.pto", "p5.pto"]), dir, ctx, &mut |_| {}).is_ok()
            && optimise(engine, dir, "p6.pto", "p7.pto", fov_guard, &ctx.sub(0.75, 0.92)).is_ok();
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
    if opts.sequential {
        // video frames are upright: level from them (works for spheres too, and
        // never turns the panorama upside down)
        let mut pto = Pto::load(&dir.join(&last))?;
        level(&mut pto);
        pto.save(&dir.join("levelled.pto"))?;
        engine.run("pano_modify", &args(&["--center", "--fov=AUTO", "--canvas=AUTO", "-o", "p8.pto", "levelled.pto"]), dir, ctx, &mut |_| {})?;
    } else {
        engine.run("pano_modify", &args(&["--straighten", "--center", "--fov=AUTO", "--canvas=AUTO", "-o", "p8.pto", &last]), dir, ctx, &mut |_| {})?;
    }
    let out = dir.join("aligned.pto");
    let info = finalize(engine, dir, "p8.pto", &out, &placed, ctx)?;
    ctx.report("optimize", "Alignement terminé", 1.0);
    Ok((out, info))
}

/// Removes the matches that contradict the motion estimate `initial` by far:
/// the two points must show (nearly) the same direction once each image is
/// placed where the tracking put it. The allowance grows with the time
/// between the frames (drift); frames on either side of a tracking loss are
/// not compared. A pair of images whose matches mostly disagree is a false
/// pair (look-alike windows, frames next in time that do not overlap): all
/// its matches go. Returns the new connected groups if anything was removed.
fn drop_inconsistent(path: &Path, initial: &[[f64; 3]], opts: &AlignOptions) -> Result<Option<Vec<Vec<usize>>>> {
    let n = initial.len();
    if opts.times.len() != n || opts.segments.len() != n {
        return Ok(None);
    }
    let mut pto = Pto::load(path)?;
    if pto.image_count() != n {
        return Ok(None);
    }
    let lenses: Vec<Option<crate::motion::Lens>> = (0..n)
        .map(|i| {
            let (w, h) = pto.image_size(i)?;
            let v = pto.image_f64(i, "v")?;
            Some(crate::motion::Lens::new(opts.lens == LensType::Fisheye, v, w as f64, h as f64))
        })
        .collect();
    let cams: Vec<M3> = initial.iter().map(|e| rot::from_hugin(e[0], e[1], e[2])).collect();
    // direction of a point, Hugin's pixel centres at integer coordinates
    let dir = |i: usize, x: f64, y: f64| -> Option<rot::V3> {
        let l = lenses[i]?;
        Some(rot::apply(&rot::transpose(&cams[i]), l.unproject(x + 0.5, y + 0.5)))
    };
    let base = lenses.iter().flatten().map(|l| 0.3 * l.hfov().min(l.vfov())).fold(f64::MAX, f64::min).max(10.0);
    let tolerance = |a: usize, b: usize| -> Option<f64> {
        (opts.segments[a] == opts.segments[b]).then(|| base + 0.3 * (opts.times[a] - opts.times[b]).abs())
    };
    // error of every match, and per pair
    let mut errs: std::collections::HashMap<(usize, usize), Vec<f64>> = Default::default();
    let err_of = |c: &crate::pto::Params| -> Option<(usize, usize, f64)> {
        if c.get_f64("t").unwrap_or(0.0) != 0.0 {
            return None;
        }
        let (a, b) = (c.get_f64("n")? as usize, c.get_f64("N")? as usize);
        if a >= n || b >= n {
            return None;
        }
        let da = dir(a, c.get_f64("x")?, c.get_f64("y")?)?;
        let db = dir(b, c.get_f64("X")?, c.get_f64("Y")?)?;
        Some((a.min(b), a.max(b), rot::dot(da, db).clamp(-1.0, 1.0).acos().to_degrees()))
    };
    for l in &pto.lines {
        if let crate::pto::Line::C(c) = l {
            if let Some((a, b, e)) = err_of(c) {
                errs.entry((a, b)).or_default().push(e);
            }
        }
    }
    let false_pair = |a: usize, b: usize| -> bool {
        let (Some(t), Some(v)) = (tolerance(a, b), errs.get(&(a, b))) else { return false };
        let mut v = v.clone();
        v.sort_by(|x, y| x.total_cmp(y));
        v[v.len() / 2] > t
    };
    let before = pto.control_point_count();
    pto.lines.retain(|l| match l {
        crate::pto::Line::C(c) => match err_of(c) {
            Some((a, b, e)) => !(false_pair(a, b) || tolerance(a, b).is_some_and(|t| e > t)),
            None => true,
        },
        _ => true,
    });
    if pto.control_point_count() == before {
        return Ok(None);
    }
    pto.save(path)?;
    Ok(Some(pto.connected_groups()))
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

/// Camera orientation of an image of the project.
fn cam_of(pto: &Pto, i: usize) -> Option<M3> {
    Some(rot::from_hugin(pto.image_f64(i, "y")?, pto.image_f64(i, "p")?, pto.image_f64(i, "r").unwrap_or(0.0)))
}

/// Mean tilt of the pictures' horizontal axis from the horizon (degrees), the
/// horizon being found from the pictures themselves: small for a real sweep,
/// large when false matches twisted it.
fn mean_tilt(pto: &Pto) -> f64 {
    let cams: Vec<M3> = (0..pto.image_count()).filter_map(|i| cam_of(pto, i)).collect();
    if cams.is_empty() {
        return 0.0;
    }
    let up = rot::level_up(&cams);
    cams.iter().map(|c| rot::dot(rot::right(c), up).clamp(-1.0, 1.0).asin().abs().to_degrees()).sum::<f64>() / cams.len() as f64
}

/// The second pass is kept only if it linked more frames without making the
/// frames of the sweep tilt a lot more (a sign of false matches).
fn plausible(before: &Pto, after: &Pto) -> bool {
    let (gb, ga) = (before.connected_groups(), after.connected_groups());
    let linked_more = ga.len() < gb.len() || ga[0].len() > gb[0].len();
    linked_more && mean_tilt(after) <= mean_tilt(before) + 5.0
}

/// Turns the whole panorama so that the horizon is level and the sky up.
pub fn level(pto: &mut Pto) {
    let n = pto.image_count();
    let cams: Vec<Option<M3>> = (0..n).map(|i| cam_of(pto, i)).collect();
    let known: Vec<M3> = cams.iter().flatten().copied().collect();
    if known.is_empty() {
        return;
    }
    let m = rot::align_vectors(rot::level_up(&known), rot::UP);
    let mt = rot::transpose(&m);
    let mut imgs = pto.images_mut();
    for (i, c) in cams.iter().enumerate() {
        let (Some(c), Some(img)) = (c, imgs.get_mut(i)) else { continue };
        if img.link("y").is_some() {
            continue;
        }
        let (y, p, r) = rot::to_hugin(&rot::mul(c, &mt));
        img.set_f64("y", y);
        img.set_f64("p", p);
        img.set_f64("r", r);
    }
}

fn wrap180(a: f64) -> f64 {
    (a + 180.0).rem_euclid(360.0) - 180.0
}

/// Adds the control points of `extra` touching one of `images` to the project `base`.
fn merge_control_points_touching(base: &Path, extra: &Path, images: &[usize]) -> Result<()> {
    let mut e = Pto::load(extra)?;
    e.lines.retain(|l| match l {
        crate::pto::Line::C(c) => {
            let a = c.get_f64("n").map(|v| v as usize);
            let b = c.get_f64("N").map(|v| v as usize);
            a.is_some_and(|a| images.contains(&a)) || b.is_some_and(|b| images.contains(&b))
        }
        _ => true,
    });
    e.save(extra)?;
    merge_control_points(base, extra)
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
pub fn place_groups(pto: &mut Pto, initial: &[[f64; 3]]) -> Vec<usize> {
    let groups = pto.connected_groups();
    if groups.len() < 2 {
        return vec![];
    }
    // for a group, the rotation A with optimised ≈ estimated · A
    let offset = |pto: &Pto, g: &[usize]| -> Option<M3> {
        let d: Vec<M3> = g
            .iter()
            .filter_map(|&i| {
                let e = initial.get(i)?;
                Some(rot::mul(&rot::transpose(&rot::from_hugin(e[0], e[1], e[2])), &cam_of(pto, i)?))
            })
            .collect();
        (!d.is_empty()).then(|| rot::mean(&d))
    };
    let Some(main) = offset(pto, &groups[0]) else { return vec![] };
    let mut moved = Vec::new();
    for g in &groups[1..] {
        let Some(a) = offset(pto, g) else { continue };
        // keep the group's own arrangement, move it as a whole
        let m = rot::mul(&rot::transpose(&a), &main);
        let cams: Vec<Option<M3>> = g.iter().map(|&i| cam_of(pto, i)).collect();
        let mut imgs = pto.images_mut();
        for (&i, c) in g.iter().zip(cams) {
            let (Some(c), Some(img)) = (c, imgs.get_mut(i)) else { continue };
            let (y, p, r) = rot::to_hugin(&rot::orthonormalize(&rot::mul(&c, &m)));
            img.set_f64("y", y);
            img.set_f64("p", p);
            img.set_f64("r", r);
            moved.push(i);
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
        let moved = place_groups(&mut pto, &[[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [60.0, 5.0, 0.0]]);
        assert_eq!(moved, vec![2]);
        assert!((pto.image_f64(2, "y").unwrap() - 70.0).abs() < 1e-6);
        assert!((pto.image_f64(2, "p").unwrap() - 5.0).abs() < 1e-6);
        assert!(pto.image_f64(2, "r").unwrap().abs() < 1e-6);
    }

    #[test]
    fn levelling_puts_the_sky_up() {
        // a sweep stored upside down and tilted
        let flip = rot::exp([3.0, 0.2, 0.0]);
        let mut text = String::from("p f2 w360 h180 v360\n");
        for i in 0..12 {
            let c = rot::mul(&rot::from_hugin(i as f64 * 30.0, if i % 2 == 0 { 10.0 } else { -20.0 }, 0.0), &rot::transpose(&flip));
            let (y, p, r) = rot::to_hugin(&c);
            text.push_str(&format!("i w100 h80 v60 y{y} p{p} r{r} n\"{i}\"\n"));
        }
        let mut pto = Pto::parse(&text);
        level(&mut pto);
        for i in 0..12 {
            let p = pto.image_f64(i, "p").unwrap();
            let r = pto.image_f64(i, "r").unwrap();
            let want = if i % 2 == 0 { 10.0 } else { -20.0 };
            assert!((p - want).abs() < 0.01 && r.abs() < 0.01, "{i}: p {p} r {r}");
        }
    }

    #[test]
    fn false_matches_dropped() {
        // three frames of a pan 30° apart; 0–1 matched right, 1–2 matched
        // on look-alike windows 60° off, 0–2 (do not overlap) matched at all
        let dir = std::env::temp_dir().join(format!("pc_drop_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.pto");
        let mut text = String::from("p f2 w360 h180 v360\ni w1000 h600 v60 y0 p0 r0 n\"a\"\ni w1000 h600 v=0 y0 p0 r0 n\"b\"\ni w1000 h600 v=0 y0 p0 r0 n\"c\"\n");
        let f = 500.0 / (30f64.to_radians()).tan();
        // a point 15° right of image 0's centre is 15° left of image 1's
        let dx = f * 15f64.to_radians().tan();
        for k in 0..6 {
            let y = 200.0 + k as f64 * 30.0;
            text.push_str(&format!("c n0 N1 x{} y{y} X{} Y{y} t0\n", 499.5 + dx, 499.5 - dx));
            text.push_str(&format!("c n1 N2 x{} y{y} X{} Y{y} t0\n", 499.5 - dx, 499.5 + dx));
        }
        text.push_str("c n0 N2 x100 y100 X900 Y500 t0\n");
        std::fs::write(&path, &text).unwrap();
        // across a tracking loss nothing is judged
        let lost = AlignOptions { sequential: true, times: vec![0.0, 1.0, 2.0], segments: vec![0, 0, 1], ..Default::default() };
        let init = [[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [60.0, 0.0, 0.0]];
        assert!(drop_inconsistent(&path, &init, &lost).unwrap().is_none());
        let opts = AlignOptions { sequential: true, times: vec![0.0, 1.0, 2.0], segments: vec![0, 0, 0], ..Default::default() };
        let groups = drop_inconsistent(&path, &init, &opts).unwrap().expect("nothing dropped");
        let pto = Pto::load(&path).unwrap();
        assert_eq!(pto.control_point_pairs().iter().filter(|p| **p == (0, 1)).count(), 6);
        assert_eq!(pto.control_point_count(), 6);
        assert_eq!(groups.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn canvas_cap() {
        let mut pto = Pto::parse("p f0 w300000 h300000 v179\n");
        cap_canvas(&mut pto, MAX_CANVAS_PIXELS);
        let (w, h) = pto.canvas();
        assert!((w as u64) * (h as u64) <= MAX_CANVAS_PIXELS && w > 20_000);
    }
}
