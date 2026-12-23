//! Places the pictures from their matches: orientations and field of view.
//!
//! Hugin's `autooptimiser` starts from the field of view written in the photo;
//! when there is none it assumes 50° and stays near it: the horizon waves and a
//! full turn never closes. Here several angles are tried, each with the
//! orientations that suit it, and the one that explains the matches best wins.
//! It also takes a fraction of the time.

use crate::pto::{Line, Pto};
use crate::refine::{self, fit, sane, Mesh, Model, Obs, LENS_WEIGHT};
use crate::rot::{self, M3, V3};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

pub struct Placed {
    /// Median disagreement of the matches, pixels.
    pub error: f64,
    /// Pictures that should overlap, for this answer or one almost as good, and
    /// that no match links.
    pub missing: Vec<(usize, usize)>,
}

/// Field of view of the longest side when nothing is known: phones are near
/// 65°, drones 80°, cameras anywhere from 25 to 75°.
const USUAL: f64 = 65.0;

fn matches(pto: &Pto) -> Vec<Obs> {
    pto.lines
        .iter()
        .filter_map(|l| {
            let Line::C(c) = l else { return None };
            // (the others are along lines)
            if c.get_f64("t").unwrap_or(0.0) != 0.0 {
                return None;
            }
            let get = |k: &str| c.get_f64(k);
            let (a, b) = (get("n")? as usize, get("N")? as usize);
            (a != b).then_some(Obs { a, b, pa: [get("x")? + 0.5, get("y")? + 0.5], pb: [get("X")? + 0.5, get("Y")? + 0.5], dir: [0.0; 3], off: 0.0, line: None })
        })
        .collect()
}

/// Rotation that takes the directions `a` nearest to the directions `b` (Horn).
fn rotation(pairs: &[(V3, V3)]) -> M3 {
    let mut s = [[0f64; 3]; 3];
    for (a, b) in pairs {
        for i in 0..3 {
            for j in 0..3 {
                s[i][j] += a[i] * b[j];
            }
        }
    }
    let n = [
        [s[0][0] + s[1][1] + s[2][2], s[1][2] - s[2][1], s[2][0] - s[0][2], s[0][1] - s[1][0]],
        [s[1][2] - s[2][1], s[0][0] - s[1][1] - s[2][2], s[0][1] + s[1][0], s[2][0] + s[0][2]],
        [s[2][0] - s[0][2], s[0][1] + s[1][0], s[1][1] - s[0][0] - s[2][2], s[1][2] + s[2][1]],
        [s[0][1] - s[1][0], s[2][0] + s[0][2], s[1][2] + s[2][1], s[2][2] - s[0][0] - s[1][1]],
    ];
    // largest eigenvalue: powers of the matrix, shifted to make it positive and
    // squared a few times (the first two can be close)
    let shift = 1.05 * pairs.len() as f64;
    let mut m = n;
    for (i, row) in m.iter_mut().enumerate() {
        row[i] += shift;
    }
    for _ in 0..24 {
        let mut p = [[0f64; 4]; 4];
        let mut top = 0f64;
        for i in 0..4 {
            for j in 0..4 {
                p[i][j] = (0..4).map(|k| m[i][k] * m[k][j]).sum();
                top = top.max(p[i][j].abs());
            }
        }
        for v in p.iter_mut().flatten() {
            *v /= top.max(1e-300);
        }
        m = p;
    }
    let k = (0..4).max_by(|&i, &j| m[i][i].total_cmp(&m[j][j])).unwrap_or(0);
    let q = m[k];
    let l = q.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-300);
    let [w, x, y, z] = q.map(|v| v / l);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// Rotation from the camera of `a` to that of `b` that suits most of their
