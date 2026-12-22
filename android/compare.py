#!/usr/bin/env python3
"""How far two panoramas are from each other: size, place, pixels.

    android/compare.py reference.jpg other.jpg [difference.png]

The place is measured on a grid of patches (phase correlation), so that a slight
shift is not taken for a different picture.
"""
import sys

import numpy as np
from PIL import Image

Image.MAX_IMAGE_PIXELS = None


def shift(a, b):
    """Sub-pixel offset of `b` in `a`, and how clear it is."""
    w = np.outer(np.hanning(a.shape[0]), np.hanning(a.shape[1]))
    f = np.fft.rfft2((a - a.mean()) * w) * np.conj(np.fft.rfft2((b - b.mean()) * w))
    c = np.fft.irfft2(f / (np.abs(f) + 1e-6), a.shape)
    y, x = np.unravel_index(c.argmax(), c.shape)

    def fine(m, l, r):
        d = l - 2 * m + r
        return 0 if d == 0 else 0.5 * (l - r) / d

    dy = y + fine(c[y, x], c[y - 1, x], c[(y + 1) % c.shape[0], x])
    dx = x + fine(c[y, x], c[y, x - 1], c[y, (x + 1) % c.shape[1]])
    return (dx + a.shape[1] / 2) % a.shape[1] - a.shape[1] / 2, (dy + a.shape[0] / 2) % a.shape[0] - a.shape[0] / 2, c.max()


def main(ref, other, out=None):
    a, b = (Image.open(p).convert("RGB") for p in (ref, other))
    print(f"tailles : {a.size[0]} × {a.size[1]} et {b.size[0]} × {b.size[1]}")
    w, h = min(a.size[0], b.size[0]), min(a.size[1], b.size[1])
    a, b = (np.asarray(i).astype(np.float32)[:h, :w] for i in (a, b))
    ga, gb = a.mean(2), b.mean(2)
    n = 192
    found = [shift(ga[y : y + n, x : x + n], gb[y : y + n, x : x + n]) for y in range(0, h - n + 1, n) for x in range(0, w - n + 1, n)]
    found = np.array([f for f in found if f[2] > 0.05])
    d = np.hypot(found[:, 0], found[:, 1])
    print(f"décalage sur {len(d)} zones : médian {np.median(d):.2f} px, 95 % sous {np.percentile(d, 95):.2f} px, au plus {d.max():.2f} px")
    e = np.abs(a - b)
    print(f"pixels : écart moyen {e.mean():.2f} sur 255, {100 * (e.max(2) > 16).mean():.2f} % diffèrent de plus de 16")
    if out:
        Image.fromarray(np.clip(e * 4, 0, 255).astype(np.uint8)).save(out)


if __name__ == "__main__":
    main(*sys.argv[1:])
