//! 3-D camera orientations.
//!
//! A camera orientation is the rotation `C` taking world directions to camera
//! coordinates (x right, y down, z forward). World (right-handed): x forward
//! at yaw 0, y to the left, z up. Every orientation is a proper rotation. Hugin's image parameters (yaw y, pitch p, roll r, degrees)
//! convert to and from it with [`from_hugin`] / [`to_hugin`] (convention checked
//! against `nona`: positive yaw looks right, positive pitch up, positive roll
//! turns the picture clockwise).

pub type V3 = [f64; 3];
/// Row-major 3×3 matrix.
pub type M3 = [[f64; 3]; 3];

pub const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
pub const UP: V3 = [0.0, 0.0, 1.0];

pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

pub fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn normalize(a: V3) -> V3 {
    let n = norm(a);
    if n > 1e-12 {
        scale(a, 1.0 / n)
    } else {
        a
    }
}

pub fn mul(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    r
}

pub fn transpose(a: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = a[j][i];
        }
    }
    r
}

pub fn apply(a: &M3, v: V3) -> V3 {
    [dot(a[0], v), dot(a[1], v), dot(a[2], v)]
}

/// Rotation by `|w|` radians about the axis `w` (Rodrigues).
pub fn exp(w: V3) -> M3 {
    let t = norm(w);
    if t < 1e-12 {
        return IDENTITY;
    }
    let k = scale(w, 1.0 / t);
    let (s, c) = t.sin_cos();
    let v = 1.0 - c;
    [
        [c + k[0] * k[0] * v, k[0] * k[1] * v - k[2] * s, k[0] * k[2] * v + k[1] * s],
        [k[1] * k[0] * v + k[2] * s, c + k[1] * k[1] * v, k[1] * k[2] * v - k[0] * s],
        [k[2] * k[0] * v - k[1] * s, k[2] * k[1] * v + k[0] * s, c + k[2] * k[2] * v],
    ]
}

/// Nearest proper rotation (Gram-Schmidt on the rows): products of many
/// rotations drift away from orthonormality.
pub fn orthonormalize(m: &M3) -> M3 {
    let x = normalize(m[0]);
    let y = normalize(sub(m[1], scale(x, dot(x, m[1]))));
    let z = cross(x, y);
    [x, y, z]
}

/// Inverse of [`exp`]: the axis of a rotation, as long as its angle.
pub fn log(r: &M3) -> V3 {
    let v = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
    let s = norm(v);
    if s < 1e-12 { [0.0; 3] } else { scale(v, angle(r) / s) }
}

/// Angle of a rotation matrix, radians.
pub fn angle(r: &M3) -> f64 {
    let c = (r[0][0] + r[1][1] + r[2][2] - 1.0) / 2.0;
    let s = norm([r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]]) / 2.0;
    s.atan2(c)
}

/// Angle between two orientations, radians.
pub fn angle_between(a: &M3, b: &M3) -> f64 {
    angle(&mul(a, &transpose(b)))
}

/// Viewing direction (camera z axis) in world coordinates.
pub fn forward(c: &M3) -> V3 {
    c[2]
}

/// Camera x axis (picture's right) in world coordinates.
pub fn right(c: &M3) -> V3 {
    c[0]
}

/// Picture's up direction in world coordinates.
pub fn up(c: &M3) -> V3 {
    scale(c[1], -1.0)
}

/// Direction for a yaw / pitch (degrees).
pub fn direction(yaw: f64, pitch: f64) -> V3 {
    let (y, p) = (yaw.to_radians(), pitch.to_radians());
    [p.cos() * y.cos(), -p.cos() * y.sin(), p.sin()]
}

/// Yaw / pitch (degrees) of a direction.
pub fn yaw_pitch(d: V3) -> (f64, f64) {
    let d = normalize(d);
    ((-d[1]).atan2(d[0]).to_degrees(), d[2].clamp(-1.0, 1.0).asin().to_degrees())
}

pub fn from_hugin(yaw: f64, pitch: f64, roll: f64) -> M3 {
    let (y, p, r) = (yaw.to_radians(), pitch.to_radians(), roll.to_radians());
    let f = direction(yaw, pitch);
    let rh = [-y.sin(), -y.cos(), 0.0];
    let uh = [-p.sin() * y.cos(), p.sin() * y.sin(), p.cos()];
    let (s, c) = r.sin_cos();
    let right = sub(scale(rh, c), scale(uh, s));
    let up = add(scale(uh, c), scale(rh, s));
    [right, scale(up, -1.0), f]
}

