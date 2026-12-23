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
    /// Video, with `initial`: stretch of video each image belongs to. The
    /// place of a stretch among the others is not known: one that no match
    /// links to the panorama is left out rather than put anywhere. Empty: all
    /// images are placed relative to each other.
    #[serde(default)]
    pub stretches: Vec<Option<usize>>,
    /// `initial` was recorded by the camera: its vertical is the true one, and
    /// it is right to a few degrees everywhere.
    #[serde(default)]
    pub recorded: bool,
    /// Video: how fast the camera turned at each image.
    #[serde(skip)]
    pub turning: Option<crate::refine::Turning>,
}

impl Default for AlignOptions {
    fn default() -> Self {
        AlignOptions { sequential: false, lens: LensType::Rectilinear, hfov: None, celeste: true, initial: None, unreliable: vec![], times: vec![], segments: vec![], stretches: vec![], recorded: false, turning: None }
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

/// Phones (and the ARM computer of the tests) run the engine built by android/.
const OWN_ENGINE: bool = cfg!(any(target_os = "android", all(target_arch = "aarch64", target_os = "linux")));

/// Folder of the keypoints kept from one search to the next.
const KEYS: &str = "keys";

/// The same search, which keeps the keypoints it finds, or starts from those
/// already there: only for the same images of the same project, looked at in the
/// same way. Our build of cpfind writes them exactly; the original one rounds
/// them, which would change the matches a little.
fn keeping(mut v: Vec<String>) -> Vec<String> {
    if OWN_ENGINE {
        v.extend(args(&["--cache", &format!("--keypath={KEYS}")]));
    }
    v
}

/// How many images cpfind should look at together, when it cannot tell: on
/// Linux it counts the "core id" lines of /proc/cpuinfo, that ARM processors
/// (phones) do not have, and falls back to one image at a time. Same rule as its
/// own (all the cores but one), within the memory left. The matches do not
/// depend on it.
fn cpfind_threads(pto: &Pto, full_scale: bool) -> Option<usize> {
    if !OWN_ENGINE {
        return None;
    }
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let largest = (0..pto.image_count()).filter_map(|i| pto.image_size(i)).map(|(w, h)| w as u64 * h as u64).max().unwrap_or(0);
    Some(threads_for(cores, largest, full_scale, crate::job::free_memory()))
}

fn threads_for(cores: usize, pixels: u64, full_scale: bool, free: Option<u64>) -> usize {
    let wanted = if cores > 4 { cores - 1 } else { cores.max(1) };
    // cpfind's own estimate: 50 bytes for each pixel it looks at (it halves the
    // images); no more than half of the free memory, a phone closes
    // the applications that take too much
    let each = (if full_scale { pixels } else { pixels / 4 } * 50).max(1);
    match free {
        Some(free) => wanted.min((free / 2 / each).max(1) as usize),
        None => wanted.min(2),
    }
}

/// Runs cpfind, reporting progress from its "Analyzing image…" / "Found N matches" lines.
fn run_cpfind(engine: &Engine, dir: &Path, extra: &[String], input: &str, output: &str, n_images: usize, ctx: &JobCtx) -> Result<()> {
    let mut a = extra.to_vec();
    if let Some(n) = cpfind_threads(&Pto::load(&dir.join(input))?, extra.iter().any(|x| x == "--fullscale")) {
        a.push(format!("--ncores={n}"));
    }
    a.extend(args(&["-o", output, input]));
    // pairs to compare: known with --linearmatch, else guessed (n × 9 at most seen)
    let reach = extra.iter().find_map(|x| x.strip_prefix("--linearmatchlen=")).and_then(|v| v.parse::<usize>().ok());
    let (mut analyzed, mut pairs) = (0usize, 0usize);
    // looking at the images takes most of the time
    const LOOK: f32 = 0.7;
    ctx.report("match", "Recherche des repères…", 0.0);
    engine.run("cpfind", &a, dir, ctx, &mut |l| {
        if l.contains("Analyzing image") {
            analyzed += 1;
        } else if l.contains("Found") && l.contains("matches") {
            pairs += 1;
        } else {
            return;
        }
        if pairs == 0 {
            // the images just announced are being looked at, a few at a time
            ctx.sub(0.0, LOOK).count("match", "Recherche des repères…", analyzed.saturating_sub(1), n_images, "images");
            return;
        }
        let share = |k: usize| match reach {
            Some(len) => (k as f32 / (n_images * len) as f32).min(1.0),
            None => 1.0 - (-(k as f32) / (n_images as f32 * 4.0)).exp(),
        };
        ctx.sub(LOOK, 1.0).detail("match", "Comparaison des images…", format!("{pairs} paires comparées"), share(pairs), share(pairs + 1));
    })
}

/// `images` and those filmed up to `reach` images before or after.
fn close_in_time(images: &[usize], reach: usize, n: usize) -> Vec<usize> {
    (0..n).filter(|&k| images.iter().any(|&i| i.abs_diff(k) <= reach)).collect()
}

/// `images` and those that overlap them, by the orientations `initial`.
fn overlapping(images: &[usize], initial: &[[f64; 3]], pto: &Pto) -> Vec<usize> {
    let cams: Vec<M3> = initial.iter().map(|e| rot::from_hugin(e[0], e[1], e[2])).collect();
    // twice the angle from the centre to a corner (an upper bound)
    let reach = pto.image_size(0).zip(pto.image_f64(0, "v")).map(|((w, h), v)| v * (w as f64).hypot(h as f64) / w.max(1) as f64).unwrap_or(180.0).to_radians();
    (0..cams.len()).filter(|&k| images.iter().any(|&i| i == k || rot::dot(rot::forward(&cams[i]), rot::forward(&cams[k])) > reach.min(3.1).cos())).collect()
}

/// Part of a project: only `images`, in this order, and no control points.
fn sub_project(pto: &Pto, images: &[usize]) -> Pto {
    let mut out = pto.clone();
    let all: Vec<crate::pto::Params> = pto.images().into_iter().cloned().collect();
    let mut kept = images.iter().enumerate().filter_map(|(k, &i)| {
        let mut p = all.get(i)?.clone();
        // the lens is shared by reference to an image: write it down in the
        // first one, the others refer to it
        for (key, value) in p.tokens.iter_mut() {
            let Some(from) = value.strip_prefix('=').and_then(|v| v.parse::<usize>().ok()) else { continue };
            match k {
                0 => *value = all.get(from).and_then(|q| q.get(key)).unwrap_or("0").to_string(),
                _ => *value = "=0".into(),
            }
        }
        Some(crate::pto::Line::I(p))
    });
    let at = out.lines.iter().position(|l| matches!(l, crate::pto::Line::I(_))).unwrap_or(0);
    // the list of variables to optimise names images by number: not needed here
    out.lines.retain(|l| match l {
        crate::pto::Line::I(_) | crate::pto::Line::C(_) => false,
        crate::pto::Line::Other(t) => t.trim() != "v" && !t.starts_with("v "),
        _ => true,
    });
    let tail = out.lines.split_off(at.min(out.lines.len()));
    out.lines.extend(&mut kept);
    out.lines.extend(tail);
    out
}

/// cpfind on some images only; `output` holds the whole project `input` with
/// the matches found.
fn run_cpfind_among(engine: &Engine, dir: &Path, extra: &[String], input: &str, output: &str, images: &[usize], ctx: &JobCtx) -> Result<()> {
    let whole = Pto::load(&dir.join(input))?;
    if images.len() < 2 {
        return whole.save(&dir.join(output));
    }
    let (part, found) = (format!("part_{input}"), format!("part_{output}"));
    sub_project(&whole, images).save(&dir.join(&part))?;
    run_cpfind(engine, dir, extra, &part, &found, images.len(), ctx)?;
    let mut out = whole;
    for l in Pto::load(&dir.join(&found))?.lines {
        if let crate::pto::Line::C(mut c) = l {
            for key in ["n", "N"] {
                let Some(&i) = c.get_f64(key).and_then(|v| images.get(v as usize)) else { continue };
                c.set(key, i.to_string());
            }
            out.lines.push(crate::pto::Line::C(c));
        }
    }
    out.save(&dir.join(output))
}

/// Field of view pto_gen writes for a photo that does not tell its focal length.
const ASSUMED: f64 = 50.0;

/// Places the photos of p3.pto (see [`crate::place`]), looks for the matches
/// that the first search had no reason to look for: p4.pto. False when the matches do not allow it.
fn place_photos(engine: &Engine, dir: &Path, known: bool, opts: &AlignOptions, ctx: &JobCtx) -> Result<bool> {
    ctx.report("align", "Alignement des images…", 0.0);
    let mut pto = Pto::load(&dir.join("p3.pto"))?;
    let group = pto.connected_groups().into_iter().next().unwrap_or_default();
    let Some(first) = crate::place::place(&mut pto, &group, known) else { return Ok(false) };
    ctx.check()?;
    if !first.missing.is_empty() {
        // a turn that closes, rows one above the other…
        let mut touched: Vec<usize> = first.missing.iter().flat_map(|p| [p.0, p.1]).collect();
        touched.sort_unstable();
        touched.dedup();
        pto.save(&dir.join("p3s.pto"))?;
        let mut mode = args(&[if touched.len() > 20 { "--prealigned" } else { "--allpairs" }]);
        if opts.celeste {
            mode.push("--celeste".into());
        }
        let part = ctx.sub(0.05, 0.5);
        if run_cpfind_among(engine, dir, &mode, "p3s.pto", "p3n.pto", &touched, &part).is_ok() {
            let before = pto.lines.len();
            let known_lines: std::collections::HashSet<String> = pto.lines.iter().filter_map(|l| if let crate::pto::Line::C(c) = l { Some(format!("{c:?}")) } else { None }).collect();
            pto.lines.extend(Pto::load(&dir.join("p3n.pto"))?.lines.into_iter().filter(|l| {
                let crate::pto::Line::C(c) = l else { return false };
                let (a, b) = (c.get_f64("n").unwrap_or(-1.0) as usize, c.get_f64("N").unwrap_or(-1.0) as usize);
                first.missing.contains(&(a.min(b), a.max(b))) && !known_lines.contains(&format!("{c:?}"))
            }));
            if pto.lines.len() > before {
                crate::place::place(&mut pto, &group, known);
            }
        }
        ctx.check()?;
    }
    if crate::place::drop_false_pairs(&mut pto, &group) > 0 {
        crate::place::place(&mut pto, &group, known);
    }
    pto.save(&dir.join("p3p.pto"))?;
    pto.save(&dir.join("p4.pto"))?;
    Ok(true)
}

/// autooptimiser: positions, then lens (and exposure if `photometric`) when
/// the matches allow.
/// `fov`: the field of view is known (measured from a video): if the lens
/// optimisation wanders far from it (false matches in a featureless sky can
/// shrink it to half), only the positions are optimised.
fn optimise(engine: &Engine, dir: &Path, input: &str, output: &str, fov: Option<f64>, photometric: bool, ctx: &JobCtx) -> Result<()> {
    ctx.report("align", "Alignement des images…", 0.0);
    let n = Pto::load(&dir.join(input))?.image_count();
    let run = |mode: &str| -> Result<()> {
        // the images are added one by one, each time a little slower; then the lens
        let (mut passes, expected) = (0usize, (n as f32 * 1.6).max(4.0));
        let mut a = args(&[mode, "-l", "-s", "-o", output, input]);
        if photometric {
            a.insert(1, "-m".into());
        }
        engine.run("autooptimiser", &a, dir, ctx, &mut |l| {
            if l.contains("Optimizing Variables") {
                passes += 1;
                let share = |k: usize| 1.0 - (-2.5 * (k as f32 / expected).powi(2)).exp();
                ctx.detail("align", "Alignement des images…", format!("passe {passes}"), share(passes - 1), share(passes));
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
pub fn align(engine: &Engine, dir: &Path, images: &[PathBuf], opts: &AlignOptions, ctx: &JobCtx) -> Result<(PathBuf, PanoInfo, Vec<Option<PathBuf>>)> {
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
    // shares of the time: matches first, by far
    let (w_cp, w_opt) = match (opts.sequential, opts.recorded, initial.is_some()) {
        (false, ..) => (0.7, 0.85),
        (true, true, _) => (0.75, 0.85),
        (true, false, true) => (0.75, 0.88),
        (true, false, false) => (0.4, 0.5),
    };
    // second pass over the sequence, when there is one
    let w_again = if initial.is_some() { 0.93 } else { 0.85 };
    let fov_guard = if opts.sequential { opts.hfov } else { None };
    let mut groups;
    // images placed from the motion only: not worth looking for their matches
    let hopeless: &[usize] = if initial.is_some() { &opts.unreliable } else { &[] };
    let split = |groups: &[Vec<usize>]| groups.iter().filter(|g| g.iter().any(|i| !hopeless.contains(i))).count() > 1;
    if opts.sequential {
        // neighbours in time, plus (with the motion estimate) neighbours in space:
        // rows, going back, coming full circle…
        // (recorded orientations are right everywhere: neighbours in space are enough)
        if initial.is_some() && opts.recorded {
            run_cpfind(engine, dir, &celeste(args(&["--prealigned"])), "p0.pto", "p1.pto", n, &ctx.sub(0.02, w_cp * 0.8))?;
        } else {
            let twice = initial.is_some();
            let mode = celeste(args(&["--linearmatch", "--linearmatchlen=3"]));
            if twice {
                let _ = std::fs::remove_dir_all(dir.join(KEYS));
                std::fs::create_dir_all(dir.join(KEYS))?;
            }
            run_cpfind(engine, dir, &if twice { keeping(mode) } else { mode }, "p0.pto", "p1.pto", n, &ctx.sub(0.02, w_cp * 0.4))?;
        }
        if initial.is_some() && !opts.recorded {
            // the same images again: their keypoints are known
            let mode = celeste(args(&["--prealigned"]));
            let part = ctx.sub(w_cp * 0.4, w_cp * 0.8);
            let done = run_cpfind(engine, dir, &keeping(mode.clone()), "p0.pto", "p1s.pto", n, &part);
            let _ = std::fs::remove_dir_all(dir.join(KEYS));
            if done.is_err() || !dir.join("p1s.pto").is_file() {
                // (kept ones unreadable, for want of room for instance)
                ctx.check()?;
                run_cpfind(engine, dir, &mode, "p0.pto", "p1s.pto", n, &part)?;
            }
            merge_control_points(&dir.join("p1.pto"), &dir.join("p1s.pto"))?;
        }
        // frames of sky that Celeste left (nearly) bare: their own matches on
        // the clouds, only for them (elsewhere, matches in a featureless sky
        // do more harm than good)
        let mut needy = needy_images(&Pto::load(&dir.join("p1.pto"))?);
        needy.retain(|i| !hopeless.contains(i));
        if opts.celeste && !needy.is_empty() {
            let (mode, others) = match initial {
                Some(init) => (args(&["--prealigned"]), overlapping(&needy, init, &Pto::load(&dir.join("p0.pto"))?)),
                None => (args(&["--linearmatch", "--linearmatchlen=3"]), close_in_time(&needy, 3, n)),
            };
            run_cpfind_among(engine, dir, &mode, "p0.pto", "p1n.pto", &others, &ctx.sub(w_cp * 0.8, w_cp))?;
            merge_control_points_touching(&dir.join("p1.pto"), &dir.join("p1n.pto"), &needy)?;
        }
        groups = Pto::load(&dir.join("p1.pto"))?.connected_groups();
        if split(&groups) {
            // links missing (blur, fast move): look harder at close neighbours
            let outside: Vec<usize> = (0..n).filter(|i| !groups[0].contains(i) && !hopeless.contains(i)).collect();
            let mode = args(&["--linearmatch", "--linearmatchlen=6", "--fullscale", "--sieve1size=200"]);
            run_cpfind_among(engine, dir, &mode, "p0.pto", "p1b.pto", &close_in_time(&outside, 6, n), &ctx.sub(w_cp, w_cp + 0.05))?;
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
    ctx.report("align", "Détection des verticales…", w_cp + 0.05);
    if engine.run("linefind", &args(&["-o", "p3.pto", "p2.pto"]), dir, ctx, &mut |_| {}).is_err() {
        std::fs::copy(dir.join("p2.pto"), dir.join("p3.pto"))?;
    }
    let known = opts.hfov.is_some() || Pto::load(&dir.join("p0.pto"))?.image_f64(0, "v").is_some_and(|v| v != ASSUMED);
    if opts.sequential || !place_photos(engine, dir, known, opts, &ctx.sub(w_cp + 0.05, w_opt))? {
        optimise(engine, dir, "p3.pto", "p4.pto", fov_guard, !opts.sequential, &ctx.sub(w_cp + 0.05, w_opt))?;
    }

    // 4. sequences: with frames now placed, match every overlapping pair
    //    (closes 360° loops, links rows), then optimise again
    let mut last = "p4.pto".to_string();
    // With the motion estimate, the first pass already matched every overlapping
    // pair: a second pass is only worth it when some frames are still unlinked.
    let unlinked = split(&Pto::load(&dir.join("p4.pto"))?.connected_groups());
    // With recorded orientations it had the right overlaps from the start.
    if opts.sequential && !opts.recorded && (initial.is_none() || unlinked) {
        if let Some(init) = initial {
            // frames nothing linked yet: put them where the camera motion says
            let mut pto = Pto::load(&dir.join("p4.pto"))?;
            if !place_groups(&mut pto, init, opts).is_empty() {
                pto.save(&dir.join("p4.pto"))?;
            }
        }
        let ok = run_cpfind(engine, dir, &celeste(args(&["--prealigned"])), "p4.pto", "p5.pto", n, &ctx.sub(w_opt, w_again)).is_ok()
            && merge_control_points(&dir.join("p5.pto"), &dir.join("p4.pto")).is_ok()
            && initial.map_or(true, |init| drop_inconsistent(&dir.join("p5.pto"), init, opts).is_ok())
            && (initial.is_none() || opts.unreliable.is_empty() || drop_control_points(&dir.join("p5.pto"), &opts.unreliable).is_ok())
            && engine.run("cpclean", &args(&["-o", "p6.pto", "p5.pto"]), dir, ctx, &mut |_| {}).is_ok()
            && optimise(engine, dir, "p6.pto", "p7.pto", fov_guard, false, &ctx.sub(w_again, 0.95)).is_ok();
        // keep it only if it did not wreck the alignment (hand-held video: little roll)
        if ok && plausible(&Pto::load(&dir.join("p4.pto"))?, &Pto::load(&dir.join("p7.pto"))?) {
            last = "p7.pto".into();
        }
        ctx.check()?;
    }
    let mut placed = Vec::new();
    if let Some(init) = initial {
        let mut pto = Pto::load(&dir.join(&last))?;
        placed = place_groups(&mut pto, init, opts);
        if !placed.is_empty() {
            pto.save(&dir.join("placed.pto"))?;
            last = "placed.pto".into();
        }
    }

    // 5. every pixel: lens, sensor, small moves of the camera
    let mut straight = vec![None; n];
    {
        let mut pto = Pto::load(&dir.join(&last))?;
        let mut in_place = pto.connected_groups().into_iter().next().unwrap_or_default();
        in_place.extend(placed.iter().copied().filter(|i| !in_place.contains(i)).collect::<Vec<_>>());
        in_place.sort_unstable();
        let to = images[0].parent().unwrap_or(dir);
        if std::env::var_os("PANOCRAFT_VERBOSE").is_some() {
            // (to run it again alone: panocraft-cli refine)
            std::fs::write(dir.join("refine.json"), serde_json::to_string(&(&last, &in_place, &opts.turning))?)?;
        }
        match crate::refine::refine(&mut pto, images, &in_place, opts.turning.as_ref(), to, &ctx.sub(w_opt.max(0.85), 0.95)) {
            Ok((report, paths)) => {
                if std::env::var_os("PANOCRAFT_VERBOSE").is_some() {
                    eprintln!("accord des images : {report:?}");
                }
                pto.save(&dir.join("refined.pto"))?;
                last = "refined.pto".into();
                straight = paths;
            }
            Err(e) if crate::job::is_cancelled(&e) => return Err(e),
            // the panorama is worth having all the same
            Err(e) => eprintln!("accord des images : {e:#}"),
        }
    }
    let now: Vec<PathBuf> = images.iter().zip(&straight).map(|(i, s)| s.clone().unwrap_or_else(|| i.clone())).collect();
    let images = &now[..];

    // 6. output parameters
    ctx.report("align", "Redressement…", 0.95);
    if opts.sequential {
        // brightness and tint, now that every frame is in place
        let mut pto = Pto::load(&dir.join(&last))?;
        ctx.report("align", "Harmonisation des couleurs…", 0.96);
        let mut in_place = pto.connected_groups().into_iter().next().unwrap_or_default();
        in_place.extend(placed.iter().copied().filter(|i| !in_place.contains(i)).collect::<Vec<_>>());
        crate::exposure::balance(&mut pto, images, &in_place, opts.lens == LensType::Fisheye, false)?;
        // video frames are upright: level from them (works for spheres too, and
        // never turns the panorama upside down)
        match initial.filter(|_| opts.recorded) {
            Some(init) => level_like(&mut pto, init),
            None => level(&mut pto),
        }
        pto.save(&dir.join("levelled.pto"))?;
        engine.run("pano_modify", &args(&["--center", "--fov=AUTO", "--canvas=AUTO", "-o", "p8.pto", "levelled.pto"]), dir, ctx, &mut |_| {})?;
    } else {
        let mut pto = Pto::load(&dir.join(&last))?;
        level_photos(&mut pto, &Pto::load(&dir.join("p0.pto"))?);
        ctx.report("align", "Harmonisation des couleurs…", 0.96);
        let main = pto.connected_groups().into_iter().next().unwrap_or_default();
        crate::exposure::balance(&mut pto, images, &main, opts.lens == LensType::Fisheye, true)?;
        pto.save(&dir.join("levelled.pto"))?;
        engine.run("pano_modify", &args(&["--center", "--fov=AUTO", "--canvas=AUTO", "-o", "p8.pto", "levelled.pto"]), dir, ctx, &mut |_| {})?;
    }
    let out = dir.join("aligned.pto");
    let info = finalize(engine, dir, "p8.pto", &out, &placed, ctx)?;
    ctx.report("align", "Alignement terminé", 1.0);
    Ok((out, info, straight))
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
    let known: Vec<M3> = (0..pto.image_count()).filter_map(|i| cam_of(pto, i)).collect();
    if !known.is_empty() {
        turn_upright(pto, rot::level_up(&known));
    }
}

/// Same for photos; `read`: the project as first read, where a photo taken with
/// the camera on its side has the roll written in it.
fn level_photos(pto: &mut Pto, read: &Pto) {
    let main = pto.connected_groups().into_iter().next().unwrap_or_default();
    let straight = rot::from_hugin(0.0, 0.0, 0.0);
    let upright: Vec<M3> = main
        .iter()
        .filter_map(|&i| {
            let rolled = rot::from_hugin(0.0, 0.0, read.image_f64(i, "r").unwrap_or(0.0));
            Some(rot::mul(&rot::mul(&straight, &rot::transpose(&rolled)), &cam_of(pto, i)?))
        })
        .collect();
    if !upright.is_empty() {
        turn_upright(pto, rot::level_up(&upright));
    }
}

/// Same, with the vertical of the recorded orientations `initial`: pictures
/// alone cannot tell a drone that leans into the wind from a sloping horizon.
fn level_like(pto: &mut Pto, initial: &[[f64; 3]]) {
    let main = pto.connected_groups().into_iter().next().unwrap_or_default();
    // where each image, by its recorded orientation, puts the vertical
    let mut up = [0.0; 3];
    for i in main {
        if let (Some(c), Some(e)) = (cam_of(pto, i), initial.get(i)) {
            let in_camera = rot::apply(&rot::from_hugin(e[0], e[1], e[2]), rot::UP);
            up = rot::add(up, rot::apply(&rot::transpose(&c), in_camera));
        }
    }
    if rot::norm(up) > 1e-6 {
        turn_upright(pto, rot::normalize(up));
    }
}

/// Turns the whole panorama so that the direction `up` points up.
fn turn_upright(pto: &mut Pto, up: rot::V3) {
    let n = pto.image_count();
    let cams: Vec<Option<M3>> = (0..n).map(|i| cam_of(pto, i)).collect();
    let mt = rot::transpose(&rot::align_vectors(up, rot::UP));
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
/// relative to the main group, where the motion estimate put it. Groups whose
/// place is not known ([`AlignOptions::stretches`]) stay out. Returns the
/// moved images.
pub fn place_groups(pto: &mut Pto, initial: &[[f64; 3]], opts: &AlignOptions) -> Vec<usize> {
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
    let stretch = |i: usize| opts.stretches.get(i).copied().unwrap_or(Some(0));
    let mut moved = Vec::new();
    for g in &groups[1..] {
        // images of the main group this one can be placed from
        let mut near: Vec<usize> = groups[0].iter().copied().filter(|&m| stretch(m).is_some() && g.iter().any(|&i| stretch(i) == stretch(m))).collect();
        if opts.recorded {
            // each recorded orientation is off by a few degrees, in its own
            // way: agree with the images shown next to these
            let cam = |i: usize| initial.get(i).map(|e| rot::from_hugin(e[0], e[1], e[2]));
            let away = |m: usize| g.iter().filter_map(|&i| Some(rot::angle_between(&cam(i)?, &cam(m)?))).fold(f64::MAX, f64::min);
            near.sort_by(|&a, &b| away(a).total_cmp(&away(b)));
            near.truncate(6);
        }
        let Some(main) = offset(pto, &near) else { continue };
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
    fn photos_end_up_upright() {
        // held normally, then with the camera on its side (as its EXIF tells),
        // the whole placed anyhow
        for roll in [0.0, 90.0] {
            let read = Pto::parse(&format!("p f2 w100 h50 v360\n{}", (0..5).map(|_| format!("i w40 h30 f0 v60 r{roll} p0 y0 n\"a.jpg\"\n")).collect::<String>()));
            let any = rot::transpose(&rot::from_hugin(20.0, 65.0, 130.0));
            let mut t = String::from("p f2 w100 h50 v360\n");
            for i in 0..5 {
                let (y, p, r) = rot::to_hugin(&rot::mul(&rot::from_hugin(i as f64 * 40.0, -10.0, roll), &any));
                t += &format!("i w40 h30 f0 v60 r{r} p{p} y{y} n\"a.jpg\"\n");
            }
            for i in 0..4 {
                t += &format!("c n{i} N{} x1 y1 X1 Y1 t0\n", i + 1);
            }
            let mut pto = Pto::parse(&t);
            level_photos(&mut pto, &read);
            for i in 0..5 {
                let (_, p, r) = rot::to_hugin(&cam_of(&pto, i).unwrap());
                assert!((p + 10.0).abs() < 0.5 && (r - roll).abs() < 0.5, "{i}: {p} {r}");
            }
        }
    }

    #[test]
    fn threads_of_cpfind_on_a_phone() {
        let free = Some(5_120_000_000);
        let (video, photo, huge) = (3840 * 2160, 4080 * 3060, 16320 * 12240);
        assert_eq!(threads_for(8, video, false, free), 7);
        assert_eq!(threads_for(8, photo, false, free), 7);
        assert_eq!(threads_for(4, photo, false, free), 4);
        assert_eq!(threads_for(8, photo, true, free), 4);
        assert_eq!(threads_for(8, huge, false, free), 1);
        assert_eq!(threads_for(8, huge, true, Some(1 << 30)), 1);
        assert_eq!(threads_for(8, video, false, None), 2);
    }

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
        let moved = place_groups(&mut pto, &[[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [60.0, 5.0, 0.0]], &AlignOptions::default());
        assert_eq!(moved, vec![2]);
        assert!((pto.image_f64(2, "y").unwrap() - 70.0).abs() < 1e-6);
        assert!((pto.image_f64(2, "p").unwrap() - 5.0).abs() < 1e-6);
        assert!(pto.image_f64(2, "r").unwrap().abs() < 1e-6);
    }

    #[test]
    fn part_of_a_project_keeps_its_lens() {
        let pto = Pto::parse("p f2 w360 h180 v360\ni w100 h80 v60 a0.01 y0 p0 r0 n\"0\"\ni w100 h80 v=0 a=0 y10 p0 r0 n\"1\"\ni w100 h80 v=0 a=0 y20 p0 r0 n\"2\"\n# end\nv y1\nv\nc n0 N1 x1 y1 X1 Y1 t0\n");
        let part = sub_project(&pto, &[1, 2]);
        assert_eq!(part.image_count(), 2);
        assert_eq!(part.control_point_count(), 0);
        assert_eq!((part.image_f64(0, "v"), part.image_f64(1, "a"), part.image_f64(1, "y")), (Some(60.0), Some(0.01), Some(20.0)));
        assert!(part.to_text().find("n\"2\"").unwrap() < part.to_text().find("# end").unwrap());
        assert!(!part.to_text().contains("v y1"), "variables of missing images");
        assert_eq!(close_in_time(&[5], 2, 7), vec![3, 4, 5, 6]);
        let est: Vec<[f64; 3]> = (0..12).map(|i| [i as f64 * 30.0, 0.0, 0.0]).collect();
        assert_eq!(overlapping(&[0], &est, &pto), vec![0, 1, 2, 10, 11]);
    }

    #[test]
    fn lost_stretches_are_left_out() {
        // 0-1 linked, 2 filmed right after them, 3 after a loss, 4 lost
        let mut pto = Pto::parse("p f1 w100 h50 v90\ni w10 h10 y0 p0 r0 n\"a\"\ni w10 h10 y30 p0 r0 n\"b\"\ni w10 h10 y0 p0 r0 n\"c\"\ni w10 h10 y0 p0 r0 n\"d\"\ni w10 h10 y0 p0 r0 n\"e\"\nc n0 N1 x1 y1 X1 Y1 t0\n");
        let est = [[0.0; 3], [30.0, 0.0, 0.0], [60.0, 0.0, 0.0], [90.0, 0.0, 0.0], [120.0, 0.0, 0.0]];
        let opts = AlignOptions { stretches: vec![Some(0), Some(0), Some(0), Some(1), None], ..Default::default() };
        assert_eq!(place_groups(&mut pto, &est, &opts), vec![2]);
    }

    #[test]
    fn recorded_vertical_is_trusted() {
        // the drone leans 9° into the wind: its pictures roll as it turns,
        // which looks like a level sweep of a sloping world
        let est: Vec<[f64; 3]> = (0..12).map(|i| [i as f64 * 30.0, 0.0, 9.0 * (i as f64 * 30.0).to_radians().cos()]).collect();
        let slope = rot::exp([0.1, 0.05, 0.3]);
        let mut text = String::from("p f2 w360 h180 v360\n");
        for (i, e) in est.iter().enumerate() {
            let (y, p, r) = rot::to_hugin(&rot::mul(&rot::from_hugin(e[0], e[1], e[2]), &slope));
            text.push_str(&format!("i w100 h80 v60 y{y} p{p} r{r} n\"{i}\"\n"));
        }
        for i in 1..12 {
            text.push_str(&format!("c n{} N{i} x1 y1 X1 Y1 t0\n", i - 1));
        }
        let mut pto = Pto::parse(&text);
        level_like(&mut pto, &est);
        for (i, e) in est.iter().enumerate() {
            assert!(pto.image_f64(i, "p").unwrap().abs() < 0.01 && (pto.image_f64(i, "r").unwrap() - e[2]).abs() < 0.01);
        }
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
