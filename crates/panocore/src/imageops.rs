//! Image helpers: reading Hugin's positioned TIFF output, masks, resizing.

use crate::pto::CropLrtb;
use anyhow::{Context, Result};
use image::{DynamicImage, GenericImage, ImageBuffer, Rgba, RgbaImage};
use std::path::Path;

pub type Rgba16Image = ImageBuffer<Rgba<u16>, Vec<u16>>;

/// A rendered panorama region with alpha (0 = no image data).
pub struct Canvas {
    pub img: DynamicImage,
    /// Position of this region on the full panorama canvas.
    pub x: i64,
    pub y: i64,
}

impl Canvas {
    pub fn width(&self) -> u32 {
        self.img.width()
    }
    pub fn height(&self) -> u32 {
        self.img.height()
    }
    pub fn is_16bit(&self) -> bool {
        matches!(self.img, DynamicImage::ImageRgba16(_))
    }
    pub fn to_rgba8(&self) -> RgbaImage {
        self.img.to_rgba8()
    }
}

/// Coverage mask (true = valid pixel) from an RGBA8 image.
pub fn valid_mask(img: &RgbaImage, threshold: u8) -> Vec<bool> {
    img.pixels().map(|p| p[3] >= threshold).collect()
}

fn rational(v: &tiff::decoder::ifd::Value) -> Option<f64> {
    use tiff::decoder::ifd::Value;
    match v {
        Value::Rational(n, d) => Some(*n as f64 / (*d).max(1) as f64),
        Value::Float(f) => Some(*f as f64),
        Value::Double(f) => Some(*f),
        Value::Unsigned(u) => Some(*u as f64),
        Value::Short(u) => Some(*u as f64),
        Value::List(l) => l.first().and_then(rational),
        _ => None,
    }
}

/// Pixel offset of a TIFF written by nona/enblend/verdandi (XPosition × XResolution).
pub fn tiff_position(path: &Path) -> Result<(i64, i64)> {
    use tiff::tags::Tag;
    let f = std::fs::File::open(path)?;
    let mut dec = tiff::decoder::Decoder::new(std::io::BufReader::new(f))?;
    let mut get = |t: Tag| -> Option<f64> { dec.find_tag(t).ok().flatten().as_ref().and_then(rational) };
    let xr = get(Tag::XResolution).unwrap_or(1.0);
    let yr = get(Tag::YResolution).unwrap_or(1.0);
    let xp = get(Tag::Unknown(286)).unwrap_or(0.0);
    let yp = get(Tag::Unknown(287)).unwrap_or(0.0);
    Ok(((xp * xr).round() as i64, (yp * yr).round() as i64))
}

/// Reads a blended TIFF and places it on a transparent image covering `region`
/// (in full-canvas coordinates).
pub fn read_positioned_tiff(path: &Path, region: CropLrtb) -> Result<Canvas> {
    let (px, py) = tiff_position(path).unwrap_or((region.left, region.top));
    let img = image::open(path).with_context(|| format!("lecture de {}", path.display()))?;
    let rw = (region.right - region.left).max(1) as u32;
    let rh = (region.bottom - region.top).max(1) as u32;
    let (ox, oy) = (px - region.left, py - region.top);
    let img = match img {
        DynamicImage::ImageRgba16(_) | DynamicImage::ImageRgb16(_) | DynamicImage::ImageLuma16(_) | DynamicImage::ImageLumaA16(_) => {
            let src = img.to_rgba16();
            let mut dst = Rgba16Image::new(rw, rh);
            paste(&mut dst, &src, ox, oy);
            DynamicImage::ImageRgba16(dst)
        }
        _ => {
            let src = img.to_rgba8();
            let mut dst = RgbaImage::new(rw, rh);
            paste(&mut dst, &src, ox, oy);
            DynamicImage::ImageRgba8(dst)
        }
    };
    Ok(Canvas { img, x: region.left, y: region.top })
}

