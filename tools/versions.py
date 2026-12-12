#!/usr/bin/env python3
"""Single source of truth for the release version of all platforms.

The version lives in CMakeLists.txt ("VERSION x.y.z"); the Android build already
reads it from there. The other places that repeat it are listed below.

  python tools/versions.py check            fail if any place disagrees (used in CI)
  python tools/versions.py set 2.10.6       update every place at once
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (file, regex with exactly one capture group holding the version)
PLACES = [
    ("CMakeLists.txt", r"VERSION\s+(\d+\.\d+\.\d+)"),
    ("linux/packaging/PKGBUILD", r"^pkgver=(\d+\.\d+\.\d+)$"),
    ("linux/ulb-linux/src/window.rs", r'UserScriptStore::new\(.*?,\s*"(\d+\.\d+\.\d+)"\)'),
    ("README.md", r"下载-v(\d+\.\d+\.\d+)-blue"),
    ("README.md", r"UltraLightBrowser-v(\d+\.\d+\.\d+)-Windows-x64\.exe"),
]


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


def found():
    out = []
    for rel, pattern in PLACES:
        m = re.search(pattern, read(rel), re.M)
        out.append((rel, m.group(1) if m else None))
    return out


def check():
    base = found()[0][1]
    bad = [(rel, v) for rel, v in found() if v != base]
    for rel, v in found():
        print(f"{'OK ' if v == base else 'BAD'} {rel}: {v}")
    if bad:
        print(f"\nExpected {base} everywhere (CMakeLists.txt). Run: python tools/versions.py set {base}")
        return 1
    return 0


def set_version(new):
    if not re.fullmatch(r"\d+\.\d+\.\d+", new):
        sys.exit("version must look like 2.10.6")
    for rel, pattern in PLACES:
        path = ROOT / rel
        text = path.read_text(encoding="utf-8")
        m = re.search(pattern, text, re.M)
        if not m:
            sys.exit(f"pattern not found in {rel}: {pattern}")
        text = text[: m.start(1)] + new + text[m.end(1):]
        path.write_text(text, encoding="utf-8", newline="")
        print(f"updated {rel}")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "check":
        sys.exit(check())
    if len(sys.argv) == 3 and sys.argv[1] == "set":
        set_version(sys.argv[2])
        sys.exit(check())
    sys.exit(__doc__)