/// Hugin's (yaw, pitch, roll) in degrees.
pub fn to_hugin(c: &M3) -> (f64, f64, f64) {
    let f = forward(c);
    let pitch = f[2].clamp(-1.0, 1.0).asin();
    let yaw = if f[0].hypot(f[1]) > 1e-9 {
        (-f[1]).atan2(f[0])
    } else {
        // straight up or down: the yaw is whatever leaves no roll
        let u = up(c);
        let u = if pitch < 0.0 { u } else { scale(u, -1.0) };
        (-u[1]).atan2(u[0])
    };
    let rh = [-yaw.sin(), -yaw.cos(), 0.0];
    let uh = [-pitch.sin() * yaw.cos(), pitch.sin() * yaw.sin(), pitch.cos()];
    let r = right(c);
    let roll = (-dot(r, uh)).atan2(dot(r, rh));
    (yaw.to_degrees(), pitch.to_degrees(), roll.to_degrees())
}

/// Unit quaternion (w, x, y, z) of a rotation matrix.
fn to_quat(m: &M3) -> [f64; 4] {
    let t = m[0][0] + m[1][1] + m[2][2];
    let q = if t > 0.0 {
        let s = (t + 1.0).sqrt() * 2.0;
        [0.25 * s, (m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [(m[2][1] - m[1][2]) / s, 0.25 * s, (m[0][1] + m[1][0]) / s, (m[0][2] + m[2][0]) / s]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [(m[0][2] - m[2][0]) / s, (m[0][1] + m[1][0]) / s, 0.25 * s, (m[1][2] + m[2][1]) / s]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [(m[1][0] - m[0][1]) / s, (m[0][2] + m[2][0]) / s, (m[1][2] + m[2][1]) / s, 0.25 * s]
    };
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
}

fn from_quat(q: [f64; 4]) -> M3 {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let [w, x, y, z] = [q[0] / n, q[1] / n, q[2] / n, q[3] / n];
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// Mean of rotations that are close to each other.
pub fn mean(rs: &[M3]) -> M3 {
    if rs.is_empty() {
        return IDENTITY;
    }
    let q0 = to_quat(&rs[0]);
    let mut acc = [0.0; 4];
    for r in rs {
        let q = to_quat(r);
        let s = if q.iter().zip(&q0).map(|(a, b)| a * b).sum::<f64>() < 0.0 { -1.0 } else { 1.0 };
        for k in 0..4 {
            acc[k] += s * q[k];
        }
    }
    from_quat(acc)
}

/// Rotation turning unit vector `a` onto unit vector `b` (shortest arc).
pub fn align_vectors(a: V3, b: V3) -> M3 {
    let (a, b) = (normalize(a), normalize(b));
    let c = cross(a, b);
    let s = norm(c);
    let d = dot(a, b);
    if s < 1e-12 {
        if d > 0.0 {
            return IDENTITY;
        }
        // opposite: half turn about any perpendicular axis
        let p = if a[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        return exp(scale(normalize(cross(a, p)), std::f64::consts::PI));
    }
    exp(scale(c, s.atan2(d) / s))
}

/// Eigenvector of the smallest eigenvalue of a symmetric 3×3 matrix, and the
/// eigenvalues in increasing order (Jacobi iterations).
pub fn smallest_eigen(m: &M3) -> (V3, [f64; 3]) {
    let mut a = *m;
    let mut v = IDENTITY;
    for _ in 0..50 {
        let (mut p, mut q, mut big) = (0, 1, 0.0);
        for i in 0..3 {
            for j in i + 1..3 {
                if a[i][j].abs() > big {
                    big = a[i][j].abs();
                    p = i;
                    q = j;
                }
            }
        }
        if big < 1e-15 {
            break;
        }
        let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
        let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
        let t = if theta == 0.0 { 1.0 } else { t };
        let c = 1.0 / (t * t + 1.0).sqrt();
        let s = t * c;
        let mut j = IDENTITY;
        j[p][p] = c;
        j[q][q] = c;
        j[p][q] = s;
        j[q][p] = -s;
        a = mul(&mul(&transpose(&j), &a), &j);
        v = mul(&v, &j);
    }
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&x, &y| a[x][x].total_cmp(&a[y][y]));
    let k = idx[0];
    ([v[0][k], v[1][k], v[2][k]], [a[idx[0]][idx[0]], a[idx[1]][idx[1]], a[idx[2]][idx[2]]])
}

/// The world's up direction for a set of camera orientations, in the frame
/// those orientations are expressed in: the direction most perpendicular to the
/// pictures' horizontal axes (cameras are held roughly level), oriented so that
/// the pictures' tops point up on average. Falls back to the mean picture-up
/// direction when the axes do not pin it down (a short pan).
pub fn level_up(cams: &[M3]) -> V3 {
    let mut m = [[0.0; 3]; 3];
    let mut mean_up = [0.0; 3];
    for c in cams {
        let r = right(c);
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += r[i] * r[j];
            }
        }
        mean_up = add(mean_up, up(c));
    }
    if cams.is_empty() {
        return UP;
    }
    let (v, ev) = smallest_eigen(&m);
    let n = cams.len() as f64;
    let up = if ev[1] / n < 0.02 {
        // all the horizontal axes are nearly parallel: no information
        normalize(mean_up)
    } else {
        v
    };
    let up = normalize(up);
    if dot(up, mean_up) < 0.0 {
        scale(up, -1.0)
    } else {
        up
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Direction of picture pixel (u, v) for a camera of `hfov` degrees and `w`×`h` pixels.
    fn pixel_dir(c: &M3, u: f64, v: f64, w: f64, h: f64, hfov: f64) -> (f64, f64) {
        let f = w / 2.0 / (hfov.to_radians() / 2.0).tan();
        let cam = [(u - w / 2.0) / f, (v - h / 2.0) / f, 1.0];
        yaw_pitch(apply(&transpose(c), cam))
    }

    #[test]
    fn matches_nona() {
        // where `nona` put markers of a 400×300 picture (hfov 60) on an
        // equirectangular panorama
        let cases = [
            ((30.0, 20.0, 0.0), (200.0, 50.0), (29.9, 36.1)),
            ((30.0, 20.0, 10.0), (200.0, 50.0), (33.3, 35.9)),
            ((30.0, 20.0, 10.0), (350.0, 150.0), (53.7, 14.5)),
            ((0.0, 0.0, 30.0), (200.0, 50.0), (8.1, 14.0)),
            ((0.0, 0.0, 30.0), (350.0, 150.0), (20.4, -11.3)),
            ((0.0, -89.0, 30.0), (350.0, 150.0), (117.9, -67.0)),
            ((0.0, -89.0, 30.0), (200.0, 50.0), (28.2, -72.9)),
        ];
        for ((y, p, r), (u, v), (ey, ep)) in cases {
            let c = from_hugin(y, p, r);
            let (gy, gp) = pixel_dir(&c, u, v, 400.0, 300.0, 60.0);
            assert!((gy - ey).abs() < 0.6 && (gp - ep).abs() < 0.6, "{y},{p},{r} ({u},{v}): {gy:.1},{gp:.1} vs {ey},{ep}");
        }
    }

    #[test]
    fn proper_rotations() {
        for &(y, p, r) in &[(10.0, 20.0, 30.0), (-170.0, -80.0, 5.0), (0.0, 0.0, 0.0)] {
            let c = from_hugin(y, p, r);
            // right × down = forward
            assert!(norm(sub(cross(c[0], c[1]), c[2])) < 1e-12);
            assert!(angle_between(&orthonormalize(&c), &c) < 1e-12);
            assert!(angle_between(&mean(&[c]), &c) < 1e-9);
        }
    }

    #[test]
    fn hugin_round_trip() {
        for &(y, p, r) in &[(10.0, 20.0, 30.0), (-170.0, -80.0, 5.0), (90.0, 0.0, -45.0), (0.0, 89.0, 170.0)] {
            let c = from_hugin(y, p, r);
            let (y2, p2, r2) = to_hugin(&c);
            assert!(angle_between(&c, &from_hugin(y2, p2, r2)) < 1e-9);
            assert!((p - p2).abs() < 1e-9);
        }
        // straight down: still the same orientation
        let c = from_hugin(40.0, -90.0, 10.0);
        let (y2, p2, r2) = to_hugin(&c);
        assert!(angle_between(&c, &from_hugin(y2, p2, r2)) < 1e-9);
    }

    #[test]
    fn exp_and_mean() {
        let a = exp([0.0, 0.0, 0.3]);
        assert!((angle(&a) - 0.3).abs() < 1e-12);
        let m = mean(&[exp([0.0, 0.0, 0.2]), exp([0.0, 0.0, 0.4])]);
        assert!(angle_between(&m, &a) < 1e-9);
        let r = align_vectors([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let v = apply(&r, [1.0, 0.0, 0.0]);
        assert!(norm(sub(v, [0.0, 0.0, 1.0])) < 1e-12);
    }

    #[test]
    fn level_finds_up_from_a_rolled_sweep() {
        // cameras turning around, looking a bit up and down, some roll; whole
        // set seen in a tilted frame
        let tilt = exp([0.3, -0.2, 0.0]);
        let cams: Vec<M3> = (0..24)
            .map(|i| {
                let c = from_hugin(i as f64 * 15.0, if i % 2 == 0 { -40.0 } else { 30.0 }, (i as f64 * 1.7).sin() * 8.0);
                mul(&c, &transpose(&tilt))
            })
            .collect();
        let u = level_up(&cams);
        let truth = apply(&tilt, UP);
        assert!(dot(u, truth) > 0.995, "{u:?} vs {truth:?}");
    }
}
