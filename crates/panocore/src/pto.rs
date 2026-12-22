//! Minimal reader/writer for Hugin's `.pto` project format.
//!
//! The format is line based: `p` (panorama), `i` (image), `c` (control point),
//! `k` (mask), `v` (variables to optimise), `#` comments… Each line is a list of
//! `<name><value>` tokens such as `w1600`, `Eev2`, `v=0` (linked to image 0) or
//! `n"file.jpg"`. Unknown lines are kept verbatim so Hugin round-trips them.

use anyhow::{Context, Result};
use std::path::Path;

/// The tokens of one `p`, `i`, `c` or `k` line, in their original order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Params {
    pub tokens: Vec<(String, String)>,
}

impl Params {
    pub fn parse(s: &str) -> Params {
        let b = s.as_bytes();
        let mut tokens = Vec::new();
        let mut i = 0;
        while i < b.len() {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= b.len() {
                break;
            }
            let ks = i;
            while i < b.len() && b[i].is_ascii_alphabetic() {
                i += 1;
            }
            let vs = i;
            if i < b.len() && b[i] == b'"' {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += 1;
                }
                i = (i + 1).min(b.len());
            } else {
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
            }
            tokens.push((s[ks..vs].to_string(), s[vs..i].to_string()));
        }
        Params { tokens }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.tokens.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Numeric value, `None` when missing or linked (`=N`).
    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(|v| v.parse().ok())
    }

    /// Index of the image this value is linked to (`v=0` → `Some(0)`).
    pub fn link(&self, key: &str) -> Option<usize> {
        self.get(key).and_then(|v| v.strip_prefix('=')).and_then(|v| v.parse().ok())
    }

    /// String value with surrounding quotes removed (`n"a b"` → `a b`).
    pub fn get_str(&self, key: &str) -> Option<String> {
        self.get(key).map(|v| v.trim_matches('"').to_string())
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.tokens.iter_mut().find(|(k, _)| k == key) {
            Some(t) => t.1 = value,
            None => self.tokens.push((key.to_string(), value)),
        }
    }

    pub fn set_f64(&mut self, key: &str, value: f64) {
        self.set(key, fmt_num(value));
    }

    pub fn set_str(&mut self, key: &str, value: &str) {
        self.set(key, format!("\"{value}\""));
    }

    pub fn remove(&mut self, key: &str) {
        self.tokens.retain(|(k, _)| k != key);
    }

    fn write(&self, kind: char) -> String {
        let mut s = String::new();
        s.push(kind);
        for (k, v) in &self.tokens {
            s.push(' ');
            s.push_str(k);
            s.push_str(v);
        }
        s
    }
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    P(Params),
    I(Params),
    C(Params),
    K(Params),
    Other(String),
}

/// A crop rectangle in pixels, Hugin style: left, right, top, bottom (right/bottom exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CropLrtb {
    pub left: i64,
    pub right: i64,
    pub top: i64,
    pub bottom: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pto {
    pub lines: Vec<Line>,
}

impl Pto {
    pub fn parse(text: &str) -> Pto {
        let lines = text
            .lines()
            .map(|l| {
                let l = l.trim_end_matches('\r');
                let mut chars = l.chars();
                match (chars.next(), chars.next()) {
                    (Some('p'), Some(' ')) => Line::P(Params::parse(&l[2..])),
                    (Some('i'), Some(' ')) => Line::I(Params::parse(&l[2..])),
                    (Some('c'), Some(' ')) => Line::C(Params::parse(&l[2..])),
                    (Some('k'), Some(' ')) => Line::K(Params::parse(&l[2..])),
                    _ => Line::Other(l.to_string()),
                }
            })
            .collect();
        Pto { lines }
    }

