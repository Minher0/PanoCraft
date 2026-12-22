#!/usr/bin/env python3
"""HEIC photos for the Android test, and what the application made of them.

    heic_test.py make <photos> <out>       the same photos in HEIC, as phones write them
    heic_test.py check <photos> <jpegs>    same picture, same lens, no colour profile

The first is in Display P3 (recent phones), the second was taken with the
phone on its side (stored lying, with an orientation).
"""
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image

P3 = np.array([[0.51512, 0.29198, 0.15710], [0.24120, 0.69225, 0.06657], [-0.00105, 0.04189, 0.78407]])
SRGB = np.array([[0.43607, 0.38515, 0.14307], [0.22249, 0.71687, 0.06061], [0.01392, 0.09708, 0.71410]])


def profile(matrix, name):
    """A small ICC profile: these primaries (D50), the curve of sRGB."""
    fixed = lambda v: struct.pack(">i", round(v * 65536))
    xyz = lambda v: b"XYZ \0\0\0\0" + b"".join(fixed(x) for x in v)
    curve = b"para\0\0\0\0\0\3\0\0" + b"".join(fixed(v) for v in (2.4, 1 / 1.055, 0.055 / 1.055, 1 / 12.92, 0.04045))
    text = lambda s: b"mluc\0\0\0\0" + struct.pack(">II", 1, 12) + b"enUS" + struct.pack(">II", 2 * len(s), 28) + s.encode("utf-16be")
    tags = {b"desc": text(name), b"cprt": text("none"), b"wtpt": xyz((0.9642, 1, 0.8249)), b"rXYZ": xyz(matrix[:, 0]), b"gXYZ": xyz(matrix[:, 1]),
            b"bXYZ": xyz(matrix[:, 2]), b"rTRC": curve, b"gTRC": curve, b"bTRC": curve}
    table, data, at = b"", b"", 128 + 4 + 12 * len(tags)
    for key, value in tags.items():
        value += b"\0" * (-len(value) % 4)
        table += key + struct.pack(">II", at + len(data), len(value))
        data += value
    size = at + len(data)
    head = struct.pack(">I4sI4s4s4s12s4s4sIIIQI", size, b"none", 0x04300000, b"mntr", b"RGB ", b"XYZ ", b"\x07\xea\0\1\0\1" + b"\0" * 6, b"acsp", b"\0" * 4, 0, 0, 0, 0, 0)
    head += fixed(0.9642) + fixed(1) + fixed(0.8249)
    return head.ljust(128, b"\0") + struct.pack(">I", len(tags)) + table + data


def to_p3(img):
    a = np.asarray(img, float) / 255
    a = np.where(a <= 0.04045, a / 12.92, ((a + 0.055) / 1.055) ** 2.4)
    a = np.clip(a @ (np.linalg.inv(P3) @ SRGB).T, 0, 1)
    a = np.where(a <= 0.0031308, a * 12.92, 1.055 * a ** (1 / 2.4) - 0.055)
    return Image.fromarray((a * 255).round().astype(np.uint8))


def make(photos, out):
    import pillow_heif

    pillow_heif.register_heif_opener()
    out.mkdir(parents=True, exist_ok=True)
    for k, p in enumerate(sorted(photos.glob("*.jpg"))):
        img = Image.open(p)
        exif, more = img.getexif(), {}
        img = img.convert("RGB")
        if k == 0:
            img, more = to_p3(img), {"icc_profile": profile(P3, "Display P3")}
        if k == 1:
            exif[0x0112] = 6
            img = img.transpose(Image.Transpose.ROTATE_90)
        img.save(out / f"{p.stem}.heic", quality=92, exif=exif.tobytes(), **more)


def check(photos, jpegs):
    wrong = 0
    wanted = sorted(photos.glob("*.jpg"))
    for p in wanted:
        q = jpegs / p.name
        if not q.is_file():
            print("ECHEC", p.name, "absente")
            wrong += 1
            continue
        a, b = Image.open(p), Image.open(q)
        small = lambda i: np.asarray(i.convert("RGB").resize((160, 120), Image.BOX), float)
        off = np.abs(small(a) - small(b)).mean() if a.size == b.size else 999
        lens = [i.getexif().get_ifd(0x8769).get(0xA405) for i in (a, b)]
        turned, icc = b.getexif().get(0x0112, 1), b.info.get("icc_profile")
        ok = off < 2.5 and lens[0] and lens[0] == lens[1] and turned in (0, 1) and (not icc or b"sRGB" in icc.replace(b"\0", b""))
        print("ok   " if ok else "ECHEC", p.name, b.size, f"ecart {off:.2f}", "focale", lens, "orientation", turned, "profil", len(icc or b""))
        wrong += not ok
    return wrong


if __name__ == "__main__":
    what, a, b = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    sys.exit(make(a, b) or 0 if what == "make" else min(check(a, b), 1))
