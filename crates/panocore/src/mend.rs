//! Repairs the holes enblend leaves in its result.
//!
//! Where several seams meet, enblend sometimes gives a small patch to an image
//! that does not cover it: the patch comes out black though other images show
//! what is there. Such patches are found by comparing the result with the
//! layers, and filled from the layers, shifted to the colours around.
//! It also calls opaque a few black pixels that no image covers, along the
//! edges: they are made transparent, for what they are.

use crate::imageops::{self, Canvas};
use anyhow::Result;
use image::{DynamicImage, GenericImageView};
use rayon::prelude::*;
use std::path::PathBuf;

/// Brightest channel (0–255) of a pixel enblend left empty.
const BLACK: f32 = 2.0;
/// The core of a hole is darker than this share of the darkest image showing
/// the place (in small ones, the colours around have leaked in a little).
const CORE: f32 = 0.12;
/// A layer at least this bright there is not black.
const LIT: u8 = 24;
/// Around the black core of a hole, whatever is darker than this share of the
/// darkest image showing the place belongs to the hole.
const SHARE: f32 = 0.6;
/// Holes of a single pixel exist too (dotted lines along a seam). With more
/// holes than this, something else is going on: only the larger ones are repaired.
const MANY_HOLES: usize = 3000;
const MIN_AREA: usize = 6;
/// The colours right around a hole are already altered: this many pixels more
/// are replaced…
const GROW: i64 = 4;
/// …and the colours are matched on a ring that wide around them.
const RING: i64 = 8;

/// Pixel on the 0–255 scale, whatever the depth.
fn get(img: &DynamicImage, x: u32, y: u32) -> [f32; 4] {
    match img {
        DynamicImage::ImageRgba16(i) => i.get_pixel(x, y).0.map(|v| v as f32 / 257.0),
        DynamicImage::ImageRgba8(i) => i.get_pixel(x, y).0.map(|v| v as f32),
        _ => img.get_pixel(x, y).0.map(|v| v as f32),
    }
}

fn put(img: &mut DynamicImage, x: u32, y: u32, v: [f32; 3]) {
    let v = v.map(|c| c.clamp(0.0, 255.0));
    match img {
        DynamicImage::ImageRgba16(i) => {
            let [r, g, b] = v.map(|c| (c * 257.0).round() as u16);
            i.put_pixel(x, y, image::Rgba([r, g, b, u16::MAX]));
        }
        DynamicImage::ImageRgba8(i) => {
            let [r, g, b] = v.map(|c| c.round() as u8);
            i.put_pixel(x, y, image::Rgba([r, g, b, u8::MAX]));
        }
        _ => {}
    }
}

fn clear(img: &mut DynamicImage, x: u32, y: u32) {
    match img {
        DynamicImage::ImageRgba16(i) => i.put_pixel(x, y, image::Rgba([0; 4])),
        DynamicImage::ImageRgba8(i) => i.put_pixel(x, y, image::Rgba([0; 4])),
        _ => {}
    }
}

fn brightest(p: [f32; 4]) -> f32 {
    p[0].max(p[1]).max(p[2])
}

/// One image, placed on the panorama.
struct Layer {
    x: i64,
    y: i64,
    img: DynamicImage,
}

impl Layer {
    fn load(path: &PathBuf) -> Result<Layer> {
        let (x, y) = imageops::tiff_position(path)?;
        let img = image::open(path)?;
        let img = match img {
            DynamicImage::ImageRgba8(_) | DynamicImage::ImageRgba16(_) => img,
            other => DynamicImage::ImageRgba8(other.to_rgba8()),
        };
        Ok(Layer { x, y, img })
    }

    fn at(&self, x: i64, y: i64) -> Option<[f32; 4]> {
        let (x, y) = (x - self.x, y - self.y);
        if x < 0 || y < 0 || x >= self.img.width() as i64 || y >= self.img.height() as i64 {
            return None;
        }
        Some(get(&self.img, x as u32, y as u32)).filter(|p| p[3] >= 128.0)
    }
}

/// What [`mend`] did.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// So many holes were filled.
    Mended(usize),
    /// A hole is too large: the seam itself is wrong. Nothing was filled.
    BadSeam,
}

