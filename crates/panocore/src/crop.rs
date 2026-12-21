//! Automatic cropping: largest rectangle without empty pixels, content bounds.

use serde::{Deserialize, Serialize};

/// Rectangle in normalised canvas coordinates (0..1), so it survives canvas resizes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl NRect {
    pub const FULL: NRect = NRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    pub fn from_px(r: PxRect, cw: u32, ch: u32) -> NRect {
        NRect { x: r.x as f64 / cw as f64, y: r.y as f64 / ch as f64, w: r.w as f64 / cw as f64, h: r.h as f64 / ch as f64 }
    }

    /// Pixel rectangle on a canvas of the given size (clamped, at least 1×1).
    pub fn to_px(&self, cw: u32, ch: u32) -> PxRect {
        let x0 = (self.x.clamp(0.0, 1.0) * cw as f64).round() as u32;
        let y0 = (self.y.clamp(0.0, 1.0) * ch as f64).round() as u32;
        let x1 = ((self.x + self.w).clamp(0.0, 1.0) * cw as f64).round() as u32;
        let y1 = ((self.y + self.h).clamp(0.0, 1.0) * ch as f64).round() as u32;
        PxRect { x: x0.min(cw - 1), y: y0.min(ch - 1), w: x1.saturating_sub(x0).max(1), h: y1.saturating_sub(y0).max(1) }
    }

    pub fn is_full_width(&self) -> bool {
        self.x <= 1e-3 && self.x + self.w >= 1.0 - 1e-3
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PxRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Largest axis-aligned rectangle made only of valid pixels (maximal-rectangle
/// algorithm over column histograms, O(w·h)).
pub fn largest_valid_rect(mask: &[bool], w: u32, h: u32) -> Option<PxRect> {
    let (w, h) = (w as usize, h as usize);
    let mut heights = vec![0usize; w];
    let mut best: Option<(usize, PxRect)> = None;
    let mut stack: Vec<usize> = Vec::with_capacity(w + 1);
    for y in 0..h {
        for x in 0..w {
            heights[x] = if mask[y * w + x] { heights[x] + 1 } else { 0 };
        }
        stack.clear();
        for x in 0..=w {
            let cur = if x < w { heights[x] } else { 0 };
            while let Some(&top) = stack.last() {
                if heights[top] < cur {
                    break;
                }
                stack.pop();
                let hh = heights[top];
                let left = stack.last().map(|&l| l + 1).unwrap_or(0);
                let width = x - left;
                let area = hh * width;
                if hh > 0 && best.as_ref().map_or(true, |(a, _)| area > *a) {
                    best = Some((area, PxRect { x: left as u32, y: (y + 1 - hh) as u32, w: width as u32, h: hh as u32 }));
                }
            }
            stack.push(x);
        }
    }
    best.map(|b| b.1)
}

/// Fills the holes of a mask: empty pixels that no border of the canvas
/// touches count as valid. `wrap`: left and right borders meet (they are no
/// borders then). Returns the number of pixels added.
pub fn close_holes(mask: &mut [bool], w: u32, h: u32, wrap: bool) -> usize {
    let (w, h) = (w as usize, h as usize);
    // empty pixels linked to a border
    let mut outside = vec![false; w * h];
    let mut todo: Vec<usize> = (0..w).flat_map(|x| [x, (h - 1) * w + x]).collect();
    if !wrap {
        todo.extend((0..h).flat_map(|y| [y * w, y * w + w - 1]));
    }
    todo.retain(|&i| !mask[i] && !std::mem::replace(&mut outside[i], true));
    while let Some(i) = todo.pop() {
        let (x, y) = (i % w, i / w);
        let left = if x > 0 { Some(i - 1) } else { wrap.then_some(i + w - 1) };
        let right = if x + 1 < w { Some(i + 1) } else { wrap.then_some(i + 1 - w) };
        for n in [left, right, (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)].into_iter().flatten() {
            if !mask[n] && !outside[n] {
                outside[n] = true;
                todo.push(n);
            }
        }
    }
    let mut added = 0;
    for (m, o) in mask.iter_mut().zip(outside) {
        if !*m && !o {
            *m = true;
            added += 1;
        }
    }
    added
}

/// Bounding box of all valid pixels.
pub fn content_bounds(mask: &[bool], w: u32, h: u32) -> Option<PxRect> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if mask[(y * w + x) as usize] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    (x0 != u32::MAX).then(|| PxRect { x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1 })
}

/// Shrinks a rectangle by `px` on each side that does not touch the canvas border
/// (safety margin when the mask came from a low resolution preview).
pub fn inset(r: PxRect, px: u32, cw: u32, ch: u32) -> PxRect {
    if r.w <= 2 * px + 1 || r.h <= 2 * px + 1 {
        return r;
    }
    let l = if r.x > 0 { px } else { 0 };
    let t = if r.y > 0 { px } else { 0 };
    let rr = if r.x + r.w < cw { px } else { 0 };
    let b = if r.y + r.h < ch { px } else { 0 };
    PxRect { x: r.x + l, y: r.y + t, w: r.w - l - rr, h: r.h - t - b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_largest_rect() {
        // 8x6 mask with a hole in the top-left and a notch bottom-right
        let rows = ["..######", ".#######", "########", "########", "#######.", "######.."];
        let mask: Vec<bool> = rows.iter().flat_map(|r| r.chars().map(|c| c == '#')).collect();
        let r = largest_valid_rect(&mask, 8, 6).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h), (2, 0, 5, 5), "{r:?}");
        let b = content_bounds(&mask, 8, 6).unwrap();
        assert_eq!(b, PxRect { x: 0, y: 0, w: 8, h: 6 });
    }

    #[test]
    fn holes_are_not_borders() {
        let rows = ["..######", "########", "###..###", ".######.", "########"];
        let mask: Vec<bool> = rows.iter().flat_map(|r| r.chars().map(|c| c == '#')).collect();
        // seen as a strip, both notches of the fourth row touch a border…
        let mut m = mask.clone();
        assert_eq!(close_holes(&mut m, 8, 5, false), 2);
        assert_eq!((m[0], m[2 * 8 + 3], m[3 * 8], m[3 * 8 + 7]), (false, true, false, false));
        // …over a full turn they are one hole
        let mut m = mask.clone();
        assert_eq!(close_holes(&mut m, 8, 5, true), 4);
        assert_eq!((m[0], m[3 * 8]), (false, true));
    }

    #[test]
    fn nrect_roundtrip() {
        let r = PxRect { x: 10, y: 20, w: 300, h: 100 };
        assert_eq!(NRect::from_px(r, 1000, 500).to_px(1000, 500), r);
    }
}
