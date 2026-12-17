#!/usr/bin/env python3
"""Generate synthetic test data for PanoCraft.

Renders a procedural 360° scene (sky, city skyline, ground) and produces:
  * <out>/photos/IMG_XXXX.jpg  – overlapping hand-held style shots with EXIF focal length
  * <out>/video/pan.mp4         – a horizontal camera pan (needs ffmpeg on PATH)

Only needs numpy + Pillow. Deterministic (fixed seed).

    python scripts/make_test_data.py testdata
"""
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


def main(out):
    print("rendering scene…")
    scene = make_scene()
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
    main(sys.argv[1] if len(sys.argv) > 1 else "testdata")
