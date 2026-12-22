#!/usr/bin/env python3
"""Sets PanoCraft's version everywhere it appears.

    python3 scripts/bump-version.py 0.1.2      # explicit version
    python3 scripts/bump-version.py patch      # 0.1.1 -> 0.1.2 (also: minor, major)

What changes must already be written in CHANGELOG.md, under « Non publié »: it
gets the version's number and date here, and becomes the notes of the release.

Then commit and push to main: the CI builds the installer and publishes the
release v<version> by itself.
"""
import datetime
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
    log = ROOT / "CHANGELOG.md"
    changes = log.read_text(encoding="utf-8")
    if f"## [{new}]" not in changes:
        pending = re.search(r"^## \[Non publié\]\n(.*?)(?=^## \[|\Z)", changes, flags=re.M | re.S)
        if not pending or not pending.group(1).strip():
            sys.exit("CHANGELOG.md : écrivez d'abord les changements sous « Non publié »")
        heading = f"## [Non publié]\n\n## [{new}] - {datetime.date.today():%Y-%m-%d}\n"
        changes = changes[: pending.start()] + heading + changes[pending.start(1) :]
        log.write_text(changes, encoding="utf-8")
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
