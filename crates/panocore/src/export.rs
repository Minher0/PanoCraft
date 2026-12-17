//! Writing the final panorama: JPEG (with GPano XMP for 360° viewers), PNG, TIFF.

use anyhow::{bail, Context, Result};
use image::{DynamicImage, RgbImage};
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

/// Flattens alpha onto black.
fn to_rgb8(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y);
        let a = p[3] as u32;
        image::Rgb([(p[0] as u32 * a / 255) as u8, (p[1] as u32 * a / 255) as u8, (p[2] as u32 * a / 255) as u8])
    })
}

pub fn save(img: &DynamicImage, path: &Path, format: Format, jpeg_quality: u8, gpano: Option<GPano>) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.part", format.extension()));
    match format {
        Format::Jpeg => {
            if img.width() > 65_535 || img.height() > 65_535 {
                bail!("Le JPEG est limité à 65 535 pixels de côté : réduisez la taille ou choisissez TIFF.");
            }
            let mut buf = Vec::new();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, jpeg_quality.clamp(1, 100));
            enc.encode_image(&to_rgb8(img))?;
            if let Some(g) = gpano {
                buf = insert_xmp(&buf, &g.xmp())?;
            }
            std::fs::File::create(&tmp)?.write_all(&buf)?;
        }
        Format::Png => {
            let img = if img.color().has_alpha() && img.to_rgba8().pixels().all(|p| p[3] == 255) { DynamicImage::ImageRgb8(img.to_rgb8()) } else { img.clone() };
            img.save_with_format(&tmp, image::ImageFormat::Png)?;
        }
        Format::Tiff => write_tiff(img, &tmp)?,
    }
    std::fs::rename(&tmp, path).with_context(|| format!("écriture de {}", path.display()))?;
    Ok(())
}

fn write_tiff(img: &DynamicImage, path: &Path) -> Result<()> {
    use tiff::encoder::{Compression, TiffEncoder};
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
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
        save(&img, &p, Format::Jpeg, 90, Some(GPano { full_width: 64, full_height: 32, left: 0, top: 0, width: 64, height: 32 })).unwrap();
        let bytes = std::fs::read(&p).unwrap();
        assert!(bytes.windows(14).any(|w| w == b"GPano:Projecti"));
        let back = image::open(&p).unwrap();
        assert_eq!((back.width(), back.height()), (64, 32));
        save(&img, &dir.join("x.tif"), Format::Tiff, 0, None).unwrap();
        assert_eq!(image::open(dir.join("x.tif")).unwrap().width(), 64);
        let _ = std::fs::remove_dir_all(dir);
    }
}
