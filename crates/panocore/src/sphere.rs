//! The panorama already blended, as part of a sphere: showing it under another
//! angle or projection is then a matter of reprojecting one picture, instead of
//! projecting and blending all the images again.
//!
//! Only for the previews: exports always start from the original images.

use crate::blend;
use crate::engine::Engine;
use crate::imageops;
use crate::job::JobCtx;
use crate::pto::{CropLrtb, Pto};
use crate::render;
use crate::rot;
use anyhow::{anyhow, bail, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Most pixels kept.
const MAX_PIXELS: f64 = 9_000_000.0;

/// An equirectangular picture of the panorama as it was aligned.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sphere {
    /// File name, in the folder given to [`Sphere::build`].
    pub file: String,
    pub width: u32,
    pub height: u32,
    /// Size of the whole sphere, and place of this picture on it.
    pub full_width: u32,
    pub x: i64,
    pub y: i64,
}

impl Sphere {
    /// Blends `images` of the aligned project `pto` (already on proxies) with
    /// enough detail for previews about `view_width` pixels wide.
    /// `hfov`, `vfov`: extent of the panorama.
    pub fn build(engine: &Engine, dir: &Path, pto: &Pto, images: &[usize], hfov: f64, vfov: f64, view_width: u32, ctx: &JobCtx) -> Result<Sphere> {
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        std::fs::create_dir_all(dir)?;
        // pixels per degree: sharper than the previews, not more than the images
        let native = images.iter().filter_map(|&i| Some(pto.image_size(i)?.0 as f64 / pto.image_f64(i, "v")?.max(1.0))).fold(0.0, f64::max);
        let area = (hfov.min(360.0) * vfov.clamp(1.0, 180.0) * 1.15).min(360.0 * 180.0);
        let ppd = (view_width as f64 / hfov.clamp(20.0, 360.0) * 1.8).min(native * 1.2).min((MAX_PIXELS / area).sqrt()).max(4.0);
        let full_width = ((ppd * 180.0).round() as u32) * 2;
        let mut p = pto.clone();
        if let Some(l) = p.p_mut() {
            l.set("f", "2");
            l.set("v", "360");
            l.remove("P");
        }
        p.set_canvas(full_width, full_width / 2);
        p.set_crop(None);
        p.set_output_format("TIFF_m c:LZW r:CROP");
        render::project_images(engine, dir, &p, images, &ctx.sub(0.0, 0.7))?;
        let layers = render::layers(dir)?;
        // what they cover
        let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, 0, 0);
        for l in &layers {
            let (x, y) = imageops::tiff_position(l)?;
            let (w, h) = image::image_dimensions(l)?;
            (x0, y0) = (x0.min(x), y0.min(y));
            (x1, y1) = (x1.max(x + w as i64), y1.max(y + h as i64));
        }
        let (fw, fh) = (full_width as i64, full_width as i64 / 2);
        let wrap = x0 <= 0 && x1 >= fw;
        // a pixel around: the edges are edges, not the borders of the canvas
        let (x0, y0, x1, y1) = ((x0 - 1).max(0), (y0 - 1).max(0), (x1 + 1).min(fw), (y1 + 1).min(fh));
        let (width, height) = ((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
        let n = layers.len();
        let bctx = ctx.sub(0.7, 1.0);
        // the same way as for the export: what is shown is what will be saved
        let img = match crate::merge::merge(&layers, CropLrtb { left: x0, right: x1, top: y0, bottom: y1 }, wrap, &bctx) {
            Ok(mut img) => {
                render::small_holes(&mut img, wrap && (y0, y1) == (0, fh), wrap, ctx)?;
                img.into_rgba8()
            }
            Err(e) if crate::job::is_cancelled(&e) => return Err(e),
            Err(_) => blend::blend_region(&layers, (x0, y0, width, height), wrap, &|k| bctx.count("blend", "Fusion des images…", k, n, "images"))?,
        };
        for l in layers {
            let _ = std::fs::remove_file(l);
        }
        ctx.check()?;
        let file = "sphere.tif".to_string();
        img.save(dir.join(&file))?;
        Ok(Sphere { file, width, height, full_width, x: x0, y: y0 })
    }

    /// Project showing this picture (`file`) with the projection, field of view
    /// and canvas of `view`, a turned version of the project `aligned`.
    fn project(&self, file: &str, aligned: &Pto, view: &Pto) -> Result<Pto> {
        let cam = |p: &Pto| -> Option<rot::M3> { Some(rot::from_hugin(p.image_f64(0, "y")?, p.image_f64(0, "p")?, p.image_f64(0, "r")?)) };
        let (before, after) = (cam(aligned).ok_or_else(|| anyhow!("projet sans image"))?, cam(view).ok_or_else(|| anyhow!("projet sans image"))?);
        // the sphere turns with the images on it
        let turn = rot::mul(&rot::transpose(&before), &after);
        let (y, p, r) = rot::to_hugin(&rot::mul(&rot::from_hugin(0.0, 0.0, 0.0), &turn));
        let mut head = view.p().cloned().ok_or_else(|| anyhow!("projet sans sortie"))?;
        head.set("E", "0");
        head.remove("S");
        let v = self.width as f64 * 360.0 / self.full_width as f64;
        // from the middle of this picture to the middle of the sphere
        let d = self.full_width as f64 / 2.0 - (self.x as f64 + self.width as f64 / 2.0);
        let e = self.full_width as f64 / 4.0 - (self.y as f64 + self.height as f64 / 2.0);
        let line = format!(
            "i w{} h{} f4 v{v} Ra0 Rb0 Rc0 Rd0 Re0 Eev0 Er1 Eb1 r{r} p{p} y{y} TrX0 TrY0 TrZ0 Tpy0 Tpp0 j0 a0 b0 c0 d{d} e{e} g0 t0 Va1 Vb0 Vc0 Vd0 Vx0 Vy0 Vm5 n\"{}\"",
            self.width,
            self.height,
            file
        );
        let mut out = Pto::parse(&line);
        out.lines.insert(0, crate::pto::Line::P(head));
        Ok(out)
    }

    /// The panorama as seen in `view` (see [`Sphere::project`]), on its whole canvas.
    pub fn show(&self, engine: &Engine, dir: &Path, aligned: &Pto, view: &Pto, ctx: &JobCtx) -> Result<RgbaImage> {
        // a relative name: nona runs in `dir`
        let mut p = self.project(&self.file, aligned, view)?;
        p.set_output_format("TIFF_m c:NONE r:CROP");
        p.save(&dir.join("view.pto"))?;
        let args = ["-m", "TIFF_m", "-z", "NONE", "-o", "view", "view.pto"];
        engine.run("nona", &args, dir, ctx, &mut |_| {})?;
        let out = dir.join("view0000.tif");
        if !out.is_file() {
            bail!("rien à montrer sous cet angle");
        }
        let (w, h) = p.canvas();
        let img = imageops::read_positioned_tiff(&out, CropLrtb { left: 0, right: w as i64, top: 0, bottom: h as i64 })?;
        let _ = std::fs::remove_file(&out);
        Ok(img.img.into_rgba8())
    }
}
