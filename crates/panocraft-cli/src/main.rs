//! `panocraft-cli stitch photos/*.jpg -o pano.jpg` — the whole PanoCraft
//! pipeline without the UI.

use anyhow::{anyhow, bail, Result};
use panocore::crop::NRect;
use panocore::engine::Engine;
use panocore::export::Format;
use panocore::job::JobCtx;
use panocore::project::{ExportOptions, FillMode, Project, StitchSettings, View};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const USAGE: &str = "Usage:
  panocraft-cli stitch <photos…|video> -o <sortie.jpg|png|tif> [options]
  panocraft-cli check
  panocraft-cli analyze <vidéo> [--hfov 65] [--frames 0,120,…]
                        mouvement de la caméra et images retenues (diagnostic)

Options de stitch :
  --projection auto|rectilinear|cylindrical|spherical|panini|mercator|fisheye|little_planet
  --rotate Y,P,R        rotation en degrés (lacet, tangage, roulis)
  --crop auto|all       auto = plus grand rectangle sans vide (défaut), all = tout le contenu
  --fill none|fast      complétion des zones vides (défaut : none)
  --scale 0.5           taille de sortie (1 = 100 %)
  --quality 92          qualité JPEG
  --lens rectilinear|fisheye   --hfov 65   (vidéo : mesuré si absent)
  --start 1.5 --end 8   (vidéo) plage en secondes
  --step 0.4            (vidéo) part de vue nouvelle exigée de chaque image retenue
  --preview out.png     enregistre aussi l'aperçu rapide
  --project p.panocraft enregistre aussi le projet (il peut servir d'entrée à la place des photos)
  --sphere              aperçus tirés d'une sphère fusionnée, comme dans l'application
  --verbose             toute la progression
  --keep                conserve le dossier de travail";

fn main() {
    if let Err(e) = run() {
        eprintln!("erreur : {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let engine = Engine::discover();
    match args.first().map(String::as_str) {
        Some("check") => {
            for s in engine.status() {
                println!("{:14} {}", s.name, if s.found { "ok" } else { "MANQUANT" });
            }
            Ok(())
        }
        Some("merge") => {
            // joins layers written by nona (debugging aid): merge <sortie> <largeur> <hauteur> <0|1> <couches…>
            let (w, h): (i64, i64) = (args[2].parse()?, args[3].parse()?);
            let files: Vec<PathBuf> = args[5..].iter().map(PathBuf::from).collect();
            let t = Instant::now();
            let img = panocore::merge::merge(&files, panocore::pto::CropLrtb { left: 0, right: w, top: 0, bottom: h }, args[4] == "1", &JobCtx::silent())?;
            println!("{:.2} s", t.elapsed().as_secs_f32());
            img.to_rgb8().save(&args[1])?;
            Ok(())
        }
        Some("refine") => {
            // agreement of the pictures of a kept project (debugging aid): refine <dossier>/align <sortie>
            let (dir, out) = (PathBuf::from(&args[1]), PathBuf::from(&args[2]));
            let (last, used, turning): (String, Vec<usize>, Option<panocore::refine::Turning>) = serde_json::from_str(&std::fs::read_to_string(dir.join("refine.json"))?)?;
            let mut pto = panocore::pto::Pto::load(&dir.join(last))?;
            let images: Vec<PathBuf> = (0..pto.image_count()).filter_map(|i| pto.image_path(i)).map(PathBuf::from).collect();
            std::fs::create_dir_all(&out)?;
            let t = Instant::now();
            let (report, _) = panocore::refine::refine(&mut pto, &images, &used, turning.as_ref(), &out, &JobCtx::silent())?;
            pto.save(&out.join("refined.pto"))?;
            println!("{report:#?}\n{:.1} s", t.elapsed().as_secs_f32());
            Ok(())
        }
        Some("stitch") => stitch(&engine, &args[1..]),
        Some("analyze") => {
            // camera motion and frame selection of a video (debugging aid)
            let path = PathBuf::from(args.get(1).ok_or_else(|| anyhow!("analyze <vidéo>"))?);
            let info = panocore::video::probe(&engine, &path)?;
            let fov = args.iter().position(|a| a == "--hfov").and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<f64>().ok());
            let m = panocore::video::analyze(&engine, &path, &info, Default::default(), false, fov.map(|f| panocore::video::hfov_for(&info, f)), &JobCtx::silent())?;
            let sel = panocore::video::select(&m, Default::default())?;
            let blur = panocore::video::motion_blurred(&m.frames);
            let lost = m.frames.iter().filter(|f| f.confidence == 0.0).count();
            println!(
                "{} images analysées, {} retenues, déplacement total {:.2} largeurs, champ horizontal {:.1}° ({}), suivi perdu sur {} images, orientation enregistrée par la caméra : {}",
                m.frames.len(),
                sel.len(),
                panocore::video::travel(&m.frames),
                m.hfov,
                if m.hfov_measured { "mesuré" } else { "supposé" },
                lost,
                if m.recorded { "oui" } else { "non" }
            );
            // --frames 0,360,…: orientation of given frames instead of the selection
            let listed: Option<Vec<usize>> = args.iter().position(|a| a == "--frames").and_then(|i| args.get(i + 1)).map(|v| {
                v.split(',').filter_map(|x| x.trim().parse::<usize>().ok()).filter_map(|f| m.frames.iter().position(|fr| fr.index >= f)).collect()
            });
            println!("{} images complètes retenues sur {}", sel.iter().filter(|&&i| m.frames[i].key).count(), sel.len());
            println!("vue manquée par la sélection : {:.2} % de la sphère", 100.0 * panocore::video::missed_view(&m, &sel));
            for &i in listed.as_ref().unwrap_or(&sel) {
                let [y, p, r] = m.hugin(i);
                let f = &m.frames[i];
                println!("image {:5}  lacet {y:7.1}°  tangage {p:6.1}°  roulis {r:6.1}°  netteté {:8.1}  fiabilité {:.2}  vitesse {:.3}{}{}", f.index, f.sharpness, f.confidence, f.speed, if f.key { "  complète" } else { "" }, if blur[i] { "  (bougé)" } else { "" });
            }
            Ok(())
        }
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}

fn parse<T: std::str::FromStr>(v: Option<&String>, name: &str) -> Result<T> {
    v.ok_or_else(|| anyhow!("valeur manquante pour {name}"))?.parse().map_err(|_| anyhow!("valeur invalide pour {name}"))
}

fn enum_arg<T: serde::de::DeserializeOwned>(v: Option<&String>, name: &str) -> Result<T> {
    let v = v.ok_or_else(|| anyhow!("valeur manquante pour {name}"))?;
    serde_json::from_value(serde_json::Value::String(v.clone())).map_err(|_| anyhow!("valeur invalide pour {name} : {v}"))
}

fn stitch(engine: &Engine, args: &[String]) -> Result<()> {
    let mut inputs = Vec::new();
    let mut out: Option<PathBuf> = None;
    let mut settings = StitchSettings::default();
    let mut view = View::default();
    let mut crop_all = false;
    let mut fill = FillMode::None;
    let mut scale = 1.0;
    let mut quality = 92u8;
    let mut preview_out: Option<PathBuf> = None;
    let mut keep = false;
    let mut sphere = false;
    let mut project_out: Option<PathBuf> = None;
    let mut verbose = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--output" => out = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("-o sans fichier"))?)),
            "--projection" => view.projection = enum_arg(it.next(), a)?,
            "--rotate" => {
                let v: Vec<f64> = it.next().ok_or_else(|| anyhow!("--rotate Y,P,R"))?.split(',').map(|x| x.trim().parse().unwrap_or(0.0)).collect();
                view.yaw = *v.first().unwrap_or(&0.0);
                view.pitch = *v.get(1).unwrap_or(&0.0);
                view.roll = *v.get(2).unwrap_or(&0.0);
            }
            "--crop" => crop_all = it.next().map(|v| v == "all").unwrap_or(false),
            "--fill" => fill = enum_arg(it.next(), a)?,
            "--scale" => scale = parse(it.next(), a)?,
            "--quality" => quality = parse(it.next(), a)?,
            "--lens" => settings.lens = enum_arg(it.next(), a)?,
            "--hfov" => settings.hfov = Some(parse(it.next(), a)?),
            "--start" => settings.range.start = Some(parse(it.next(), a)?),
            "--end" => settings.range.end = Some(parse(it.next(), a)?),
            "--step" => settings.video_step = parse(it.next(), a)?,
            "--preview" => preview_out = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--preview sans fichier"))?)),
            "--keep" => keep = true,
            // previews as the app makes them: one blended sphere, then views of it
            "--sphere" => sphere = true,
            "--project" => project_out = Some(PathBuf::from(it.next().ok_or_else(|| anyhow!("--project sans fichier"))?)),
            // every piece of news, to look for silences
            "--verbose" => verbose = true,
            s if s.starts_with('-') => bail!("option inconnue : {s}\n\n{USAGE}"),
            s => inputs.push(PathBuf::from(s)),
        }
    }
    let out = out.ok_or_else(|| anyhow!("précisez le fichier de sortie avec -o"))?;
    let format = Format::from_path(&out).ok_or_else(|| anyhow!("extension de sortie non gérée (jpg, png, tif)"))?;
    engine.ensure_ready()?;

    let t0 = Instant::now();
    let last = Arc::new(Mutex::new((String::new(), -1i32)));
    let ctx = JobCtx::new(Arc::new(AtomicBool::new(false)), move |e| {
        let mut l = last.lock().unwrap();
        let pct = (e.progress * 100.0) as i32;
        if verbose {
            eprintln!("[{:7.2}s] {:5.1}% {:9} {} {}", t0.elapsed().as_secs_f32(), e.progress * 100.0, e.stage, e.label, e.detail);
        } else if l.0 != e.label || pct >= l.1 + 5 {
            eprintln!("[{:6.1}s] {:3}%  {:9} {} {}", t0.elapsed().as_secs_f32(), pct, e.stage, e.label, e.detail);
            *l = (e.label.clone(), pct);
        }
    });

    let mut project;
    let info = if inputs.len() == 1 && panocore::file::is_project(&inputs[0]) {
        project = panocore::file::open(&inputs[0], &ctx.sub(0.0, 0.1))?.project;
        project.info.clone().ok_or_else(|| anyhow!("ce projet n'est pas encore assemblé"))?
    } else {
        project = Project::create(engine, &inputs)?;
        eprintln!("dossier de travail : {}", project.dir.display());
        project.prepare(engine, &settings, &ctx.sub(0.0, 0.15))?;
        eprintln!("{} images", project.images.len());
        project.align(engine, &settings, &ctx.sub(0.15, 0.6))?
    };
    eprintln!(
        "aligné : projection {} · {:.0}°×{:.0}° · {}×{} · 360°={} sphère={} · {} points · non reliées : {:?} · placées d'après le mouvement : {:?} · rendues : {}",
        info.projection, info.hfov, info.vfov, info.width, info.height, info.is360, info.full_sphere, info.control_points, info.unconnected_images, info.approx_images, info.used_images.len()
    );
    if sphere {
        project.prepare_views(engine, 2200, &ctx.sub(0.59, 0.6))?;
    }
    if view != View::default() {
        let i = project.set_view(engine, view, &ctx.sub(0.6, 0.62))?;
        eprintln!("vue : projection {} · {:.0}°×{:.0}° · {}×{}", i.projection, i.hfov, i.vfov, i.width, i.height);
    }
    let preview = project.preview(engine, 2000, &ctx.sub(0.62, 0.7))?;
    eprintln!("aperçu {}×{} · couverture {:.1} % · recadrage auto {:?}", preview.width, preview.height, preview.coverage * 100.0, preview.autocrop);
    if let Some(p) = &project_out {
        panocore::file::save(&project, Some(&preview), &[], serde_json::Value::Null, p, &JobCtx::silent())?;
        eprintln!("projet enregistré : {}", p.display());
    }
    if let Some(p) = &preview_out {
        std::fs::copy(&preview.path, p)?;
    }
    let crop = if crop_all || fill != FillMode::None { if fill != FillMode::None { preview.bounds } else { NRect::FULL } } else { preview.autocrop };

    let res = project.export(engine, &ExportOptions { path: out.clone(), format, jpeg_quality: quality, scale, crop, fill }, &ctx.sub(0.7, 1.0))?;
    eprintln!("✔ {} ({}×{}, {} pixels complétés) en {:.1}s", res.path.display(), res.width, res.height, res.filled_pixels, t0.elapsed().as_secs_f32());
    if !keep {
        project.discard();
    }
    Ok(())
}
