//! PanoCraft projects (`.panocraft`): everything needed to go on later, on this
//! computer or another, in one file.
//!
//! It is a ZIP archive:
//! ```text
//! project.json      description (see `Saved`)
//! images/…          the photos, or the frames taken from the video
//! proxy/…           their reduced copies, for the previews
//! align/…           the panorama, as Hugin projects (images named by number)
//! sphere.tif        the blended panorama (quick changes of view)
//! preview.png       the preview, as last seen
//! thumbs/…          small pictures of the import screen
//! ```
//! A video is not copied, only the place where it was: without it the panorama
//! can still be adjusted and exported, but not assembled again.

use crate::align::PanoInfo;
use crate::job::JobCtx;
use crate::project::{Preview, Project, Source, View};
use crate::pto::Pto;
use crate::sphere::Sphere;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const EXTENSION: &str = "panocraft";
/// Raised when older versions of PanoCraft could no longer read the files.
const FORMAT: u32 = 1;

pub fn is_project(p: &Path) -> bool {
    p.extension().map_or(false, |e| e.eq_ignore_ascii_case(EXTENSION))
}

#[derive(Serialize, Deserialize)]
struct Saved {
    format: u32,
    app: String,
    source: Source,
    /// Place of the video from the folder of the project.
    #[serde(default)]
    video_nearby: Option<PathBuf>,
    /// File names in `images/`, in order.
    images: Vec<String>,
    #[serde(default)]
    thumbs: Vec<String>,
    #[serde(default)]
    panorama: Option<Panorama>,
    /// State of the interface, not interpreted here.
    #[serde(default)]
    ui: serde_json::Value,
}

/// An assembled panorama.
#[derive(Serialize, Deserialize)]
struct Panorama {
    /// Reduced copy of each image (`None`: the image itself), and its scale.
    proxies: Vec<(Option<String>, f64)>,
    view: View,
    info: PanoInfo,
    align_info: PanoInfo,
    sphere: Option<Sphere>,
    preview: Preview,
}

/// A project read from a file.
pub struct Opened {
    pub project: Project,
    pub preview: Option<Preview>,
    pub thumbs: Vec<PathBuf>,
    pub ui: serde_json::Value,
    /// The video is not where it was any more.
    pub video_missing: bool,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Copies files into the archive, telling how much is done.
struct Packer<'a> {
    zip: ZipWriter<std::io::BufWriter<std::fs::File>>,
    done: u64,
    total: u64,
    ctx: &'a JobCtx,
}

const SAVING: &str = "Enregistrement du projet…";
const OPENING: &str = "Ouverture du projet…";
const MB: u64 = 1_000_000;

impl Packer<'_> {
    fn add(&mut self, name: &str, file: &Path, compress: bool) -> Result<()> {
        let mut f = std::fs::File::open(file).with_context(|| format!("lecture de {}", file.display()))?;
        let method = if compress { CompressionMethod::Deflated } else { CompressionMethod::Stored };
        let large = f.metadata()?.len() > u32::MAX as u64 / 2;
        self.zip.start_file(name, SimpleFileOptions::default().compression_method(method).large_file(large))?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            self.ctx.check()?;
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            self.zip.write_all(&buf[..n])?;
            self.done += n as u64;
            self.ctx.count("save", SAVING, (self.done / MB) as usize, (self.total / MB) as usize, "Mo");
        }
    }

    fn text(&mut self, name: &str, text: &str) -> Result<()> {
        self.zip.start_file(name, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
        Ok(self.zip.write_all(text.as_bytes())?)
    }
}

/// The project with its images named by number: the paths of this computer mean
/// nothing elsewhere.
fn portable(path: &Path) -> Result<String> {
    let mut p = Pto::load(path)?;
    for (i, img) in p.images_mut().into_iter().enumerate() {
        img.set_str("n", &i.to_string());
    }
    Ok(p.to_text())
}