    pub fn load(path: &Path) -> Result<Pto> {
        let text = std::fs::read_to_string(path).with_context(|| format!("lecture de {}", path.display()))?;
        Ok(Pto::parse(&text))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.to_text()).with_context(|| format!("écriture de {}", path.display()))
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for l in &self.lines {
            match l {
                Line::P(p) => out.push_str(&p.write('p')),
                Line::I(p) => out.push_str(&p.write('i')),
                Line::C(p) => out.push_str(&p.write('c')),
                Line::K(p) => out.push_str(&p.write('k')),
                Line::Other(s) => out.push_str(s),
            }
            out.push('\n');
        }
        out
    }

    pub fn p(&self) -> Option<&Params> {
        self.lines.iter().find_map(|l| if let Line::P(p) = l { Some(p) } else { None })
    }

    pub fn p_mut(&mut self) -> Option<&mut Params> {
        self.lines.iter_mut().find_map(|l| if let Line::P(p) = l { Some(p) } else { None })
    }

    pub fn images(&self) -> Vec<&Params> {
        self.lines.iter().filter_map(|l| if let Line::I(p) = l { Some(p) } else { None }).collect()
    }

    pub fn images_mut(&mut self) -> Vec<&mut Params> {
        self.lines.iter_mut().filter_map(|l| if let Line::I(p) = l { Some(p) } else { None }).collect()
    }

    pub fn image_count(&self) -> usize {
        self.images().len()
    }

    /// Value of an image variable, following `=N` links to the image that owns it.
    pub fn image_f64(&self, idx: usize, key: &str) -> Option<f64> {
        let imgs = self.images();
        let img = imgs.get(idx)?;
        match img.link(key) {
            Some(src) => imgs.get(src)?.get_f64(key),
            None => img.get_f64(key),
        }
    }

    pub fn projection(&self) -> i32 {
        self.p().and_then(|p| p.get_f64("f")).unwrap_or(0.0) as i32
    }

    pub fn hfov(&self) -> f64 {
        self.p().and_then(|p| p.get_f64("v")).unwrap_or(0.0)
    }

    pub fn canvas(&self) -> (u32, u32) {
        let p = self.p();
        let w = p.and_then(|p| p.get_f64("w")).unwrap_or(0.0);
        let h = p.and_then(|p| p.get_f64("h")).unwrap_or(0.0);
        (w as u32, h as u32)
    }

    pub fn set_canvas(&mut self, w: u32, h: u32) {
        if let Some(p) = self.p_mut() {
            p.set("w", w.to_string());
            p.set("h", h.to_string());
        }
    }

    /// Output crop (`S` on the `p` line).
    pub fn crop(&self) -> Option<CropLrtb> {
        let s = self.p()?.get("S")?;
        let v: Vec<i64> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (v.len() == 4).then(|| CropLrtb { left: v[0], right: v[1], top: v[2], bottom: v[3] })
    }

    pub fn set_crop(&mut self, crop: Option<CropLrtb>) {
        if let Some(p) = self.p_mut() {
            match crop {
                Some(c) => p.set("S", format!("{},{},{},{}", c.left, c.right, c.top, c.bottom)),
                None => p.remove("S"),
            }
        }
    }

    /// Output file type/options, e.g. `TIFF_m c:LZW r:CROP`.
    pub fn set_output_format(&mut self, n: &str) {
        if let Some(p) = self.p_mut() {
            p.set_str("n", n);
        }
    }

    pub fn image_path(&self, idx: usize) -> Option<String> {
        self.images().get(idx).and_then(|p| p.get_str("n"))
    }

    pub fn image_size(&self, idx: usize) -> Option<(u32, u32)> {
        let imgs = self.images();
        let p = imgs.get(idx)?;
        Some((p.get_f64("w")? as u32, p.get_f64("h")? as u32))
    }

    /// Pairs of images linked by at least one regular control point.
    pub fn control_point_pairs(&self) -> Vec<(usize, usize)> {
        self.lines
            .iter()
            .filter_map(|l| match l {
                Line::C(c) => {
                    let a = c.get_f64("n")? as usize;
                    let b = c.get_f64("N")? as usize;
                    let t = c.get_f64("t").unwrap_or(0.0);
                    (t == 0.0 && a != b).then_some((a, b))
                }
                _ => None,
            })
            .collect()
    }

    pub fn control_point_count(&self) -> usize {
        self.lines.iter().filter(|l| matches!(l, Line::C(_))).count()
    }

    /// Groups of images connected through control points, largest first.
    pub fn connected_groups(&self) -> Vec<Vec<usize>> {
        let n = self.image_count();
        let mut parent: Vec<usize> = (0..n).collect();
        fn find(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        for (a, b) in self.control_point_pairs() {
            if a < n && b < n {
                let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                if ra != rb {
                    parent[ra] = rb;
                }
            }
        }
        let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
        for i in 0..n {
            let r = find(&mut parent, i);
            groups.entry(r).or_default().push(i);
        }
        let mut g: Vec<Vec<usize>> = groups.into_values().collect();
        g.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
        g
    }

    /// Copy for rendering `images` only: every image carries its own values
    /// (no more links to the others), control points are dropped.
    pub fn only(&self, images: &[usize]) -> Pto {
        let all = self.images();
        let own = |i: usize| -> Option<Params> {
            let mut p = all.get(i).copied()?.clone();
            for (key, value) in p.tokens.iter_mut() {
                if let Some(from) = value.strip_prefix('=').and_then(|v| v.parse::<usize>().ok()) {
                    *value = all.get(from).and_then(|q| q.get(key)).unwrap_or("0").to_string();
                }
            }
            Some(p)
        };
        let mut lines: Vec<Line> = self.p().cloned().map(Line::P).into_iter().collect();
        lines.extend(self.lines.iter().filter(|l| matches!(l, Line::Other(t) if t.starts_with("m "))).cloned());
        lines.extend(images.iter().filter_map(|&i| own(i)).map(Line::I));
        // the parts masked out of each one
        lines.extend(self.lines.iter().filter_map(|l| {
            let Line::K(k) = l else { return None };
            let i = k.get_f64("i")? as usize;
            let mut k = k.clone();
            k.set("i", images.iter().position(|&j| j == i)?.to_string());
            Some(Line::K(k))
        }));
        Pto { lines }
    }

    /// Copy of the project pointing at downscaled proxy images.
    ///
    /// `proxies[i] = (path, scale)` where `scale` is proxy size / original size.
    /// Pixel-valued parameters (size, lens shift, crop, vignetting centre, masks)
    /// are rescaled; angles and normalised distortion are scale invariant.
    /// Control points are dropped: a proxy project is only used for rendering.
    pub fn with_proxies(&self, proxies: &[(String, f64)]) -> Pto {
        let mut out = Pto { lines: Vec::with_capacity(self.lines.len()) };
        let mut idx = 0usize;
        for l in &self.lines {
            match l {
                Line::I(p) => {
                    let mut p = p.clone();
                    if let Some((path, s)) = proxies.get(idx) {
                        let s = *s;
                        if (s - 1.0).abs() > 1e-9 {
                            for k in ["w", "h"] {
                                if let Some(v) = p.get_f64(k) {
                                    p.set(k, ((v * s).round().max(1.0) as i64).to_string());
                                }
                            }
                            for k in ["d", "e", "Vx", "Vy"] {
                                if let Some(v) = p.get_f64(k) {
                                    p.set_f64(k, v * s);
                                }
                            }
                            if let Some(c) = p.get("S") {
                                let v: Vec<String> = c
                                    .split(',')
                                    .map(|x| x.trim().parse::<f64>().map(|x| ((x * s).round() as i64).to_string()).unwrap_or_else(|_| x.to_string()))
                                    .collect();
                                p.set("S", v.join(","));
                            }
                        }
                        p.set_str("n", path);
                    }
                    idx += 1;
                    out.lines.push(Line::I(p));
                }
                Line::K(k) => {
                    let mut k = k.clone();
                    let img = k.get_f64("i").map(|v| v as usize);
                    if let (Some(i), Some(pts)) = (img, k.get_str("p")) {
                        if let Some((_, s)) = proxies.get(i) {
                            let scaled: Vec<String> = pts
                                .split_whitespace()
                                .map(|x| x.parse::<f64>().map(|x| fmt_num((x * s * 100.0).round() / 100.0)).unwrap_or_else(|_| x.to_string()))
                                .collect();
                            k.set_str("p", &scaled.join(" "));
                        }
                    }
                    out.lines.push(Line::K(k));
                }
                Line::C(_) => {}
                other => out.lines.push(other.clone()),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# hugin project file\n#hugin_ptoversion 2\np f1 w5093 h1372 v212  k0 E1.99896 R0 S39,5093,224,1234 n\"TIFF_m c:LZW r:CROP\"\nm i0\n\n#-hugin  cropFactor=5.96\ni w1600 h1200 f0 v60.35 Ra2.38 Eev2 r-0.55 p-2.29 y-75.01 TrX0 j0 a0 b-0.00064 c0 d4 e-2 g0 t0 Vb-0.24 Vx0 Vy0  Vm5 n\"/tmp/a b/IMG_1.jpg\"\ni w1600 h1200 f0 v=0 Ra=0 Eev1.99 r0.8 p0.5 y-44.8 a=0 b=0 c=0 d=0 e=0 Vm5 n\"IMG_2.jpg\"\nc n0 N1 x10 y20 X30 Y40 t0\nc n0 N1 x11 y21 X31 Y41 t1\nk i1 t0 p\"10 20 30 40.5 50 60\"\n";

    #[test]
    fn roundtrip_and_accessors() {
        let pto = Pto::parse(SAMPLE);
        assert_eq!(pto.image_count(), 2);
        assert_eq!(pto.projection(), 1);
        assert_eq!(pto.canvas(), (5093, 1372));
        assert_eq!(pto.hfov(), 212.0);
        assert_eq!(pto.crop(), Some(CropLrtb { left: 39, right: 5093, top: 224, bottom: 1234 }));
        assert_eq!(pto.image_path(0).unwrap(), "/tmp/a b/IMG_1.jpg");
        assert_eq!(pto.image_f64(1, "v"), Some(60.35));
        assert_eq!(pto.image_f64(1, "y"), Some(-44.8));
        assert_eq!(pto.control_point_pairs(), vec![(0, 1)]);
        let again = Pto::parse(&pto.to_text());
        assert_eq!(again, pto);
    }

    #[test]
    fn proxies_rescale_pixel_values() {
        let pto = Pto::parse(SAMPLE);
        let prox = pto.with_proxies(&[("p0.jpg".into(), 0.5), ("p1.jpg".into(), 0.5)]);
        assert_eq!(prox.image_size(0), Some((800, 600)));
        assert_eq!(prox.image_f64(0, "d"), Some(2.0));
        assert_eq!(prox.image_f64(0, "e"), Some(-1.0));
        assert_eq!(prox.image_f64(1, "d"), Some(2.0)); // linked to image 0
        assert_eq!(prox.image_path(1).unwrap(), "p1.jpg");
        assert_eq!(prox.control_point_count(), 0);
        assert!(prox.to_text().contains("k i1 t0 p\"5 10 15 20.25 25 30\""));
    }

    #[test]
    fn groups() {
        let mut pto = Pto::parse(SAMPLE);
        pto.lines.push(Line::I(Params::parse("w10 h10 n\"x.jpg\"")));
        let g = pto.connected_groups();
        assert_eq!(g, vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn images_taken_apart_keep_their_values() {
        let p = Pto::parse("p f2 w100 h50 v360\nm i0\n\ni w10 h5 v70 a0.1 y1 n\"a.jpg\"\ni w10 h5 v=0 a=0 y2 n\"b.jpg\"\ni w20 h9 v30 a0 y3 n\"c.jpg\"\ni w20 h9 v=2 a=2 y4 n\"d.jpg\"\nc n0 N1 x1 y1 X2 Y2 t0\n");
        let q = p.only(&[1, 3]);
        assert_eq!(q.image_count(), 2);
        assert_eq!((q.image_f64(0, "v"), q.image_f64(0, "a"), q.image_f64(1, "v"), q.image_f64(1, "y")), (Some(70.0), Some(0.1), Some(30.0), Some(4.0)));
        assert!(!q.to_text().contains('=') && q.control_point_count() == 0 && q.canvas() == (100, 50));
    }
}
