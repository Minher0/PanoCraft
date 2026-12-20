#!/usr/bin/env python3
"""Sets PanoCraft's version everywhere it appears.

    python3 scripts/bump-version.py 0.1.2      # explicit version
    python3 scripts/bump-version.py patch      # 0.1.1 -> 0.1.2 (also: minor, major)

Then commit and push to main: the CI builds the installer and publishes the
release v<version> by itself.
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONF = ROOT / "src-tauri" / "tauri.conf.json"


def main(arg):
    current = json.loads(CONF.read_text(encoding="utf-8"))["version"]
    if arg in ("patch", "minor", "major"):
        ma, mi, pa = (int(x) for x in current.split("."))
        new = {"patch": f"{ma}.{mi}.{pa + 1}", "minor": f"{ma}.{mi + 1}.0", "major": f"{ma + 1}.0.0"}[arg]
    elif re.fullmatch(r"\d+\.\d+\.\d+", arg):
        new = arg
    else:
        sys.exit("version attendue : X.Y.Z, patch, minor ou major")
    edits = [
        (CONF, r'("version":\s*")[^"]+(")'),
        (ROOT / "ui" / "package.json", r'("version":\s*")[^"]+(")'),
        (ROOT / "Cargo.toml", r'(\[workspace\.package\]\s*\nversion = ")[^"]+(")'),
    ]
    for path, pattern in edits:
        text = path.read_text(encoding="utf-8")
        text, n = re.subn(pattern, lambda m: m.group(1) + new + m.group(2), text, count=1)
        if n != 1:
            sys.exit(f"version introuvable dans {path}")
        path.write_text(text, encoding="utf-8")
    print(f"{current} -> {new}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "patch")
