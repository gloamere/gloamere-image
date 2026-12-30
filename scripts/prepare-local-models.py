"""Verify or prepare the optional model directory. No network access by default."""
from __future__ import annotations

import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import tempfile
import urllib.request


LOCK = Path(__file__).resolve().parents[1] / "src/recognition/model-lock.json"


def check(path: Path, spec: dict) -> bool:
    if path.is_symlink() or not path.is_file() or path.stat().st_size != spec["bytes"]:
        return False
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest() == spec["sha256"]


def prepare(output: Path, groups: list[str], download: bool, cache: Path | None) -> None:
    manifest = json.loads(LOCK.read_text("utf-8"))
    if download or cache:
        output.mkdir(parents=True, exist_ok=True)
    if output.is_symlink() or not output.is_dir():
        raise ValueError("Expected a regular model directory")
    for name, spec in manifest.items():
        group = "matte" if name == "u2netp.onnx" else name[:5]
        if groups and group not in groups:
            continue
        if Path(name).name != name or spec["bytes"] > 64 * 1024 * 1024:
            raise ValueError("Invalid local model manifest")
        destination = output / name
        if check(destination, spec):
            print("Verified", name)
            continue
        if destination.exists() or destination.is_symlink():
            raise ValueError(f"Unexpected file, left untouched: {destination}")
        if not download and not cache:
            raise FileNotFoundError(name)
        if cache:
            source = (cache / name).open("rb")
        else:
            request = urllib.request.Request(spec["url"], headers={"User-Agent": "gloamere-image model preparation"})
            source = urllib.request.urlopen(request, timeout=120)
        with closing(source), tempfile.TemporaryDirectory(dir=output) as workspace:
            tmp = Path(workspace) / name
            remaining = spec["bytes"]
            with tmp.open("xb") as target:
                while block := source.read(1024 * 1024):
                    remaining -= len(block)
                    if remaining < 0:
                        raise ValueError("Oversized model: " + name)
                    target.write(block)
            if remaining or not check(tmp, spec):
                raise ValueError("Integrity check failed: " + name)
            # Atomic, no replace. Refuse filesystems without a hard link primitive.
            destination.hardlink_to(tmp)
        print("Prepared", name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--component", action="append", default=[], choices=["matte", "zh-en", "en-zh"])
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--download", action="store_true")
    source.add_argument("--cache", type=Path)
    options = parser.parse_args()
    prepare(options.output, options.component, options.download, options.cache)