/// A hole with a black core larger than this share of the panorama is not a
/// patch lost between seams. Filling it would leave the dark halo around it,
/// as wide as the hole.
const BAD_SEAM: f64 = 0.0005;

/// Fills the holes of `canvas` that some of the `layers` cover; if `strict`,
/// not when one of them is so large that the images should be blended again.
pub fn mend(canvas: &mut Canvas, layers: &[PathBuf], strict: bool, progress: &dyn Fn(usize)) -> Result<Outcome> {
    mend_with(canvas, layers.len(), &|i| Layer::load(&layers[i]), strict, progress)
}

fn mend_with(canvas: &mut Canvas, count: usize, load: &(dyn Fn(usize) -> Result<Layer> + Sync), strict: bool, progress: &dyn Fn(usize)) -> Result<Outcome> {
    let (w, h) = (canvas.width() as i64, canvas.img.height() as i64);
    let (ox, oy) = (canvas.x, canvas.y);
    let img = &canvas.img;
    // how bright the darkest image showing each place is (255: nothing known)
    let mut floor = vec![u8::MAX; (w * h) as usize];
    let mut spans = Vec::with_capacity(count);
    let ids: Vec<usize> = (0..count).collect();
    for batch in ids.chunks(rayon::current_num_threads().max(1)) {
        let loaded: Result<Vec<Layer>> = batch.par_iter().map(|&k| load(k)).collect();
        let loaded = loaded?;
        floor.par_chunks_mut(w as usize).enumerate().for_each(|(y, row)| {
            for l in &loaded {
                for x in l.x.max(ox)..(l.x + l.img.width() as i64).min(ox + w) {
                    if let Some(p) = l.at(x, y as i64 + oy) {
                        let f = &mut row[(x - ox) as usize];
                        *f = (*f).min(brightest(p).min(254.0) as u8);
                    }
                }
            }
        });
        progress(spans.len() + loaded.len());
        spans.extend(loaded.iter().map(|l| (l.x - ox, l.y - oy, l.img.width() as i64, l.img.height() as i64)));
    }
    // 0: fine, 1: too dark, 2: black though every image there shows something,
    // 3: nothing to compare with
    let state: Vec<u8> = floor
        .par_iter()
        .enumerate()
        .map(|(i, &f)| {
            let p = get(img, (i as i64 % w) as u32, (i as i64 / w) as u32);
            let v = if p[3] < 128.0 { 0.0 } else { brightest(p) };
            match f {
                u8::MAX if v <= BLACK => 3,
                LIT.. if v <= (CORE * f as f32).max(BLACK) => 2,
                LIT.. if v < SHARE * f as f32 => 1,
                _ => 0,
            }
        })
        .collect();
    drop(floor);
    let empty = |i: &usize| state[*i] == 3;
    for i in (0..state.len()).filter(empty) {
        clear(&mut canvas.img, (i as i64 % w) as u32, (i as i64 / w) as u32);
    }
    // separate holes, each grown from its black core
    let mut hole = vec![0u32; (w * h) as usize];
    let mut holes: Vec<Vec<usize>> = Vec::new();
    for start in 0..state.len() {
        if state[start] != 2 || hole[start] != 0 {
            continue;
        }
        let id = holes.len() as u32 + 1;
        let mut all = vec![start];
        hole[start] = id;
        let mut next = 0;
        while next < all.len() {
            let (x, y) = (all[next] as i64 % w, all[next] as i64 / w);
            next += 1;
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && nx < w && ny < h {
                    let n = (ny * w + nx) as usize;
                    if matches!(state[n], 1 | 2) && hole[n] == 0 {
                        hole[n] = id;
                        all.push(n);
                    }
                }
            }
        }
        holes.push(all);
    }
    let core = |pixels: &Vec<usize>| pixels.iter().filter(|&&i| state[i] == 2).count();
    if strict && holes.iter().any(|p| core(p) as f64 > BAD_SEAM * (w * h) as f64) {
        return Ok(Outcome::BadSeam);
    }
    let mut cache: std::collections::HashMap<usize, Layer> = Default::default();
    let mut mended = 0;
    for pixels in &holes {
        if holes.len() > MANY_HOLES && pixels.len() < MIN_AREA {
            continue;
        }
        // the hole and a little more; then the ring around
        let (mut inside, mut ring) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for (set, reach) in [(&mut inside, GROW), (&mut ring, GROW + RING)] {
            for &i in pixels {
                let (x, y) = (i as i64 % w, i as i64 / w);
                // the rim is enough to grow from
                let rim = [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|(dx, dy)| {
                    let (nx, ny) = (x + dx, y + dy);
                    nx < 0 || ny < 0 || nx >= w || ny >= h || hole[(ny * w + nx) as usize] != hole[i]
                });
                let r = if rim { reach } else { 0 };
                for ny in (y - r).max(0)..=(y + r).min(h - 1) {
                    for nx in (x - r).max(0)..=(x + r).min(w - 1) {
                        set.insert((ny * w + nx) as usize);
                    }
                }
            }
        }
        // what was truly empty around the hole stays so
        inside.retain(|&i| state[i] != 3);
        let mut left: Vec<usize> = inside.iter().copied().collect();
        let around: Vec<usize> = ring.into_iter().filter(|i| !inside.contains(i) && state[*i] == 0).collect();
        // the images whose frame covers most of the hole first
        let within = |&(sx, sy, sw, sh): &(i64, i64, i64, i64)| {
            left.iter().filter(|&&i| (sx..sx + sw).contains(&(i as i64 % w)) && (sy..sy + sh).contains(&(i as i64 / w))).count()
        };
        let mut sources: Vec<(usize, usize)> = spans.iter().enumerate().map(|(k, s)| (k, within(s))).filter(|s| s.1 > 0).collect();
        sources.sort_by_key(|s| std::cmp::Reverse(s.1));
        for (k, _) in sources {
            if left.is_empty() {
                break;
            }
            if !cache.contains_key(&k) {
                if cache.len() >= 4 {
                    cache.clear();
                }
                cache.insert(k, load(k)?);
            }
            let l = &cache[&k];
            let place = |i: usize| (i as i64 % w, i as i64 / w);
            let gaps: Vec<(i64, i64, [f32; 3])> = around
                .iter()
                .filter_map(|&i| {
                    let (x, y) = place(i);
                    let (p, o) = (l.at(x + ox, y + oy)?, get(&canvas.img, x as u32, y as u32));
                    Some((x, y, [o[0] - p[0], o[1] - p[1], o[2] - p[2]]))
                })
                .collect();
            let gaps: Vec<_> = gaps.iter().step_by(gaps.len().div_ceil(400).max(1)).collect();
            let filled: Vec<(usize, Option<[f32; 3]>)> = left
                .par_iter()
                .map(|&i| {
                    let (x, y) = place(i);
                    let Some(p) = l.at(x + ox, y + oy) else { return (i, None) };
                    let mut sum = [0f32; 4];
                    for (gx, gy, gap) in &gaps {
                        let d2 = ((gx - x).pow(2) + (gy - y).pow(2)) as f32;
                        let weight = 1.0 / d2.max(1.0);
                        for c in 0..3 {
                            sum[c] += weight * gap[c];
                        }
                        sum[3] += weight;
                    }
                    let more = if sum[3] > 0.0 { [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3]] } else { [0.0; 3] };
                    (i, Some([p[0] + more[0], p[1] + more[1], p[2] + more[2]]))
                })
                .collect();
            left.clear();
            for (i, v) in filled {
                match v {
                    Some(v) => {
                        let (x, y) = place(i);
                        put(&mut canvas.img, x as u32, y as u32, v);
                    }
                    None => left.push(i),
                }
            }
        }
        mended += 1;
    }
    Ok(Outcome::Mended(mended))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn scene(x: i64, y: i64) -> u8 {
        (100 + (x / 3 + y / 5) % 60) as u8
    }

    fn layer(x: i64, y: i64, w: u32, h: u32, more: u8) -> Layer {
        let img = RgbaImage::from_fn(w, h, |i, j| {
            let v = scene(x + i as i64, y + j as i64) + more;
            Rgba([v, v, v, 255])
        });
        Layer { x, y, img: DynamicImage::ImageRgba8(img) }
    }

    /// The panorama starts at (10, 20) on the canvas.
    fn result(empty: impl Fn(i64, i64) -> bool) -> Canvas {
        let img = RgbaImage::from_fn(200, 100, |i, j| {
            let (x, y) = (i as i64 + 10, j as i64 + 20);
            let v = if empty(x, y) { 0 } else { scene(x, y) };
            Rgba([v, v, v, 255])
        });
        Canvas { img: DynamicImage::ImageRgba8(img), x: 10, y: 20 }
    }

    fn run(c: &mut Canvas, make: &(dyn Fn(usize) -> Layer + Sync)) -> usize {
        match mend_with(c, 2, &|i| Ok(make(i)), false, &|_| {}).unwrap() {
            Outcome::Mended(n) => n,
            Outcome::BadSeam => unreachable!(),
        }
    }

    #[test]
    fn a_large_hole_means_a_wrong_seam() {
        let whole = |i: usize| Ok(if i == 0 { layer(0, 0, 220, 140, 0) } else { layer(60, 0, 160, 140, 0) });
        // 20 × 100 pixels out of 200 × 100, then two lone pixels
        let mut c = result(|x, _| (80..100).contains(&x));
        let before = c.img.clone();
        assert_eq!(mend_with(&mut c, 2, &whole, true, &|_| {}).unwrap(), Outcome::BadSeam);
        assert_eq!(before, c.img);
        let mut c = result(|x, y| y == 30 && [150, 154].contains(&x));
        assert_eq!(mend_with(&mut c, 2, &whole, true, &|_| {}).unwrap(), Outcome::Mended(2));
    }

    #[test]
    fn black_patches_covered_by_an_image_are_filled() {
        // a triangle, and a dotted line
        let mut c = result(|x, y| (80..110).contains(&x) && (50..50 + (x - 80)).contains(&y) || y == 30 && [150, 152, 154, 156, 158].contains(&x));
        // the layers are 12 levels brighter than the result
        let n = run(&mut c, &|i| if i == 0 { layer(0, 0, 100, 140, 12) } else { layer(60, 0, 160, 140, 12) });
        assert_eq!(n, 6);
        for y in 20..120i64 {
            for x in 10..210i64 {
                let v = get(&c.img, (x - 10) as u32, (y - 20) as u32)[0];
                assert!((v - scene(x, y) as f32).abs() <= 1.0, "{x},{y}: {v}");
            }
        }
    }

    #[test]
    fn a_hole_in_a_white_sky_is_filled_to_its_grey_rim() {
        for core in [0, 20] {
        let img = RgbaImage::from_fn(200, 100, |i, _| {
            let v = match i { 90..=109 => core, 86..=113 => 90, _ => 255 };
            Rgba([v, v, v, 255])
        });
        let mut c = Canvas { img: DynamicImage::ImageRgba8(img), x: 0, y: 0 };
        let n = run(&mut c, &|_| Layer { x: 0, y: 0, img: DynamicImage::ImageRgba8(RgbaImage::from_pixel(200, 100, Rgba([255; 4]))) });
        assert_eq!(n, 1);
        assert!(c.img.to_rgba8().pixels().all(|p| p[0] >= 254));
        }
    }

    #[test]
    fn real_black_stays_and_uncovered_parts_are_empty() {
        // a black object seen by one image, and a corner no image covers
        let object = |x: i64, y: i64| (80..100).contains(&x) && (50..60).contains(&y);
        let corner = |x: i64, y: i64| x >= 180 && y >= 100;
        let mut c = result(|x, y| object(x, y) || corner(x, y));
        let before = c.img.clone();
        let n = run(&mut c, &|i| {
            let mut l = if i == 0 { layer(0, 0, 220, 100, 0) } else { layer(0, 0, 180, 140, 0) };
            if i == 0 {
                if let DynamicImage::ImageRgba8(img) = &mut l.img {
                    (80..100).for_each(|x| (50..60).for_each(|y| img.put_pixel(x, y, Rgba([1, 1, 1, 255]))));
                }
            }
            l
        });
        assert_eq!(n, 0);
        for (x, y, p) in before.to_rgba8().enumerate_pixels() {
            let q = get(&c.img, x, y);
            assert_eq!(q[3] > 0.0, !corner(x as i64 + 10, y as i64 + 20));
            assert_eq!(q[0], p[0] as f32);
        }
    }
}
