//! Writing the final panorama: JPEG (with GPano XMP for 360° viewers), PNG, TIFF.

use crate::job::JobCtx;
use anyhow::{bail, Context, Result};
use image::{DynamicImage, GenericImageView, Rgb, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Jpeg,
    Png,
    Tiff,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
            Format::Tiff => "tif",
        }
    }

    pub fn from_path(p: &Path) -> Option<Format> {
        match p.extension()?.to_string_lossy().to_lowercase().as_str() {
            "jpg" | "jpeg" => Some(Format::Jpeg),
            "png" => Some(Format::Png),
            "tif" | "tiff" => Some(Format::Tiff),
            _ => None,
        }
    }
}

/// Google Photo Sphere metadata, understood by Google Photos, Facebook, most 360° viewers.
#[derive(Debug, Clone, Copy)]
pub struct GPano {
    pub full_width: u32,
    pub full_height: u32,
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

impl GPano {
    pub fn xmp(&self) -> String {
        format!(
            concat!(
                "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>",
                "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
                "<rdf:Description rdf:about=\"\" xmlns:GPano=\"http://ns.google.com/photos/1.0/panorama/\"",
                " GPano:ProjectionType=\"equirectangular\" GPano:UsePanoramaViewer=\"True\"",
                " GPano:CroppedAreaImageWidthPixels=\"{}\" GPano:CroppedAreaImageHeightPixels=\"{}\"",
                " GPano:FullPanoWidthPixels=\"{}\" GPano:FullPanoHeightPixels=\"{}\"",
                " GPano:CroppedAreaLeftPixels=\"{}\" GPano:CroppedAreaTopPixels=\"{}\"",
                " GPano:PoseHeadingDegrees=\"0\" GPano:StitchingSoftware=\"PanoCraft (Hugin)\"/>",
                "</rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
            ),
            self.width, self.height, self.full_width, self.full_height, self.left, self.top
        )
    }
}

/// Inserts an XMP APP1 segment right after the JPEG SOI/APP0 markers.
fn insert_xmp(jpeg: &[u8], xmp: &str) -> Result<Vec<u8>> {
    const NS: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    let len = 2 + NS.len() + xmp.len();
    if len > 0xFFFF {
        bail!("métadonnées XMP trop longues");
    }
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        bail!("JPEG invalide");
    }
    let mut pos = 2;
    // keep JFIF APP0 first
    if jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
        pos += 2 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
    }
    let mut out = Vec::with_capacity(jpeg.len() + len + 2);
    out.extend_from_slice(&jpeg[..pos]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend_from_slice(NS);
    out.extend_from_slice(xmp.as_bytes());
    out.extend_from_slice(&jpeg[pos..]);
    Ok(out)
}

/// The image flattened onto black, as read by the JPEG encoder; tells how far
/// it has read.
struct Flat<'a> {
    img: &'a RgbaImage,
    row: std::cell::Cell<u32>,
    ctx: &'a JobCtx,
}

impl GenericImageView for Flat<'_> {
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.img.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Rgb<u8> {
        if y >= self.row.get() + 64 {
            self.row.set(y);
            self.ctx.report("save", SAVING, y as f32 / self.img.height() as f32);
        }
        let p = self.img.get_pixel(x, y);
        let a = p[3] as u32;
        Rgb([(p[0] as u32 * a / 255) as u8, (p[1] as u32 * a / 255) as u8, (p[2] as u32 * a / 255) as u8])
    }
}

const SAVING: &str = "Enregistrement du fichier…";

/// Tells how much has been written, and stops when the job is cancelled.
struct Counted<'a, W> {
    inner: W,
    written: u64,
    /// Uncompressed size: what is written is at most that.
    most: u64,
    told: u64,
    ctx: &'a JobCtx,
}

impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.ctx.is_cancelled() {
            return Err(std::io::Error::other("annulé"));
        }
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        if self.written >= self.told + 2_000_000 {
            self.told = self.written;
            // photographs shrink to about 60 %
            let share = |b: u64| 1.0 - (-3.0 * b as f32 / (0.6 * self.most.max(1) as f32)).exp();
            self.ctx.detail("save", SAVING, format!("{} Mo écrits", self.written / 1_000_000), share(self.written), share(self.written + 2_000_000));
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<W: std::io::Seek> std::io::Seek for Counted<'_, W> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

pub fn save(img: &DynamicImage, path: &Path, format: Format, jpeg_quality: u8, gpano: Option<GPano>, ctx: &JobCtx) -> Result<()> {
    ctx.report("save", SAVING, 0.0);
    let r = write(img, path, format, jpeg_quality, gpano, ctx);
    if r.is_err() {
        let _ = std::fs::remove_file(part(path, format));
        ctx.check()?;
    }
    r
}

/// Written under this name until complete.
fn part(path: &Path, format: Format) -> std::path::PathBuf {
    path.with_extension(format!("{}.part", format.extension()))
}

fn write(img: &DynamicImage, path: &Path, format: Format, jpeg_quality: u8, gpano: Option<GPano>, ctx: &JobCtx) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = part(path, format);
    let most = img.width() as u64 * img.height() as u64 * if matches!(img, DynamicImage::ImageRgba16(_)) { 6 } else { 3 };
    let counted = |f: std::fs::File| Counted { inner: std::io::BufWriter::new(f), written: 0, most, told: 0, ctx };
    match format {
        Format::Jpeg => {
            if img.width() > 65_535 || img.height() > 65_535 {
                bail!("Le JPEG est limité à 65 535 pixels de côté : réduisez la taille ou choisissez TIFF.");
            }
            let mut buf = Vec::new();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, jpeg_quality.clamp(1, 100));
            let rgba = match img {
                DynamicImage::ImageRgba8(i) => std::borrow::Cow::Borrowed(i),
                other => std::borrow::Cow::Owned(other.to_rgba8()),
            };
            enc.encode_image(&Flat { img: &rgba, row: Default::default(), ctx })?;
            ctx.check()?;
            if let Some(g) = gpano {
                buf = insert_xmp(&buf, &g.xmp())?;
            }
            std::fs::File::create(&tmp)?.write_all(&buf)?;
        }
        Format::Png => {
            let img = if img.color().has_alpha() && img.to_rgba8().pixels().all(|p| p[3] == 255) { DynamicImage::ImageRgb8(img.to_rgb8()) } else { img.clone() };
            let mut f = counted(std::fs::File::create(&tmp)?);
            img.write_to(&mut f, image::ImageFormat::Png)?;
            f.flush()?;
        }
        Format::Tiff => write_tiff(img, counted(std::fs::File::create(&tmp)?))?,
    }
    std::fs::rename(&tmp, path).with_context(|| format!("écriture de {}", path.display()))?;
    Ok(())
}

fn write_tiff<W: Write + std::io::Seek>(img: &DynamicImage, f: W) -> Result<()> {
    use tiff::encoder::{Compression, TiffEncoder};
    // classic TIFF is limited to 4 GB
    if img.width() as u64 * img.height() as u64 * 8 > 3_500_000_000 {
        write_tiff_with(TiffEncoder::new_big(f)?.with_compression(Compression::Lzw), img)
    } else {
        write_tiff_with(TiffEncoder::new(f)?.with_compression(Compression::Lzw), img)
    }
}

fn write_tiff_with<W: std::io::Write + std::io::Seek, K: tiff::encoder::TiffKind>(mut enc: tiff::encoder::TiffEncoder<W, K>, img: &DynamicImage) -> Result<()> {
    use tiff::encoder::colortype;
    let opaque = img.to_rgba8().pixels().all(|p| p[3] == 255);
    let (w, h) = (img.width(), img.height());
    match img {
        DynamicImage::ImageRgba16(_) | DynamicImage::ImageRgb16(_) => {
            if opaque {
                enc.write_image::<colortype::RGB16>(w, h, img.to_rgb16().as_raw())?;
            } else {
                enc.write_image::<colortype::RGBA16>(w, h, img.to_rgba16().as_raw())?;
            }
        }
        _ => {
            if opaque {
                enc.write_image::<colortype::RGB8>(w, h, img.to_rgb8().as_raw())?;
            } else {
                enc.write_image::<colortype::RGBA8>(w, h, img.to_rgba8().as_raw())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_with_gpano() {
        let dir = std::env::temp_dir().join(format!("panocraft-test-{}", std::process::id()));
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(64, 32, image::Rgba([10, 20, 30, 255])));
        let p = dir.join("x.jpg");
        save(&img, &p, Format::Jpeg, 90, Some(GPano { full_width: 64, full_height: 32, left: 0, top: 0, width: 64, height: 32 }), &JobCtx::silent()).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        assert!(bytes.windows(14).any(|w| w == b"GPano:Projecti"));
        let back = image::open(&p).unwrap();
        assert_eq!((back.width(), back.height()), (64, 32));
        save(&img, &dir.join("x.tif"), Format::Tiff, 0, None, &JobCtx::silent()).unwrap();
        assert_eq!(image::open(dir.join("x.tif")).unwrap().width(), 64);
        let _ = std::fs::remove_dir_all(dir);
    }
}