/// Writes `project` to `path`. `ui`: state of the interface, given back by
/// [`open`]. The file is only replaced once the new one is complete.
pub fn save(project: &Project, preview: Option<&Preview>, thumbs: &[PathBuf], ui: serde_json::Value, path: &Path, ctx: &JobCtx) -> Result<()> {
    // the photos themselves before the panorama is assembled, their working copies after
    let images: Vec<PathBuf> = match &project.source {
        _ if !project.images.is_empty() => project.images.clone(),
        Source::Photos { files } => files.clone(),
        Source::Video { .. } => vec![],
    };
    let numbered: Vec<String> = images.iter().enumerate().map(|(i, p)| format!("{i:04}.{}", p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "jpg".into()))).collect();
    let thumbs: Vec<&PathBuf> = thumbs.iter().filter(|t| t.is_file()).collect();
    let folder = path.parent().unwrap_or(Path::new("."));
    let video_nearby = match &project.source {
        Source::Video { file, .. } => file.strip_prefix(folder).ok().map(Path::to_path_buf),
        _ => None,
    };
    let state = project.assembled().zip(preview);
    let mut files: Vec<(String, PathBuf, bool)> = images.iter().zip(&numbered).map(|(p, n)| (format!("images/{n}"), p.clone(), false)).collect();
    files.extend(thumbs.iter().map(|t| (format!("thumbs/{}", name_of(t)), t.to_path_buf(), false)));
    let panorama = state.as_ref().map(|(s, preview)| {
        let proxies = s
            .proxies
            .iter()
            .zip(&images)
            .map(|((p, scale), image)| {
                let p = Path::new(p);
                if p == image.as_path() {
                    return (None, *scale);
                }
                files.push((format!("proxy/{}", name_of(p)), p.to_path_buf(), false));
                (Some(name_of(p)), *scale)
            })
            .collect();
        files.push(("preview.png".into(), preview.path.clone(), false));
        let sphere = s.sphere.filter(|x| project.sphere_dir().join(&x.file).is_file()).cloned();
        if let Some(x) = &sphere {
            files.push(("sphere.tif".into(), project.sphere_dir().join(&x.file), true));
        }
        Panorama { proxies, view: project.view, info: s.info.clone(), align_info: s.align_info.clone(), sphere, preview: Preview { path: "preview.png".into(), ..(*preview).clone() } }
    });
    let saved = Saved {
        format: FORMAT,
        app: env!("CARGO_PKG_VERSION").into(),
        source: project.source.clone(),
        video_nearby,
        images: numbered,
        thumbs: thumbs.iter().map(|t| name_of(t)).collect(),
        panorama,
        ui,
    };
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("{EXTENSION}.part"));
    let write = || -> Result<()> {
        ctx.report("save", SAVING, 0.0);
        let total = files.iter().map(|f| std::fs::metadata(&f.1).map_or(0, |m| m.len())).sum::<u64>();
        let zip = ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&tmp).with_context(|| format!("écriture de {}", path.display()))?));
        let mut out = Packer { zip, done: 0, total, ctx };
        out.text("project.json", &serde_json::to_string_pretty(&saved)?)?;
        if let Some((s, _)) = &state {
            out.text("align/aligned.pto", &portable(s.aligned)?)?;
            out.text("align/current.pto", &portable(s.current)?)?;
        }
        for (name, file, compress) in &files {
            out.add(name, file, *compress)?;
        }
        out.zip.finish()?.into_inner().map_err(|e| anyhow!("{e}"))?.sync_all()?;
        std::fs::rename(&tmp, path).with_context(|| format!("écriture de {}", path.display()))
    };
    let r = write();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Extracts files of the archive, telling how much is done.
struct Unpacker<'a, R> {
    zip: ZipArchive<R>,
    dir: &'a Path,
    done: u64,
    total: u64,
    ctx: &'a JobCtx,
}

