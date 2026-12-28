"""Prepare the pinned, offline Windows x64 OCR component outside the repository.

Only an explicit --download reads the network. --cache requires the two fixed
ONNX files and the pinned wheel (ort.whl). Neither mode executes the wheel.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import io
from pathlib import Path
import urllib.request
import zipfile

SPEC = importlib.util.spec_from_file_location("installer_packaging", Path(__file__).with_name("build-installer.py"))
packaging = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(packaging)
PROJECT = Path(__file__).resolve().parent.parent

BASE = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv5"
URLS = {
    "det.onnx": BASE + "/det/ch_PP-OCRv5_det_mobile.onnx",
    "rec.onnx": BASE + "/rec/ch_PP-OCRv5_rec_mobile.onnx",
    "ort.whl": ("https://files.pythonhosted.org/packages/ef/60/"
                "4590910841bb28bd3b4b388a9efbedf4e2d2cca99ddf0c863642b4e87814/"
                "onnxruntime-1.24.4-cp314-cp314-win_amd64.whl"),
}
WHEEL_HASH = "311e309f573bf3c12aa5723e23823077f83d5e412a18499d4485c7eb41040858"


def fetch(name: str, expected: str, cache: Path | None) -> bytes:
    if cache is not None:
        local = cache / name
        packaging.require_plain_ancestors(local)
        packaging.require_regular_file(local)
        source = local.open("rb")
    else:
        request = urllib.request.Request(URLS[name], headers={"User-Agent": "gloamere-image OCR component builder"})
        source = urllib.request.urlopen(request, timeout=90)
    with source:
        data = source.read(24 * 1024 * 1024)
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError("Source hash mismatch: " + name)
    return data


def prepare(output: Path, cache: Path | None) -> None:
    packaging.require_plain_ancestors(output)
    if output.exists():
        packaging.recognition_inventory(output)
        return
    pins = packaging.recognition_pins()
    materials = {"NOTICE.md": (PROJECT / "src/recognition/NOTICE.md").read_bytes(),
                 "LICENSE-APACHE": (PROJECT / "LICENSE-APACHE").read_bytes()}
    for name in ("det.onnx", "rec.onnx"):
        materials["runtime/" + name] = fetch(name, pins["runtime/" + name], cache)
    with zipfile.ZipFile(io.BytesIO(fetch("ort.whl", WHEEL_HASH, cache))) as wheel:
        for relative in pins.keys() - materials.keys():
            leaf = Path(relative).name
            prefix = "onnxruntime/capi/" if leaf.endswith(".dll") else "onnxruntime/"
            materials[relative] = wheel.read(prefix + leaf)
    for name, expected in pins.items():
        if hashlib.sha256(materials[name]).hexdigest() != expected:
            raise ValueError("Offline component hash mismatch: " + name)
    output.mkdir(parents=True)
    (output / "runtime").mkdir()
    for name, data in materials.items():
        with (output / name).open("xb") as dest:
            dest.write(data)
    packaging.recognition_inventory(output)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    sources = parser.add_mutually_exclusive_group(required=True)
    sources.add_argument("--cache", type=Path)
    sources.add_argument("--download", action="store_true")
    args = parser.parse_args()
    prepare(args.output, args.cache)
    print(f"Verified offline recognition component: {args.output}")


if __name__ == "__main__":
    main()
