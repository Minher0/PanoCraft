#!/usr/bin/env python3
"""Prints the notes of a release: its section of CHANGELOG.md, then how to install.

    python3 scripts/release_notes.py 0.4.0 > notes.md

Fails when the version has no section, or an empty one: nothing is published
without saying what changes. A small check of the whole file comes with it.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO = "https://github.com/Minher0/PanoCraft"
INSTALL = """## Installation

PanoCraft est déjà installé ? À partir de la version 0.5.0, il propose lui-même la mise à jour.

**Windows 10 ou 11 (64 bits)** : téléchargez `PanoCraft_*_x64-setup.exe` ci-dessous. Aucun droit administrateur n'est requis. L'installateur n'est pas signé : si Windows SmartScreen s'affiche, choisissez « Informations complémentaires », puis « Exécuter quand même ».

**Android 10 ou plus récent (64 bits)** : téléchargez `PanoCraft_*_android.apk` sur le téléphone, ouvrez-le et autorisez l'installation.
"""


def sections(text):
    """{version: notes}, newest first."""
    parts = re.split(r"^## \[(\d+\.\d+\.\d+)\] - \d{4}-\d\d-\d\d\n", text, flags=re.M)
    return dict(zip(parts[1::2], (p.strip() for p in parts[2::2])))


def notes(version):
    all_ = sections((ROOT / "CHANGELOG.md").read_text(encoding="utf-8"))
    if not all_.get(version):
        sys.exit(f"CHANGELOG.md : aucune note pour la version {version}")
    versions = list(all_)
    older = versions[versions.index(version) + 1 :]
    link = f"{REPO}/compare/v{older[0]}...v{version}" if older else f"{REPO}/commits/v{version}"
    return f"{all_[version]}\n\n{INSTALL}\n**Tous les commits** : {link}\n"


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    sys.stdout.reconfigure(encoding="utf-8")
    print(notes(sys.argv[1].removeprefix("v")), end="")
