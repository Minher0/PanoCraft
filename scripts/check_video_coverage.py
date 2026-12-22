#!/usr/bin/env python3
"""Stitches the irregular test videos (make_test_data.py --hard) and checks that
the panorama covers what the camera saw, with no frame left out.

    python3 scripts/check_video_coverage.py testdata out [path/to/panocraft-cli]

ONLY="rows jerky": those videos only.
"""
import json
import os
import re
import subprocess
import sys

data, out = sys.argv[1], sys.argv[2]
cli = sys.argv[3] if len(sys.argv) > 3 else os.path.join("target", "release", "panocraft-cli")
expected = json.load(open(os.path.join(data, "video", "hard.json")))
os.makedirs(out, exist_ok=True)
if os.environ.get("ONLY"):
    expected = {name: expected[name] for name in os.environ["ONLY"].split()}
failures = []


def sky_on_top(path):
    from PIL import Image
    im = Image.open(path).convert("RGB").resize((200, 100))
    px = im.load()
    def blueness(rows):
        v = [px[x, y][2] - px[x, y][0] for y in rows for x in range(200)]
        return sum(v) / len(v)
    top, bottom = blueness(range(5, 20)), blueness(range(80, 95))
    print(f"    ciel en haut : bleu−rouge {top:.0f} (haut) contre {bottom:.0f} (bas)", flush=True)
    return top > bottom + 20

for name, exp in expected.items():
    video = os.path.join(data, "video", f"{name}.mp4")
    r = subprocess.run([cli, "stitch", video, "-o", os.path.join(out, f"{name}.jpg"), "--crop", "all", "--scale", "0.3"], capture_output=True, text=True)
    log = r.stdout + r.stderr
    m = re.search(r"aligné : projection \d+ · (\d+)°×(\d+)°", log)
    un = re.search(r"non reliées : \[([^\]]*)\]", log)
    if r.returncode != 0 or not m:
        failures.append(f"{name}: échec\n{log[-2000:]}")
        continue
    hfov, vfov = int(m.group(1)), int(m.group(2))
    lost = un.group(1).strip() if un else "?"
    if exp.get("sphere"):
        # the whole sphere, the right way up (blue sky at the top, brown ground at the bottom)
        ok = hfov >= 359 and vfov >= 0.93 * exp["vfov"] and lost == "" and "sphère=true" in log and sky_on_top(os.path.join(out, f"{name}.jpg"))
    else:
        # everything seen must be there (frames tilted up/down legitimately cover a bit more)
        ok = 0.93 * exp["hfov"] <= hfov <= 1.2 * exp["hfov"] and lost == ""
    print(f"{'OK ' if ok else 'KO '} {name:8} {hfov}°×{vfov}° couverts (attendu ~{exp['hfov']}°×{exp['vfov']}°), images perdues : [{lost}]", flush=True)
    if not ok:
        failures.append(name)
if failures:
    print("\n".join(failures))
    sys.exit(1)
