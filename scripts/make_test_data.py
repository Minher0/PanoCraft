#!/usr/bin/env python3
"""Generate synthetic test data for PanoCraft.

Renders a procedural 360° scene (sky, city skyline, ground) and produces:
  * <out>/photos/IMG_XXXX.jpg  – overlapping hand-held style shots with EXIF focal length
  * <out>/video/pan.mp4         – a horizontal camera pan (needs ffmpeg on PATH)

Only needs numpy + Pillow. Deterministic (fixed seed).

    python scripts/make_test_data.py testdata
    python scripts/make_test_data.py testdata --hard   # irregular video sweeps only
"""
import json
import math
import os
import shutil
import subprocess
import sys

import numpy as np
from PIL import Image, ImageDraw

RNG = np.random.default_rng(42)
EQ_W, EQ_H = 6000, 3000


def fractal_noise(h, w, octaves=6, seed=0):
    rng = np.random.default_rng(seed)
    out = np.zeros((h, w), np.float32)
    amp, total = 1.0, 0.0
    for o in range(octaves):
        gh, gw = max(2, h >> (octaves - o)), max(2, w >> (octaves - o))
        grid = rng.random((gh, gw)).astype(np.float32)
        img = Image.fromarray((grid * 255).astype(np.uint8)).resize((w, h), Image.BICUBIC)
        out += amp * (np.asarray(img, np.float32) / 255.0)
        total += amp
        amp *= 0.55
    return out / total


