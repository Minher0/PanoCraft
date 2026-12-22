#!/usr/bin/env python3
"""Fails unless a panorama is a whole sphere, the right way up.

    scripts/check_sphere.py out/sphere.jpg

For the synthetic scene of make_test_data.py: blue sky above, brown ground
below, nothing empty. (That the file exists says nothing of what it shows.)
"""
import sys

import numpy as np
from PIL import Image

img = Image.open(sys.argv[1]).convert("RGB")
w, h = img.size
a = np.asarray(img.resize((360, 180), Image.BOX)).astype(float)
empty = (a.max(2) < 8).mean()
sky, ground = a[20:50].reshape(-1, 3), a[120:170].reshape(-1, 3)
blue = (sky[:, 2] > sky[:, 0] + 30).mean()
brown = (ground[:, 0] >= ground[:, 2]).mean()
print(f"{w}×{h}, {100 * empty:.1f} % vide, ciel bleu en haut {100 * blue:.0f} %, sol en bas {100 * brown:.0f} %")
if abs(w / h - 2) > 0.02 or empty > 0.02 or blue < 0.9 or brown < 0.8:
    sys.exit("la sphère est incomplète ou mal assemblée")
