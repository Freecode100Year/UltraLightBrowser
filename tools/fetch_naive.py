#!/usr/bin/env python3
"""Fetch the official NaiveProxy client for one platform, pinned by SHA-256.

The helper (warp/naive.go) runs it as a child process for NaiveProxy lines.
It is the unmodified upstream build (BSD-3-Clause, github.com/klzgrad/naiveproxy);
the licence is written next to the program as naive-LICENSE.txt.

    python tools/fetch_naive.py win-x64 warp/bin/naive.exe
    python tools/fetch_naive.py linux-x64 out/naive
    python tools/fetch_naive.py android-arm64-v8a android/app/src/main/jniLibs/arm64-v8a/libnaive.so

A copy already in tools/.naive-cache (or $NAIVE_CACHE) is used when its hash matches.
"""
import hashlib
import io
import lzma
import os
import sys
import tarfile
import urllib.request
import zipfile

VERSION = "v154.0.8037.49-5"
BASE = f"https://github.com/klzgrad/naiveproxy/releases/download/{VERSION}/"

# asset, sha256 (from the release's own digests), member to take out
TARGETS = {
    "win-x64": (f"naiveproxy-{VERSION}-win-x64.zip",
                "36d14c117ed052c8d04d10a30db083423ad4e423c012c2ef2ca7286ec06afbbc", "naive.exe"),
    "linux-x64": (f"naiveproxy-{VERSION}-linux-x64.tar.xz",
                  "80214dfea1767f6ecf63a3a79dc9f48b203460f51abc609357fff48dd5844c7d", "naive"),
    "android-arm64-v8a": (f"naiveproxy-plugin-{VERSION}-arm64-v8a.apk",
                          "3a532e6894d87c1fca5c527d3598892627829c76cb5b75ed831555f384841bd0", "lib/arm64-v8a/libnaive.so"),
    "android-armeabi-v7a": (f"naiveproxy-plugin-{VERSION}-armeabi-v7a.apk",
                            "9acbf08afea2d35aad492d5312444b6aecd5fafa41f29d794d4821549f330da5", "lib/armeabi-v7a/libnaive.so"),
    "android-x86_64": (f"naiveproxy-plugin-{VERSION}-x86_64.apk",
                       "af3e8070e882f0008b6511394ae4d3737ece508e9b34abee94cb2f59ddb5e940", "lib/x86_64/libnaive.so"),
}


def download(asset: str, sha: str) -> bytes:
    cache = os.environ.get("NAIVE_CACHE") or os.path.join(os.path.dirname(os.path.abspath(__file__)), ".naive-cache")
    path = os.path.join(cache, asset)
    if os.path.exists(path):
        data = open(path, "rb").read()
        if hashlib.sha256(data).hexdigest() == sha:
            return data
    req = urllib.request.Request(BASE + asset, headers={"User-Agent": "ulb-build"})
    with urllib.request.urlopen(req, timeout=300) as r:
        data = r.read()
    got = hashlib.sha256(data).hexdigest()
    if got != sha:
        sys.exit(f"{asset}: SHA-256 mismatch (got {got}, want {sha})")
    os.makedirs(cache, exist_ok=True)
    with open(path + ".tmp", "wb") as f:
        f.write(data)
    os.replace(path + ".tmp", path)
    return data


def member(data: bytes, asset: str, name: str) -> tuple[bytes, bytes]:
    """The program and the LICENSE text (b"" when the archive has none)."""
    if asset.endswith(".tar.xz"):
        with tarfile.open(fileobj=io.BytesIO(lzma.decompress(data)), mode="r:") as t:
            files = {m.name.split("/", 1)[-1]: m for m in t.getmembers() if m.isfile()}
            prog = t.extractfile(files[name]).read()
            lic = t.extractfile(files["LICENSE"]).read() if "LICENSE" in files else b""
            return prog, lic
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        names = {n.split("/", 1)[-1] if not n.startswith("lib/") else n: n for n in z.namelist()}
        prog = z.read(names[name])
        lic = z.read(names["LICENSE"]) if "LICENSE" in names else b""
        return prog, lic


def main() -> None:
    if len(sys.argv) != 3 or sys.argv[1] not in TARGETS:
        sys.exit("usage: fetch_naive.py {" + ",".join(TARGETS) + "} <output file>")
    target, out = sys.argv[1], sys.argv[2]
    asset, sha, name = TARGETS[target]
    prog, lic = member(download(asset, sha), asset, name)
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out + ".tmp", "wb") as f:
        f.write(prog)
    os.chmod(out + ".tmp", 0o755)
    os.replace(out + ".tmp", out)
    if lic and not target.startswith("android-"):
        with open(os.path.join(os.path.dirname(os.path.abspath(out)), "naive-LICENSE.txt"), "wb") as f:
            f.write(lic)
    print(f"NaiveProxy {VERSION} {target} -> {out} ({len(prog)} bytes)")


if __name__ == "__main__":
    main()
