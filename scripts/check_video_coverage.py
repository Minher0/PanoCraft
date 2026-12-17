#!/usr/bin/env python3
"""Stitches the irregular test videos (make_test_data.py --hard) and checks that
the panorama covers what the camera saw, with no frame left out.

    python3 scripts/check_video_coverage.py testdata out [path/to/panocraft-cli]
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
failures = []
for name, exp in expected.items():
    video = os.path.join(data, "video", f"{name}.mp4")
    r = subprocess.run([cli, "stitch", video, "-o", os.path.join(out, f"{name}.jpg"), "--crop", "all", "--scale", "0.3"], capture_output=True, text=True)
    log = r.stdout + r.stderr
    m = re.search(r"aligné : projection \d+ · (\d+)°×(\d+)°", log)
    un = re.search(r"non reliées : \[([^\]]*)\]", log)
    if r.returncode != 0 or not m:
        failures.append(f"{name}: échec\n{log[-2000:]}")
        continue
    hfov = int(m.group(1))
    lost = un.group(1).strip() if un else "?"
    # everything seen must be there (frames tilted up/down legitimately cover a bit more)
    ok = 0.93 * exp["hfov"] <= hfov <= 1.2 * exp["hfov"] and lost == ""
    print(f"{'OK ' if ok else 'KO '} {name:8} {hfov}° couverts (attendu ~{exp['hfov']}°), images perdues : [{lost}]")
    if not ok:
        failures.append(name)
if failures:
    print("\n".join(failures))
    sys.exit(1)