fn paste<I: GenericImage>(dst: &mut I, src: &I, ox: i64, oy: i64)
where
    I::Pixel: Copy,
{
    let (dw, dh) = (dst.width() as i64, dst.height() as i64);
    for y in 0..src.height() as i64 {
        let ty = y + oy;
        if ty < 0 || ty >= dh {
            continue;
        }
        for x in 0..src.width() as i64 {
            let tx = x + ox;
            if tx >= 0 && tx < dw {
                dst.put_pixel(tx as u32, ty as u32, src.get_pixel(x as u32, y as u32));
            }
        }
    }
}

/// Fast downscale for proxies and previews.
pub fn resize_rgba8(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    image::imageops::resize(img, w.max(1), h.max(1), image::imageops::FilterType::Triangle)
}

/// Hugin's tools only blend pictures in red, green and blue: black and white,
/// palette and printing colours are converted. Writes the copy near `dst` and
/// returns its path; None when the picture is fine as it is.
pub fn in_colour(src: &Path, dst: &Path) -> Result<Option<std::path::PathBuf>> {
    use image::codecs::{jpeg::JpegEncoder, tiff::TiffEncoder};
    use image::{ExtendedColorType as C, ImageDecoder, ImageEncoder};
    let Ok(Ok(mut decoder)) = image::ImageReader::open(src)?.with_guessed_format().map(|r| r.into_decoder()) else { return Ok(None) };
    if matches!(decoder.original_color_type(), C::Rgb8 | C::Rgba8 | C::Rgb16 | C::Rgba16 | C::Rgb32F | C::Rgba32F) {
        return Ok(None);
    }
    // (the lens, and which side is up)
    let exif = decoder.exif_metadata().ok().flatten();
    let img = DynamicImage::from_decoder(decoder).with_context(|| format!("lecture de {}", src.display()))?;
    let deep = matches!(img.color(), image::ColorType::L16 | image::ColorType::La16 | image::ColorType::Rgb16 | image::ColorType::Rgba16);
    let see_through = img.color().has_alpha();
    if deep || see_through {
        let dst = dst.with_extension("tif");
        let out = TiffEncoder::new(std::io::BufWriter::new(std::fs::File::create(&dst)?));
        let (w, h) = (img.width(), img.height());
        match (deep, see_through) {
            (true, true) => out.write_image(&img.to_rgba16().iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>(), w, h, C::Rgba16)?,
            (true, false) => out.write_image(&img.to_rgb16().iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>(), w, h, C::Rgb16)?,
            _ => out.write_image(&img.to_rgba8(), w, h, C::Rgba8)?,
        }
        return Ok(Some(dst));
    }
    let dst = dst.with_extension("jpg");
    let mut file = std::io::BufWriter::new(std::fs::File::create(&dst)?);
    let mut e = JpegEncoder::new_with_quality(&mut file, 98);
    if let Some(exif) = exif {
        let _ = e.set_exif_metadata(exif);
    }
    e.write_image(&img.to_rgb8(), img.width(), img.height(), C::Rgb8)?;
    Ok(Some(dst))
}

/// Writes a JPEG proxy of `src` whose long edge is at most `max_edge`.
/// Returns the scale factor (proxy / original), 1.0 when no proxy was needed.
pub fn make_proxy(src: &Path, dst: &Path, max_edge: u32) -> Result<f64> {
    let (w, h) = image::image_dimensions(src).with_context(|| format!("lecture de {}", src.display()))?;
    let long = w.max(h);
    if long <= max_edge * 3 / 2 {
        return Ok(1.0);
    }
    let img = image::open(src)?;
    let pw = ((w as f64) * max_edge as f64 / long as f64).round().max(1.0) as u32;
    // the factor Pto::with_proxies will apply to both w and h
    let s = pw as f64 / w as f64;
    let ph = ((h as f64) * s).round().max(1.0) as u32;
    let small = img.resize_exact(pw, ph, image::imageops::FilterType::Triangle).to_rgb8();
    let f = std::fs::File::create(dst)?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), 90);
    enc.encode_image(&small)?;
    Ok(s)
}
