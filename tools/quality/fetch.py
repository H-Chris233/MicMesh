"""Explicit developer download. Verify pinned release files before use."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
import time
import urllib.request

HERE = Path(__file__).resolve().parent
OUTPUT = HERE.parents[1] / "target"
ASSETS = json.loads((HERE / "assets.json").read_text(encoding="utf-8"))


def verify(file, item):
    if not file.is_file() or file.stat().st_size != item["bytes"]:
        return False
    digest = hashlib.sha256()
    with file.open("rb") as src:
        for chunk in iter(lambda: src.read(128 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest() == item["sha256"]


def download(path, item):
    for attempt in range(3):
        try:
            with tempfile.TemporaryDirectory(dir=path.parent) as folder:
                temporary = Path(folder) / "download"
                request = urllib.request.Request(item["url"], headers={"User-Agent": "MicMesh-tools"})
                with urllib.request.urlopen(request, timeout=60) as remote, temporary.open("xb") as dst:
                    shutil.copyfileobj(remote, dst)
                if not verify(temporary, item):
                    raise ValueError("Release digest or length mismatch")
                temporary.rename(path)
                return
        except OSError:
            if attempt == 2:
                raise
            time.sleep(attempt + 1)


def asr_files(archive):
    root = archive.name[:-len(".tar.bz2")]
    dest = archive.parent / root
    dest.mkdir(exist_ok=True)
    with tarfile.open(archive) as source:
        for name in ("model.int8.onnx", "tokens.txt"):
            member = source.getmember(root + "/" + name)
            if not member.isfile():
                raise ValueError("Invalid ASR archive")
            target = dest / name
            with source.extractfile(member) as src:
                if target.exists():
                    if hashlib.sha256(src.read()).digest() != hashlib.sha256(target.read_bytes()).digest():
                        raise ValueError("Existing ASR asset has different contents")
                else:
                    with target.open("xb") as output:
                        shutil.copyfileobj(src, output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("groups", nargs="+", choices=sorted({item["group"] for item in ASSETS}))
    parser.add_argument("--offline", action="store_true", help="only verify existing downloads")
    opts = parser.parse_args()
    for item in ASSETS:
        if item["group"] not in opts.groups:
            continue
        directory = OUTPUT / ("voice-samples" if item["group"] == "examples" else "assets")
        directory.mkdir(exist_ok=True, parents=True)
        target = directory / item["filename"]
        if not target.exists() and not opts.offline:
            download(target, item)
        if not verify(target, item):
            raise SystemExit(f"Missing or invalid asset: {target.name}")
        if item["group"] == "asr":
            asr_files(target)
        print("verified", target.name)


if __name__ == "__main__":
    main()
