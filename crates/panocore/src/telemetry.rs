//! Camera orientation recorded by the drone itself.
//!
//! DJI videos carry a `djmd` data track: one protobuf message per frame, with
//! the angles of the gimbal measured by its own gyroscopes. It knows where the
//! camera points even in front of a plain blue sky, where nothing in the
//! picture can tell.
//!
//! The field numbers and the meaning of the angles change with the model (and
//! with electronic stabilisation, which levels the picture afterwards), and
//! none of it is documented. So every plausible reading is compared with the
//! motion seen in the pictures wherever they do show something: the best one
//! is used if it agrees, and the track is ignored otherwise.

use crate::engine::Engine;
use crate::rot::{self, M3};
use std::path::Path;
use std::process::Stdio;

/// One series of angles found in the track.
#[derive(Debug, Clone)]
struct Series {
    /// Seconds, on the clock of `Telemetry::clock`; increasing.
    times: Vec<f64>,
    /// Pitch, roll, yaw in radians (yaw unwrapped).
    angles: Vec<[f64; 3]>,
}

#[derive(Debug, Clone)]
pub struct Telemetry {
    /// Time of each video frame on the drone's clock (seconds).
    clock: Vec<f64>,
    series: Vec<Series>,
}

/// How the angles translate to the orientation of the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Reading {
    /// The camera hangs from a body leaning sideways by the roll.
    Hanging,
    /// Same, and the picture is levelled by the electronic stabilisation.
    HangingLevelled,
    /// Same, and the picture is turned back by the roll.
    HangingCounterRolled,
    /// Yaw and pitch only.
    Level,
}

const READINGS: [Reading; 4] = [Reading::Hanging, Reading::HangingLevelled, Reading::HangingCounterRolled, Reading::Level];

// ---------------------------------------------------------------------------
// protobuf, just enough of it

#[derive(Debug, Clone, Copy)]
enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
    Other,
}

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..70).step_by(7) {
        let c = *b.get(*i)?;
        *i += 1;
        if shift < 64 {
            v |= ((c & 0x7f) as u64) << shift;
        }
        if c < 0x80 {
            return Some(v);
        }
    }
    None
}

/// Fields of a message; None if the bytes are not one.
fn fields(b: &[u8]) -> Option<Vec<(u32, Value<'_>)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let key = varint(b, &mut i)?;
        let n = (key >> 3) as u32;
        if n == 0 {
            return None;
        }
        let len = match key & 7 {
            0 => {
                out.push((n, Value::Int(varint(b, &mut i)?)));
                continue;
            }
            1 => 8,
            5 => 4,
            2 => varint(b, &mut i)? as usize,
            _ => return None,
        };
        let s = b.get(i..i.checked_add(len)?)?;
        i += len;
        out.push((n, if key & 7 == 2 { Value::Bytes(s) } else { Value::Other }));
    }
    Some(out)
}

fn sub<'a>(f: &[(u32, Value<'a>)], n: u32) -> Option<&'a [u8]> {
    f.iter().find_map(|(k, v)| match v {
        Value::Bytes(b) if *k == n => Some(*b),
        _ => None,
    })
}

fn int(f: &[(u32, Value)], n: u32) -> Option<u64> {
    f.iter().find_map(|(k, v)| match v {
        Value::Int(x) if *k == n => Some(*x),
        _ => None,
    })
}

/// A message that can be three angles in tenths of a degree (absent = 0).
fn angles(b: &[u8]) -> Option<[f64; 3]> {
    let mut a = [0.0; 3];
    for (n, v) in fields(b)? {
        let Value::Int(v) = v else { return None };
        let v = v as i64;
        if !(1..=3).contains(&n) || v.abs() > 3600 {
            return None;
        }
        a[n as usize - 1] = (v as f64 / 10.0).to_radians();
    }
    Some(a)
}

// ---------------------------------------------------------------------------