/// matches, and how many.
fn between(model: &Model, obs: &[&Obs], a: usize) -> (M3, usize) {
    let rays: Vec<(V3, V3)> = obs
        .iter()
        .map(|o| {
            let (x, y) = (model.lenses[model.lens[o.a]].unproject(o.pa), model.lenses[model.lens[o.b]].unproject(o.pb));
            if o.a == a { (x, y) } else { (y, x) }
        })
        .collect();
    let near = 0.02 * model.lenses[model.lens[a]].w / model.lenses[model.lens[a]].focal();
    let agree = |r: &M3, t: f64| -> Vec<(V3, V3)> { rays.iter().copied().filter(|(x, y)| rot::norm(rot::sub(rot::apply(r, *x), *y)) < t).collect() };
    let mut best: (Vec<(V3, V3)>, M3) = (vec![], rotation(&rays));
    let n = rays.len();
    // pairs of matches far apart, the same ones each time
    for k in 0..(n * (n - 1) / 2).min(120) {
        let i = k * 7 % n;
        let j = (i + 1 + k * 5 % (n - 1).max(1)) % n;
        if i == j || rot::norm(rot::sub(rays[i].0, rays[j].0)) < 0.03 {
            continue;
        }
        let r = rotation(&[rays[i], rays[j]]);
        let g = agree(&r, near);
        if g.len() > best.0.len() {
            best = (g, r);
        }
    }
    if best.0.len() >= 2 {
        best.1 = rotation(&best.0);
        let again = agree(&best.1, near);
        if again.len() >= best.0.len() {
            best = (again.clone(), rotation(&again));
        }
    }
    (best.1, best.0.len())
}

/// Orientations from picture to picture, along the surest links.
fn chain(model: &mut Model, group: &[usize], links: &BTreeMap<(usize, usize), Vec<&Obs>>) {
    let found: Vec<(usize, usize, M3, usize)> = links.par_iter().map(|(&(a, b), o)| { let (r, n) = between(model, o, a); (a, b, r, n) }).collect();
    let start = group.iter().copied().max_by_key(|&i| found.iter().filter(|f| f.0 == i || f.1 == i).map(|f| f.3).sum::<usize>()).unwrap_or(group[0]);
    let mut done: BTreeSet<usize> = [start].into();
    model.cams[start] = rot::IDENTITY;
    while done.len() < group.len() {
        let Some(&(a, b, r, _)) = found.iter().filter(|f| done.contains(&f.0) != done.contains(&f.1)).max_by_key(|f| f.3) else { break };
        // camera of b = r · camera of a
        if done.contains(&a) {
            model.cams[b] = rot::orthonormalize(&rot::mul(&r, &model.cams[a]));
            done.insert(b);
        } else {
            model.cams[a] = rot::orthonormalize(&rot::mul(&rot::transpose(&r), &model.cams[b]));
            done.insert(a);
        }
    }
}