impl<R: Read + Seek> Unpacker<'_, R> {
    /// `folder/file` (or `file`) of the archive to `to/file` in the working folder.
    fn get(&mut self, folder: &str, file: &str, to: &str) -> Result<PathBuf> {
        // names come from the archive: nothing may be written elsewhere
        if file.is_empty() || !file.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) || file.starts_with('.') {
            bail!("nom de fichier inattendu dans le projet : {file}");
        }
        let out = self.dir.join(to).join(file);
        std::fs::create_dir_all(self.dir.join(to))?;
        let mut f = self.zip.by_name(&format!("{folder}{file}")).map_err(|e| anyhow!("projet incomplet ({folder}{file}) : {e}"))?;
        let mut w = std::io::BufWriter::new(std::fs::File::create(&out)?);
        let mut buf = vec![0u8; 1 << 20];
        loop {
            self.ctx.check()?;
            let n = f.read(&mut buf)?;
            if n == 0 {
                w.flush()?;
                return Ok(out);
            }
            w.write_all(&buf[..n])?;
            self.done += n as u64;
            self.ctx.count("open", OPENING, (self.done / MB) as usize, (self.total / MB) as usize, "Mo");
        }
    }
}

/// Reads a project into a new working folder.
pub fn open(path: &Path, ctx: &JobCtx) -> Result<Opened> {
    ctx.report("open", OPENING, 0.0);
    let f = std::fs::File::open(path).with_context(|| format!("lecture de {}", path.display()))?;
    let mut zip = ZipArchive::new(std::io::BufReader::new(f)).map_err(|_| anyhow!("« {} » n'est pas un projet PanoCraft, ou le fichier est abîmé.", name_of(path)))?;
    let mut text = String::new();
    zip.by_name("project.json").map_err(|_| anyhow!("« {} » n'est pas un projet PanoCraft.", name_of(path)))?.read_to_string(&mut text)?;
    let format = serde_json::from_str::<serde_json::Value>(&text)?.get("format").and_then(|v| v.as_u64()).unwrap_or(0);
    if format > FORMAT as u64 {
        bail!("Ce projet vient d'une version plus récente de PanoCraft : mettez l'application à jour pour l'ouvrir.");
    }
    let mut saved: Saved = serde_json::from_str(&text).with_context(|| "projet illisible")?;
    let mut video_missing = false;
    if let Source::Video { file, .. } = &mut saved.source {
        if !file.is_file() {
            match saved.video_nearby.as_ref().map(|v| path.parent().unwrap_or(Path::new(".")).join(v)).filter(|v| v.is_file()) {
                Some(v) => *file = v,
                None => video_missing = true,
            }
        }
    }
    let mut project = Project::empty(saved.source.clone())?;
    let read = |project: &mut Project| -> Result<(Option<Preview>, Vec<PathBuf>)> {
        let dir = project.dir.clone();
        let total = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|f| f.size())).sum();
        let mut files = Unpacker { zip, dir: &dir, done: 0, total, ctx };
        let thumbs = saved.thumbs.iter().map(|t| files.get("thumbs/", t, "thumbs")).collect::<Result<Vec<_>>>()?;
        let photos = matches!(saved.source, Source::Photos { .. });
        // assembling again starts by emptying `src`: the photos are kept aside
        let kept = saved.images.iter().map(|n| files.get("images/", n, if photos { "originals" } else { "src" })).collect::<Result<Vec<_>>>()?;
        if let Source::Photos { files } = &mut project.source {
            *files = kept.clone();
        }
        let Some(p) = saved.panorama else { return Ok((None, thumbs)) };
        let images: Vec<PathBuf> = if photos {
            std::fs::create_dir_all(dir.join("src"))?;
            kept.iter()
                .map(|f| {
                    let to = dir.join("src").join(format!("img_{}", name_of(f)));
                    std::fs::hard_link(f, &to).or_else(|_| std::fs::copy(f, &to).map(|_| ()))?;
                    Ok(to)
                })
                .collect::<Result<_>>()?
        } else {
            kept
        };
        if p.proxies.len() != images.len() {
            bail!("projet incomplet");
        }
        let proxies = p
            .proxies
            .iter()
            .zip(&images)
            .map(|((name, scale), image)| {
                let file = match name {
                    Some(n) => files.get("proxy/", n, "proxy")?,
                    None => image.clone(),
                };
                Ok((file.to_string_lossy().into_owned(), *scale))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut placed = Vec::new();
        for name in ["aligned.pto", "current.pto"] {
            let file = files.get("align/", name, "align")?;
            let mut pto = Pto::load(&file)?;
            if pto.image_count() != images.len() {
                bail!("projet incomplet");
            }
            for (img, path) in pto.images_mut().into_iter().zip(&images) {
                img.set_str("n", &path.to_string_lossy());
            }
            pto.save(&file)?;
            placed.push(file);
        }
        let mut preview = p.preview;
        preview.path = files.get("", "preview.png", "preview")?;
        let sphere = match p.sphere {
            Some(s) => files.get("", "sphere.tif", "sphere").ok().map(|f| Sphere { file: name_of(&f), ..s }),
            None => None,
        };
        let current = placed.pop().unwrap();
        project.restore(images, proxies, placed.pop().unwrap(), current, p.view, p.info, p.align_info, sphere);
        Ok((Some(preview), thumbs))
    };
    match read(&mut project) {
        Ok((preview, thumbs)) => Ok(Opened { project, preview, thumbs, ui: saved.ui, video_missing }),
        Err(e) => {
            project.discard();
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crop::NRect;

    fn picture(p: &Path, v: u8) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(40, 30, image::Rgb([v, v, v])).save(p).unwrap();
    }

    #[test]
    fn a_project_comes_back_elsewhere() {
        let home = std::env::temp_dir().join(format!("panocraft-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let photos: Vec<PathBuf> = (0..3).map(|i| home.join(format!("été {i}.png"))).collect();
        photos.iter().enumerate().for_each(|(i, p)| picture(p, i as u8 * 50));
        let mut p = Project::empty(Source::Photos { files: photos.clone() }).unwrap();
        let ctx = JobCtx::silent();

        // before assembling: the photos themselves
        let file = home.join("à plat.panocraft");
        save(&p, None, &[], serde_json::json!({"screen": "sources"}), &file, &ctx).unwrap();
        let o = open(&file, &ctx).unwrap();
        let Source::Photos { files } = &o.project.source else { panic!() };
        assert!(o.preview.is_none() && o.ui["screen"] == "sources");
        assert_eq!(image::open(&files[2]).unwrap().to_rgb8().get_pixel(0, 0)[0], 100);
        o.project.discard();

        // assembled
        let images: Vec<PathBuf> = (0..3).map(|i| p.dir.join(format!("src/img_{i:04}.png"))).collect();
        images.iter().for_each(|f| picture(f, 7));
        let proxy = p.dir.join("proxy/prx_0001.jpg");
        picture(&proxy, 9);
        let mut text = "p f2 w100 h50 v360\n".to_string();
        images.iter().for_each(|f| text += &format!("i w40 h30 f0 v50 r0 p0 y0 n\"{}\"\n", f.display()));
        let pto = p.dir.join("a.pto");
        std::fs::write(&pto, text).unwrap();
        let shown = p.dir.join("preview/x.png");
        picture(&shown, 3);
        let info = crate::align::info_of(&Pto::load(&pto).unwrap()).unwrap();
        let proxies = vec![(images[0].to_string_lossy().into_owned(), 1.0), (proxy.to_string_lossy().into_owned(), 0.5), (images[2].to_string_lossy().into_owned(), 1.0)];
        let view = View { yaw: 12.5, ..Default::default() };
        p.restore(images, proxies, pto.clone(), pto, view, info.clone(), info.clone(), None);
        let preview = Preview { path: shown, width: 40, height: 30, autocrop: NRect::FULL, autocrop_filled: NRect::FULL, bounds: NRect::FULL, coverage: 1.0, mask: String::new(), mask_width: 0, mask_height: 0, info };
        save(&p, Some(&preview), &[], serde_json::Value::Null, &file, &ctx).unwrap();
        p.discard();
        let o = open(&file, &ctx).unwrap();
        assert_eq!(o.project.view, view);
        let now = o.project.current_pto().unwrap();
        for i in 0..3 {
            let f = PathBuf::from(now.image_path(i).unwrap());
            assert!(f.starts_with(&o.project.dir) && f.is_file(), "{}", f.display());
        }
        assert!(o.preview.unwrap().path.is_file());
        o.project.discard();

        // damaged, or something else
        let bytes = std::fs::read(&file).unwrap();
        std::fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
        assert!(open(&file, &ctx).is_err());
        std::fs::remove_dir_all(home).unwrap();
    }
}