/// Reads the orientation track of a video, if it has one.
pub fn read(engine: &Engine, path: &Path, fps: f64) -> Option<Telemetry> {
    let info = engine.command("ffmpeg").args(["-hide_banner", "-nostdin", "-i"]).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().ok()?;
    let stream = djmd_stream(&String::from_utf8_lossy(&info.stderr))?;
    let out = engine
        .command("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-map", &format!("0:{stream}"), "-c", "copy", "-f", "data", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse(&out.stdout, fps)
}

/// Number of the `djmd` stream in ffmpeg's description of the file.
fn djmd_stream(text: &str) -> Option<usize> {
    let l = text.lines().map(str::trim).find(|l| l.starts_with("Stream #0:") && l.contains("(djmd"))?;
    let digits: String = l["Stream #0:".len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn parse(data: &[u8], fps: f64) -> Option<Telemetry> {
    // the messages of all frames one after the other read as a single one:
    // field 3 repeats, once per frame
    let top = fields(data)?;
    let frames: Vec<Vec<(u32, Value)>> = top.iter().filter_map(|(n, v)| if let (3, Value::Bytes(b)) = (n, v) { Some(fields(b).unwrap_or_default()) } else { None }).collect();
    let n = frames.len();
    if n < 10 {
        return None;
    }
    // frame times: field 1.2, microseconds
    let stamps: Vec<Option<f64>> = frames.iter().map(|f| Some(int(&fields(sub(f, 1)?)?, 2)? as f64 * 1e-6)).collect();
    let good = stamps.iter().all(Option::is_some) && stamps.windows(2).all(|w| w[1] > w[0]);
    let clock: Vec<f64> = if good { stamps.into_iter().flatten().collect() } else { (0..n).map(|k| k as f64 / fps.max(1.0)).collect() };

    // every sub-message that can be angles, by position (a.b)
    type Found = Vec<(usize, [f64; 3], Option<f64>)>;
    let mut found: std::collections::BTreeMap<(u32, u32), Found> = Default::default();
    for (k, f) in frames.iter().enumerate() {
        for (a, v) in f {
            let Value::Bytes(b) = v else { continue };
            let Some(inner) = fields(b) else { continue };
            // time of the measure: field 1.6 of the same block, milliseconds
            let t = sub(&inner, 1).and_then(fields).and_then(|h| int(&h, 6)).map(|t| t as f64 * 1e-3);
            for (c, v) in &inner {
                let Value::Bytes(b) = v else { continue };
                if let Some(x) = angles(b) {
                    found.entry((*a, *c)).or_default().push((k, x, t));
                }
            }
        }
    }
    let series: Vec<Series> = found.into_values().filter(|v| v.len() * 10 >= n * 9).filter_map(|v| make_series(&v, &clock)).collect();
    (!series.is_empty()).then_some(Telemetry { clock, series })
}

fn make_series(v: &[(usize, [f64; 3], Option<f64>)], clock: &[f64]) -> Option<Series> {
    // the angles are measured less often than there are frames: keep each
    // measure once, at its own time if it is on the same clock
    let own = v.iter().all(|(k, _, t)| t.is_some_and(|t| (t - clock[*k]).abs() < 0.5)) && v.windows(2).all(|w| w[1].2 >= w[0].2);
    let (mut times, mut angles): (Vec<f64>, Vec<[f64; 3]>) = (vec![], vec![]);
    for &(k, mut a, t) in v {
        let t = if own { t.unwrap_or(clock[k]) } else { clock[k] };
        if let (Some(&t0), Some(&p)) = (times.last(), angles.last()) {
            if t <= t0 || (!own && a == [p[0], p[1], wrap(p[2])]) {
                continue;
            }
            a[2] = p[2] + wrap(a[2] - p[2]);
        }
        times.push(t);
        angles.push(a);
    }
    // the yaw of a panorama turns
    let (lo, hi) = angles.iter().fold((f64::MAX, f64::MIN), |(l, h), a| (l.min(a[2]), h.max(a[2])));
    (times.len() >= 5 && hi - lo > 0.3).then_some(Series { times, angles })
}

fn wrap(a: f64) -> f64 {
    use std::f64::consts::PI;
    (a + PI).rem_euclid(2.0 * PI) - PI
}

impl Series {
    fn at(&self, t: f64) -> [f64; 3] {
        let j = self.times.partition_point(|&x| x < t);
        if j == 0 {
            return self.angles[0];
        }
        if j == self.times.len() {
            return self.angles[j - 1];
        }
        let u = (t - self.times[j - 1]) / (self.times[j] - self.times[j - 1]);
        std::array::from_fn(|c| self.angles[j - 1][c] * (1.0 - u) + self.angles[j][c] * u)
    }
}

/// Orientation (world → camera) of the picture for some angles.
fn orientation([pitch, roll, yaw]: [f64; 3], reading: Reading) -> M3 {
    let level = rot::from_hugin(yaw.to_degrees(), pitch.to_degrees(), 0.0);
    if reading == Reading::Level {
        return level;
    }
    // the body leans around its own forward axis, then the camera tilts
    // around the body's right axis
    let body = rot::from_hugin(yaw.to_degrees(), 0.0, roll.to_degrees());
    // turns a camera by some pitch and roll around its own axes
    let turn = |pitch: f64, roll: f64, c: &M3| rot::mul(&rot::mul(&rot::from_hugin(0.0, pitch, roll), &rot::transpose(&rot::from_hugin(0.0, 0.0, 0.0))), c);
    let hanging = turn(pitch.to_degrees(), 0.0, &body);
    match reading {
        Reading::Hanging => hanging,
        Reading::HangingCounterRolled => turn(0.0, -roll.to_degrees(), &hanging),
        _ => {
            let (y, p) = rot::yaw_pitch(rot::forward(&hanging));
            rot::from_hugin(y, p, 0.0)
        }
    }
}

impl Telemetry {
    /// Orientation of the frames taken at `times` (seconds in the video), if
    /// some reading of the track agrees with the `tracked` motion where that
    /// one is `sure`. The world frame is the drone's (z up), not the tracking's.
    pub fn orientations(&self, times: &[f64], fps: f64, tracked: &[M3], sure: &[bool]) -> Option<Vec<M3>> {
        let n = times.len();
        if n < 10 || times.iter().any(|t| !t.is_finite()) {
            return None;
        }
        let clock: Vec<f64> = times
            .iter()
            .map(|t| {
                let k = (t * fps).round().max(0.0) as usize;
                self.clock[k.min(self.clock.len() - 1)]
            })
            .collect();
        // turns of 15 to 40° tracked without interruption: comparing them
        // needs no common world frame, and the tracking had no time to drift
        let mut turns = Vec::new();
        for i in (0..n).step_by((n / 300).max(1)) {
            for j in i + 1..n {
                if !sure[j] {
                    break;
                }
                let a = rot::angle_between(&tracked[i], &tracked[j]).to_degrees();
                if a >= 15.0 {
                    if a <= 40.0 {
                        turns.push((i, j, a));
                    }
                    break;
                }
            }
        }
        if turns.len() < 8 {
            return None;
        }
        let mut best: Option<(f64, Vec<M3>)> = None;
        for s in &self.series {
            for r in READINGS {
                let cams: Vec<M3> = clock.iter().map(|&t| orientation(s.at(t), r)).collect();
                let mut err: Vec<f64> = turns
                    .iter()
                    .map(|&(i, j, a)| {
                        let seen = rot::mul(&tracked[j], &rot::transpose(&tracked[i]));
                        let told = rot::mul(&cams[j], &rot::transpose(&cams[i]));
                        rot::angle_between(&seen, &told).to_degrees() / a
                    })
                    .collect();
                err.sort_by(|a, b| a.total_cmp(b));
                // two turns out of three within the limit below
                let e = err[err.len() * 2 / 3];
                if std::env::var_os("PANOCRAFT_DEBUG").is_some() {
                    eprintln!("télémétrie : {r:?} écart médian {:.3}, aux 2/3 {e:.3} sur {} rotations", err[err.len() / 2], err.len());
                }
                if best.as_ref().map_or(true, |b| e < b.0) {
                    best = Some((e, cams));
                }
            }
        }
        best.filter(|b| b.0 < 0.3).map(|b| b.1)
    }
}

/// The recorded orientations are absolute but coarse (a few degrees), the
/// tracked ones precise from one frame to the next but drifting: follows the
/// tracking, pulled towards the record, and the record alone where the
/// tracking was lost.
pub fn fuse(tracked: &[M3], sure: &[bool], recorded: &[M3], times: &[f64]) -> Vec<M3> {
    const WINDOW: f64 = 1.0;
    let n = tracked.len();
    // tracked · correction = recorded
    let correction: Vec<M3> = (0..n).map(|i| rot::mul(&rot::transpose(&tracked[i]), &recorded[i])).collect();
    (0..n)
        .map(|i| {
            // frames tracked without interruption from this one; `sure[k]`
            // tells about the step from k − 1 to k
            let mut a = i;
            while a > 0 && sure[a] && times[i] - times[a - 1] <= WINDOW {
                a -= 1;
            }
            let mut b = i;
            while b + 1 < n && sure[b + 1] && times[b + 1] - times[i] <= WINDOW {
                b += 1;
            }
            // the same reach on both sides, or a steady drift would bias the mean
            let d = (i - a).min(b - i);
            if d < 3 {
                return recorded[i];
            }
            rot::orthonormalize(&rot::mul(&tracked[i], &rot::mean(&correction[i - d..=i + d])))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn number(n: u32, v: i64) -> Vec<u8> {
        let mut o = Vec::new();
        put(&mut o, (n as u64) << 3);
        put(&mut o, v as u64);
        o
    }

    fn message(n: u32, parts: &[Vec<u8>]) -> Vec<u8> {
        let body = parts.concat();
        let mut o = Vec::new();
        put(&mut o, (n as u64) << 3 | 2);
        put(&mut o, body.len() as u64);
        o.extend(body);
        o
    }

    /// Pitch, roll, yaw (degrees) of a drone going round, leaning, then
    /// looking up.
    fn gimbal(t: f64) -> [f64; 3] {
        [-60.0 + 6.0 * t, 12.0 * (t * 0.7).cos(), 30.0 * t - 170.0]
    }

    /// A track like a DJI Neo's: angles measured ten times a second, the
    /// attitude of the body next to those of the gimbal.
    fn track_of(n: usize, fps: f64) -> Vec<u8> {
        let mut o = message(1, &[number(1, 5)]);
        for k in 0..n {
            let t = k as f64 / fps;
            let sample = (t * 10.0).floor() / 10.0;
            let deg10 = |v: f64| (((v + 180.0).rem_euclid(360.0) - 180.0) * 10.0).round() as i64;
            let [p, r, y] = gimbal(sample);
            let angles = |f: u32, v: [f64; 3]| message(f, &v.iter().enumerate().map(|(i, &x)| number(i as u32 + 1, deg10(x))).collect::<Vec<_>>());
            o.extend(message(
                3,
                &[
                    message(1, &[number(1, k as i64), number(2, 57_000_000 + (t * 1e6) as i64)]),
                    message(4, &[angles(3, [r, 5.0, y + 20.0 * t.sin()])]),
                    message(5, &[message(1, &[number(6, 57_000 + (sample * 1e3).round() as i64)]), angles(2, [p, r, y])]),
                ],
            ));
        }
        o
    }

    #[test]
    fn finds_the_stream() {
        let t = "  Stream #0:0(und): Video: hevc (hvc1 / 0x31637668)\n  Stream #0:12[0x3](und): Data: none (djmd / 0x646D6A64), 28 kb/s\n";
        assert_eq!(djmd_stream(t), Some(12));
        assert_eq!(djmd_stream("  Stream #0:0: Video: h264"), None);
    }

    #[test]
    fn follows_the_gimbal_where_the_pictures_show_nothing() {
        let (n, fps) = (600, 30.0);
        let tele = parse(&track_of(n, fps), fps).expect("no track");
        let times: Vec<f64> = (0..n).map(|k| k as f64 / fps).collect();
        let world = rot::exp([0.2, -0.4, 1.1]);
        for reading in READINGS {
            let truth: Vec<M3> = times.iter().map(|&t| { let g = gimbal(t); orientation([g[0].to_radians(), g[1].to_radians(), g[2].to_radians()], reading) }).collect();
            // tracked in its own world, drifting, lost in the last third
            let sure: Vec<bool> = (0..n).map(|k| k < 400).collect();
            let tracked: Vec<M3> = (0..n).map(|k| rot::mul(&rot::mul(&truth[k.min(400)], &rot::exp([0.0, 0.0, k.min(400) as f64 * 0.0008])), &world)).collect();
            let rec = tele.orientations(&times, fps, &tracked, &sure).expect("track refused");
            let fused = fuse(&tracked, &sure, &rec, &times);
            let worst = (0..n).map(|k| rot::angle_between(&fused[k], &truth[k]).to_degrees()).fold(0.0, f64::max);
            // the last sample is a tenth of a second old: 3° at this speed
            assert!(worst < 4.0, "{reading:?}: {worst:.1}°");
        }
    }

    #[test]
    fn a_track_that_disagrees_is_ignored() {
        let (n, fps) = (300, 30.0);
        let tele = parse(&track_of(n, fps), fps).unwrap();
        let times: Vec<f64> = (0..n).map(|k| k as f64 / fps).collect();
        // the pictures turn the other way
        let tracked: Vec<M3> = times.iter().map(|t| rot::from_hugin(-40.0 * t, 0.0, 0.0)).collect();
        assert!(tele.orientations(&times, fps, &tracked, &vec![true; n]).is_none());
    }

    #[test]
    fn garbage_is_not_a_track() {
        assert!(parse(&[0xff; 64], 30.0).is_none());
        assert!(parse(&track_of(40, 30.0)[..700], 30.0).is_none());
    }
}