fn error(m: &Model, o: &Obs) -> f64 {
    m.lenses[m.lens[o.a]].focal() * rot::norm(rot::sub(m.unproject(o.a, o.pa), m.unproject(o.b, o.pb)))
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// Share of picture `a` that `b` shows too.
fn overlap(m: &Model, a: usize, b: usize) -> f64 {
    let (la, lb) = (&m.lenses[m.lens[a]], &m.lenses[m.lens[b]]);
    const N: usize = 9;
    let seen = (0..N * N)
        .filter(|k| {
            let p = [(k % N) as f64 + 0.5, (k / N) as f64 + 0.5];
            m.project(b, m.unproject(a, [p[0] / N as f64 * la.w, p[1] / N as f64 * la.h])).is_some_and(|q| q[0] > 0.0 && q[1] > 0.0 && q[0] < lb.w && q[1] < lb.h)
        })
        .count();
    seen as f64 / (N * N) as f64
}

/// Sets the orientations and the lens of the pictures `group` (linked to each
/// other) in the project. `known`: the field of view it holds was read from the
/// photo, not guessed. None: the matches do not allow it, nothing is changed.
pub fn place(pto: &mut Pto, group: &[usize], known: bool) -> Option<Placed> {
    let (lenses, lens, cams) = refine::read(pto)?;
    let obs: Vec<Obs> = matches(pto).into_iter().filter(|o| group.contains(&o.a) && group.contains(&o.b)).collect();
    if group.len() < 2 || obs.len() < 3 * (group.len() - 1) {
        return None;
    }
    let mut links: BTreeMap<(usize, usize), Vec<&Obs>> = BTreeMap::new();
    for o in &obs {
        links.entry((o.a.min(o.b), o.a.max(o.b))).or_default().push(o);
    }
    let n = lens.len();
    let mesh: Vec<Mesh> = lens.iter().map(|&k| Mesh::new(lenses[k].w, lenses[k].h)).collect();
    let blank = Model { lenses, lens, cams, speed: vec![[0.0; 3]; n], sideways: false, readout: 0.0, mesh };
    // focal lengths to try, as multiples of the one at hand
    let first = blank.lenses[blank.lens[group[0]]];
    let unit = first.focal();
    let usual = if known {
        1.0
    } else {
        let half = USUAL.to_radians() / 2.0;
        first.w.max(first.h) / 2.0 / if first.fisheye { half * 2.3 } else { half.tan() } / unit
    };
    let tries: Vec<f64> = if known { vec![1.0, 0.9, 1.1] } else { [0.45, 0.55, 0.67, 0.8, 0.9, 1.0, 1.15, 1.35, 1.6, 2.0, 2.6, 3.5].iter().map(|k| k * usual).collect() };
    let spread = if known { 0.05 } else { 0.35 };
    let mut answers: Vec<(f64, Model, Option<(f64, Model)>)> = tries
        .par_iter()
        .filter_map(|&k| {
            let mut m = blank.clone();
            for l in &mut m.lenses {
                let f = l.focal() * k;
                l.p[0] = 2.0 * if l.fisheye { l.w / 2.0 / f } else { (l.w / 2.0 / f).atan() }.to_degrees();
            }
            if !m.lenses.iter().all(sane) {
                return None;
            }
            chain(&mut m, group, &links);
            let full = m.lenses[m.lens[group[0]]].focal();
            fit(&mut m, &obs, group, false, false, true, full);
            let plain = m.clone();
            fit(&mut m, &obs, group, true, false, true, full);
            // (the matches of a pair are all wrong together: they weigh less than they number)
            let s = 3.0 * (first.w.max(first.h) / 2000.0).max(0.5);
            let sum = |m: &Model| -> f64 { obs.iter().map(|o| (1.0 + (error(m, o) / s).powi(2)).ln()).sum() };
            let data = sum(&m);
            let plain = (!known).then(|| (sum(&plain), plain));
            let off = (m.lenses[m.lens[group[0]]].focal() / unit / usual).ln() / spread;
            Some((data + 0.5 * LENS_WEIGHT * 0.2 * off * off, m, plain))
        })
        .collect();
    answers.sort_by(|a, b| a.0.total_cmp(&b.0));
    let best = answers.first()?.clone();
    // pictures that overlap without a match, for each of the good answers
    let mut missing = BTreeSet::new();
    // (without a known focal length, one row of pictures says little of the
    // angle: whether it goes all the way round is worth looking at with the
    // usual angles, even if the matches seem to prefer another one)
    let worth = |c: f64, k: f64| c <= k * best.0 + 0.02 * k * obs.len() as f64;
    let good: Vec<&Model> = answers
        .iter()
        .filter(|a| worth(a.0, 1.3))
        .map(|a| &a.1)
        .chain(answers.iter().filter_map(|a| a.2.as_ref()).filter(|p| worth(p.0, 4.0)).map(|p| &p.1))
        .collect();
    for m in good {
        for (x, &a) in group.iter().enumerate() {
            for &b in &group[x + 1..] {
                if !links.contains_key(&(a.min(b), a.max(b))) && overlap(m, a, b).max(overlap(m, b, a)) > 0.12 {
                    missing.insert((a.min(b), a.max(b)));
                }
            }
        }
    }
    let error = median(obs.iter().map(|o| error(&best.1, o)).collect());
    if std::env::var_os("PANOCRAFT_VERBOSE").is_some() {
        for (c, m, _) in &answers {
            eprintln!("  placement : {:.1}° coût {c:.1}", m.lenses[m.lens[group[0]]].p[0]);
        }
        eprintln!("  placement : {} images, {} repères, médiane {error:.2} px, liens manquants {missing:?}", group.len(), obs.len());
    }
    refine::write(pto, &best.1);
    Some(Placed { error, missing: missing.into_iter().collect() })
}

/// Takes out the matches of the pairs of pictures that contradict all the
/// others once in place (look-alike windows), unless they are all that links a
/// picture. Returns how many pairs were dropped.
pub fn drop_false_pairs(pto: &mut Pto, group: &[usize]) -> usize {
    let Some((lenses, lens, cams)) = refine::read(pto) else { return 0 };
    let n = lens.len();
    let wide = lenses.iter().map(|l| l.w.max(l.h)).fold(0.0, f64::max);
    let m = Model { mesh: lens.iter().map(|&k| Mesh::new(lenses[k].w, lenses[k].h)).collect(), lenses, lens, cams, speed: vec![[0.0; 3]; n], sideways: false, readout: 0.0 };
    let mut off: BTreeMap<(usize, usize), Vec<f64>> = BTreeMap::new();
    for o in matches(pto).into_iter().filter(|o| group.contains(&o.a) && group.contains(&o.b)) {
        off.entry((o.a.min(o.b), o.a.max(o.b))).or_default().push(error(&m, &o));
    }
    let off: BTreeMap<(usize, usize), f64> = off.into_iter().map(|(k, v)| (k, median(v))).collect();
    let limit = (6.0 * median(off.values().copied().collect())).max(0.03 * wide);
    let mut bad: Vec<((usize, usize), f64)> = off.into_iter().filter(|p| p.1 > limit).collect();
    bad.sort_by(|a, b| b.1.total_cmp(&a.1));
    let whole = pto.connected_groups().len();
    let mut dropped = 0;
    for (pair, _) in bad {
        let mut without = pto.clone();
        without.lines.retain(|l| {
            let Line::C(c) = l else { return true };
            let (Some(a), Some(b)) = (c.get_f64("n"), c.get_f64("N")) else { return true };
            (a.min(b) as usize, a.max(b) as usize) != pair
        });
        if without.connected_groups().len() == whole {
            *pto = without;
            dropped += 1;
        }
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horn() {
        let r = rot::from_hugin(40.0, -20.0, 10.0);
        let v = [[1.0, 0.2, 0.1], [0.0, 1.0, 0.3], [0.2, 0.1, 1.0], [0.5, -0.4, 0.7]].map(rot::normalize);
        let pairs: Vec<(V3, V3)> = v.iter().map(|&a| (a, rot::apply(&r, a))).collect();
        assert!(rot::angle_between(&rotation(&pairs), &r) < 1e-6);
        assert!(rot::angle_between(&rotation(&pairs[..2]), &r) < 1e-6);
    }

    /// A project of one row of `n` pictures of the given field of view, matched
    /// with their neighbours; `closed`: the last one with the first one too.
    fn row(n: usize, turn: f64, fov: f64, written: f64, closed: bool) -> Pto {
        let (w, h) = (4000.0, 3000.0);
        let lens = refine::Lens { fisheye: false, w, h, p: [fov, 0.0, -0.02, 0.0, 0.0, 0.0] };
        let cams: Vec<M3> = (0..n).map(|i| rot::from_hugin(i as f64 * turn, 3.0 * (i % 3) as f64, 2.0 * (i % 2) as f64)).collect();
        let mut t = String::from("p f2 w3000 h1500 v360  n\"TIFF_m\"\nm i0\n");
        for i in 0..n {
            t += &format!("i w4000 h3000 f0 v{} r0 p0 y0 a0 b0 c0 d0 e0 n\"{i}.jpg\"\n", if i == 0 { written.to_string() } else { "=0".into() });
        }
        for i in 0..n {
            let j = (i + 1) % n;
            if j == 0 && !closed {
                break;
            }
            for k in 0..40 {
                let (yaw, pitch) = ((i as f64 + 0.5) * turn + ((k * 7) % 11) as f64 - 5.0, ((k * 5) % 23) as f64 - 11.0);
                let d = rot::direction(yaw, pitch);
                let (Some(a), Some(b)) = (lens.project(rot::apply(&cams[i], d)), lens.project(rot::apply(&cams[j], d))) else { continue };
                t += &format!("c n{i} N{j} x{} y{} X{} Y{} t0\n", a[0] - 0.5, a[1] - 0.5, b[0] - 0.5, b[1] - 0.5);
            }
        }
        Pto::parse(&t)
    }

    #[test]
    fn finds_the_field_of_view() {
        for (fov, written) in [(81.0, 50.0), (38.0, 50.0), (65.0, 50.0), (100.0, 50.0)] {
            let mut p = row(12, 30.0, fov, written, true);
            let all: Vec<usize> = (0..12).collect();
            let r = place(&mut p, &all, false).unwrap();
            let v = p.image_f64(0, "v").unwrap();
            assert!((v / fov - 1.0).abs() < 0.02 && r.error < 1.0, "{fov}: {v} {}", r.error);
        }
    }

    #[test]
    fn sees_that_a_turn_should_close() {
        let mut p = row(12, 30.0, 66.0, 50.0, false);
        let all: Vec<usize> = (0..12).collect();
        let r = place(&mut p, &all, false).unwrap();
        assert!(r.missing.contains(&(0, 11)), "{:?}", r.missing);
    }
}