def make_scene():
    h, w = EQ_H, EQ_W
    y = np.linspace(0, 1, h, dtype=np.float32)[:, None]
    # sky: gradient + soft clouds
    sky = np.stack([0.35 + 0.35 * y, 0.55 + 0.3 * y, 0.95 - 0.1 * y], -1) * np.ones((h, w, 1), np.float32)
    clouds = np.clip((fractal_noise(h, w, 6, 1) - 0.5) * 3.0, 0, 1)[..., None]
    sky = sky * (1 - clouds * 0.8) + clouds * 0.8
    img = Image.fromarray((np.clip(sky, 0, 1) * 255).astype(np.uint8))
    d = ImageDraw.Draw(img)
    horizon = h // 2
    # skyline: buildings with windows
    x = 0
    while x < w:
        bw = int(RNG.integers(60, 220))
        bh = int(RNG.integers(150, 700))
        col = tuple(int(c) for c in RNG.integers(40, 200, 3))
        d.rectangle([x, horizon - bh, x + bw, horizon], fill=col)
        for wy in range(horizon - bh + 15, horizon - 20, 28):
            for wx in range(x + 10, x + bw - 15, 22):
                if RNG.random() < 0.7:
                    wc = (230, 220, 150) if RNG.random() < 0.4 else tuple(int(c * 0.5) for c in col)
                    d.rectangle([wx, wy, wx + 11, wy + 15], fill=wc)
        if RNG.random() < 0.3:  # antenna / roof details
            d.line([x + bw // 2, horizon - bh, x + bw // 2, horizon - bh - 60], fill=(30, 30, 30), width=4)
        x += bw + int(RNG.integers(0, 40))
    # ground: textured pavement with tiles and random marks
    ground = fractal_noise(h - horizon, w, 7, 2)
    g = np.stack([0.35 + 0.3 * ground, 0.33 + 0.25 * ground, 0.28 + 0.2 * ground], -1)
    arr = np.asarray(img).astype(np.float32) / 255
    arr[horizon:] = g
    img = Image.fromarray((arr * 255).astype(np.uint8))
    d = ImageDraw.Draw(img)
    for _ in range(900):
        cx, cy = int(RNG.integers(0, w)), int(RNG.integers(horizon + 20, h))
        r = int(RNG.integers(5, 40))
        col = tuple(int(c) for c in RNG.integers(0, 255, 3))
        if RNG.random() < 0.5:
            d.ellipse([cx - r, cy - r // 2, cx + r, cy + r // 2], fill=col)
        else:
            d.rectangle([cx - r, cy - r // 3, cx + r, cy + r // 3], outline=col, width=3)
    # trees in front of buildings
    for _ in range(120):
        cx = int(RNG.integers(0, w))
        r = int(RNG.integers(25, 70))
        d.rectangle([cx - 5, horizon - r, cx + 5, horizon + 10], fill=(70, 45, 20))
        d.ellipse([cx - r, horizon - 2 * r - r // 2, cx + r, horizon - r // 2], fill=(int(RNG.integers(20, 70)), int(RNG.integers(90, 160)), 30))
    return np.asarray(img).astype(np.float32)


def rot(yaw, pitch, roll):
    y, p, r = map(math.radians, (yaw, pitch, roll))
    ry = np.array([[math.cos(y), 0, math.sin(y)], [0, 1, 0], [-math.sin(y), 0, math.cos(y)]])
    rp = np.array([[1, 0, 0], [0, math.cos(p), -math.sin(p)], [0, math.sin(p), math.cos(p)]])
    rr = np.array([[math.cos(r), -math.sin(r), 0], [math.sin(r), math.cos(r), 0], [0, 0, 1]])
    return ry @ rp @ rr


def render_view(scene, yaw, pitch, roll, hfov, w, h):
    f = (w / 2) / math.tan(math.radians(hfov) / 2)
    xs = np.arange(w, dtype=np.float32) - (w - 1) / 2
    ys = np.arange(h, dtype=np.float32) - (h - 1) / 2
    X, Y = np.meshgrid(xs, ys)
    dirs = np.stack([X, -Y, np.full_like(X, f)], -1)
    dirs = dirs @ rot(yaw, pitch, roll).T.astype(np.float32)
    lon = np.arctan2(dirs[..., 0], dirs[..., 2])
    lat = np.arctan2(dirs[..., 1], np.hypot(dirs[..., 0], dirs[..., 2]))
    u = (lon / (2 * math.pi) + 0.5) * EQ_W
    v = (0.5 - lat / math.pi) * EQ_H
    u0 = np.floor(u).astype(np.int64)
    v0 = np.clip(np.floor(v).astype(np.int64), 0, EQ_H - 2)
    fu, fv = (u - u0)[..., None], np.clip(v - v0, 0, 1)[..., None]
    u0 %= EQ_W
    u1 = (u0 + 1) % EQ_W
    c = (scene[v0, u0] * (1 - fu) + scene[v0, u1] * fu) * (1 - fv) + (scene[v0 + 1, u0] * (1 - fu) + scene[v0 + 1, u1] * fu) * fv
    # light vignetting + noise to look like a real camera
    r2 = (X ** 2 + Y ** 2) / ((w / 2) ** 2 + (h / 2) ** 2)
    c = c * (1 - 0.15 * r2)[..., None] + RNG.normal(0, 2.0, c.shape)
    return np.clip(c, 0, 255).astype(np.uint8)


def video_codec_args():
    """libx264 when available, else ffmpeg's native MPEG-4 encoder (LGPL builds)."""
    enc = subprocess.run(["ffmpeg", "-hide_banner", "-encoders"], capture_output=True, text=True).stdout
    if "libx264" in enc:
        return ["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20"]
    return ["-c:v", "mpeg4", "-pix_fmt", "yuv420p", "-q:v", "3"]


def exif_for(hfov, w):
    f35 = 18.0 / math.tan(math.radians(hfov) / 2)  # 36mm wide full frame
    exif = Image.Exif()
    exif[0x010F] = "PanoCraft"
    exif[0x0110] = "Synthetic Camera"
    ifd = exif.get_ifd(0x8769)
    ifd[0x920A] = round(f35 / 6.0, 2)  # FocalLength (crop factor 6, like a phone)
    ifd[0xA405] = int(round(f35))  # FocalLengthIn35mmFilm
    ifd[0x829A] = (1, 250)  # ExposureTime
    ifd[0x829D] = 2.0  # FNumber
    return exif


# Hand-held sweeps that are NOT regular: (time s, yaw°, pitch°) keyframes, linear in between.
HARD_VIDEOS = {
    # right, pause, back left, fast right, slow right
    "zigzag": [(0, 0, 0), (3, 120, 2), (4, 120, 2), (6, 60, -2), (7, 140, 1), (10, 200, 0)],
    # start in the middle, go right, then all the way left past the start
    "reverse": [(0, 0, 0), (3, 100, 3), (3.5, 100, 3), (8.5, -100, -2), (9, -100, -2)],
    # serpentine: horizon row to the right, tilt up, row back to the left, tilt down
    "rows": [(0, -90, 0), (5, 90, 0), (6, 90, 35), (11, -90, 35), (12.5, -90, -30), (14, 0, -30)],
    # irregular speed with a whip pan (motion blur) and a pause
    "jerky": [(0, 0, 0), (2, 40, 1), (2.5, 130, -1), (4.5, 180, 2), (5.5, 180, 2), (7, 230, 0)],
    # drone: camera straight down, spinning while it tilts up to the sky
    "drone": [(0, 0, -88), (5, 330, -50), (9, 570, -12), (13, 840, 28), (17, 1080, 80)],
}
# frame size and horizontal field of view (default: 960×540, 65°)
HARD_LENS = {"drone": (800, 600, 95.0)}
# the whole sphere is expected
HARD_SPHERE = {"drone"}


def keyframe(kf, t):
    for (t0, y0, p0), (t1, y1, p1) in zip(kf, kf[1:]):
        if t <= t1:
            u = 0.0 if t1 == t0 else (t - t0) / (t1 - t0)
            return y0 + (y1 - y0) * u, p0 + (p1 - p0) * u
    return kf[-1][1], kf[-1][2]


def make_hard_videos(scene, out):
    """Irregular sweeps + the angular extent they cover (hard.json)."""
    os.makedirs(os.path.join(out, "video"), exist_ok=True)
    fps = 30
    expected = {}
    for name, kf in HARD_VIDEOS.items():
        vw, vh, vfov = HARD_LENS.get(name, (960, 540, 65.0))
        v_vfov = math.degrees(2 * math.atan(math.tan(math.radians(vfov) / 2) * vh / vw))
        n = int(kf[-1][0] * fps)
        cmd = ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{vw}x{vh}", "-r", str(fps), "-i", "-",
               *video_codec_args(), os.path.join(out, "video", f"{name}.mp4")]
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)
        yaws, pitches = [], []
        for k in range(n):
            t = k / fps
            y, p = keyframe(kf, t)
            y2, p2 = keyframe(kf, t + 0.5 / fps)
            r = (5.0 if name in HARD_SPHERE else 0.8) * math.sin(k / 11.0)
            if abs(y2 - y) > 1.5 and name not in HARD_SPHERE:  # fast: motion blur over the shutter time
                img = np.mean([render_view(scene, y + (y2 - y) * s, p + (p2 - p) * s, r, vfov, vw, vh).astype(np.float32) for s in (0, 0.5, 1)], axis=0).astype(np.uint8)
            else:
                img = render_view(scene, y, p + 1.2 * math.sin(k / 7.0), r, vfov, vw, vh)
            yaws.append(y)
            pitches.append(p)
            proc.stdin.write(img.tobytes())
        proc.stdin.close()
        proc.wait()
        expected[name] = {
            "hfov": round(min(360.0, max(yaws) - min(yaws) + vfov), 1),
            "vfov": round(min(180.0, max(pitches) - min(pitches) + v_vfov), 1),
            "sphere": name in HARD_SPHERE,
        }
        print(f"   video/{name}.mp4  ~{expected[name]['hfov']}° × {expected[name]['vfov']}°")
    with open(os.path.join(out, "video", "hard.json"), "w") as f:
        json.dump(expected, f, indent=1)


def main(out, hard=False):
    print("rendering scene…")
    scene = make_scene()
    if hard:
        make_hard_videos(scene, out)
        return
    os.makedirs(os.path.join(out, "photos"), exist_ok=True)
    Image.fromarray(scene.astype(np.uint8)).resize((1500, 750)).save(os.path.join(out, "scene_preview.jpg"), quality=85)
    hfov, w, h = 60.0, 1600, 1200
    shots = [(-75, 2, 1.0), (-45, -1, -0.5), (-15, 3, 0.8), (15, 0, -1.2), (45, -2, 0.3), (75, 1, -0.7)]
    for i, (yaw, pitch, roll) in enumerate(shots):
        img = render_view(scene, yaw, pitch, roll, hfov, w, h)
        p = os.path.join(out, "photos", f"IMG_{1001 + i}.jpg")
        Image.fromarray(img).save(p, quality=92, exif=exif_for(hfov, w))
        print("  ", p)
    # full 360x180 sphere: 3 rows + zenith + nadir, wide-angle lens
    os.makedirs(os.path.join(out, "sphere"), exist_ok=True)
    sfov, sw, sh = 90.0, 1200, 900
    sphere_shots = [(y, 0, 0) for y in range(0, 360, 45)]
    sphere_shots += [(y + 30, 50, 0) for y in range(0, 360, 60)]
    sphere_shots += [(y + 30, -50, 0) for y in range(0, 360, 60)]
    sphere_shots += [(0, 89, 0), (0, -89, 0)]
    for i, (yaw, pitch, roll) in enumerate(sphere_shots):
        j = RNG.normal(0, 1.5, 3)  # hand-held jitter
        img = render_view(scene, yaw + j[0], pitch + j[1], roll + j[2], sfov, sw, sh)
        p = os.path.join(out, "sphere", f"SPH_{1001 + i}.jpg")
        Image.fromarray(img).save(p, quality=92, exif=exif_for(sfov, sw))
    print(f"   sphere/ ({len(sphere_shots)} shots)")
    if shutil.which("ffmpeg"):
        os.makedirs(os.path.join(out, "video"), exist_ok=True)
        # full 360° loop, phone held in landscape, slowly drifting up and down
        vw, vh, vfov, fps, secs = 1280, 720, 70.0, 30, 10
        n = fps * secs
        cmd = ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{vw}x{vh}", "-r", str(fps), "-i", "-",
               *video_codec_args(), os.path.join(out, "video", "loop360.mp4")]
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)
        for k in range(n):
            t = k / (n - 1)
            yaw = -10 + 390 * t
            pitch = 6 * math.sin(2 * math.pi * t) + 1.5 * math.sin(k / 7.0)
            roll = 0.8 * math.sin(k / 11.0)
            proc.stdin.write(render_view(scene, yaw, pitch, roll, vfov, vw, vh).tobytes())
        proc.stdin.close()
        proc.wait()
        print("   video/loop360.mp4")
        vw, vh, vfov, fps, secs = 1280, 720, 65.0, 30, 6
        n = fps * secs
        cmd = ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{vw}x{vh}", "-r", str(fps), "-i", "-",
               *video_codec_args(), os.path.join(out, "video", "pan.mp4")]
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)
        for k in range(n):
            t = k / (n - 1)
            # ease in/out pan with a little hand-held wobble
            yaw = -100 + 200 * (0.5 - 0.5 * math.cos(math.pi * t))
            pitch = 2 * math.sin(k / 9.0)
            roll = 0.8 * math.sin(k / 13.0)
            proc.stdin.write(render_view(scene, yaw, pitch, roll, vfov, vw, vh).tobytes())
        proc.stdin.close()
        proc.wait()
        print("   video/pan.mp4")
    else:
        print("ffmpeg not found: skipping video")


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    main(args[0] if args else "testdata", hard="--hard" in sys.argv)
