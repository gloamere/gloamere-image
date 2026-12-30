"""Stage internal installer inputs, with hashes; never create an install ZIP.

The directory is a developer/QA input to build-installer.py, not an end-user
installation path. All inputs must be local. No network requests are made.
"""
from __future__ import annotations

import argparse
import copy
import importlib.util
import json
import shutil
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("installer_packaging", Path(__file__).with_name("build-installer.py"))
packaging = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(packaging)
PROJECT = Path(__file__).resolve().parent.parent


def notice_sources(record: dict, licenses: Path) -> list[tuple[Path, str]]:
    """Read new inventories and historical paired-notice inventories explicitly."""
    result = []
    if record.get("bundled_notices"):
        notices = list(record["bundled_notices"])
        if record.get("external_codec") or record.get("external_recognition"):
            notices.extend(record.get("bundled_runtime", []))
        for notice in notices:
            relative = notice.get("payload_path", notice.get("portable_path"))
            packaging.safe_relative_path(relative)
            if not relative.startswith("third-party-notices/"):
                raise ValueError("Bundled notice must be beneath third-party-notices")
            local = licenses / relative.removeprefix("third-party-notices/")
            packaging.require_plain_ancestors(local)
            packaging.require_regular_file(local)
            if packaging.sha256(local) != notice.get("sha256"):
                raise ValueError(f"Cached notice hash mismatch: {relative}")
            result.append((local, notice.get("original_published_path", relative)))
    else:
        relatives = list(record.get("notices", []))
        if record.get("license_declaration_notice"):
            relatives.append(record["license_declaration_notice"])
        for relative in relatives:
            packaging.safe_relative_path(relative)
            local = licenses / relative
            packaging.require_plain_ancestors(local)
            packaging.require_regular_file(local)
            result.append((local, relative))
    if not result:
        raise ValueError(f'No bundled notice or explicit declaration for {record.get("name")}')
    return result


def stage_payload(release: Path, licenses: Path, output: Path, commit: str,
                  report: Path, project: Path = PROJECT, provenance: dict | None = None,
                  artifact_root: Path | None = None, recognition_root: Path | None = None) -> dict:
    output = packaging.ensure_under_artifact_root(output, project, artifact_root)
    if output.exists():
        raise ValueError("Use a fresh staging directory; no existing files are replaced")
    if not commit or any(ord(char) < 32 for char in commit):
        raise ValueError("A nonempty source provenance label is required")
    inventory = copy.deepcopy(packaging.load_json(licenses / "inventory.json"))
    if not isinstance(inventory.get("packages"), list) or not inventory["packages"]:
        raise ValueError("License inventory must contain dependency packages")
    expected_codecs, _ = packaging.codec_inventory(licenses / "codecs", project)
    if [record for record in inventory["packages"] if record.get("external_codec")] != expected_codecs:
        raise ValueError("Required external codec licenses and runtime inventory are missing or changed")
    copies = [(release / "gloamere-image.exe", "gloamere-image.exe"),
              (release / "gloamere-image-ui.exe", "runtime/gloamere-image-ui.exe"),
              (release / "gloamere-image-worker.exe", "runtime/gloamere-image-worker.exe"),
              (release / "gloamere-pdf-worker.exe", "runtime/gloamere-pdf-worker.exe"),
              (release / "gloamere_shell.dll", "gloamere_shell.dll")]
    # The installed README must work offline. The source README refers to
    # repository-only development notes and scripts outside the product.
    copies.append((project / "docs/v1/guide.md", "README.md"))
    copies.extend((project / name, name) for name in ("LICENSE-MIT", "LICENSE-APACHE", "assets/gloamere-image.ico"))
    copies.append((report, "VALIDATION.md"))
    package_ids = set()
    copied_codecs = set()
    for record in inventory["packages"]:
        package_id = f'{record["name"]}-{record["version"]}'
        packaging.safe_relative_path(package_id)
        if "/" in package_id or package_id.casefold() in package_ids:
            raise ValueError("Invalid or duplicated license package")
        package_ids.add(package_id.casefold())
        if record.get("external_codec"):
            for source, _ in notice_sources(record, licenses):
                relative = source.relative_to(licenses).as_posix()
                if relative not in copied_codecs:
                    copies.append((source, "third-party-notices/" + relative))
                    copied_codecs.add(relative)
            continue
        bundled = []
        for index, (source, original) in enumerate(notice_sources(record, licenses)):
            destination = f"third-party-notices/{package_id}/{index:02d}-{source.name}"
            copies.append((source, destination))
            bundled.append({"original_published_path": original, "payload_path": destination,
                            "sha256": packaging.sha256(source)})
        record["bundled_notices"] = bundled
    recognition_root = recognition_root or release / "third-party-notices/recognition"
    recognition = packaging.recognition_inventory(recognition_root, project)
    for item in recognition["bundled_notices"] + recognition["bundled_runtime"]:
        copies.append((recognition_root / item["original_published_path"], item["payload_path"]))
    inventory["packages"].append(recognition)
    packaging.check_path_collisions([relative for _, relative in copies] + ["third-party-notices/inventory.json", "MANIFEST.json"])
    for source, _ in copies:
        packaging.require_plain_ancestors(source)
        packaging.require_regular_file(source)
    output.mkdir(parents=True)
    try:
        for source, relative in copies:
            destination = output / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, destination)
        (output / "third-party-notices/inventory.json").write_text(
            json.dumps(inventory, ensure_ascii=False, indent=2) + "\n", "utf-8")
        records = []
        for local in packaging.regular_tree(output):
            relative = local.relative_to(output).as_posix()
            if local.suffix.lower() in (".png", ".jpg", ".jpeg", ".gif", ".webp", ".cs", ".ttf", ".ttc", ".key"):
                raise ValueError(f"Unexpected screenshot/font/client/key in staging: {relative}")
            records.append({"path": relative, "size_bytes": local.stat().st_size,
                            "sha256": packaging.sha256(local)})
        manifest = {
            "product": packaging.PRODUCT, "version": packaging.VERSION,
            "kind": "internal installer staging; not an end-user distribution",
            "source_commit": commit, "architecture": "x86_64-pc-windows-msvc",
            "graphics_backend": "D3D12", "signature_status": "NotSigned",
            "distribution": "Setup EXE only", "files": records,
            "image_uploads": False, "telemetry": False,
            "application_screenshots_included": False,
        }
        if provenance is not None:
            manifest["provenance"] = provenance
        (output / "MANIFEST.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", "utf-8")
        packaging.validate_payload(output, project)
    except BaseException:
        shutil.rmtree(output)
        raise
    return {"payload": str(output), "files": len(records) + 1,
            "manifest_sha256": packaging.sha256(output / "MANIFEST.json"),
            "distribution_archive_created": False, "payload_validation": "passed"}


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", type=Path, required=True)
    parser.add_argument("--licenses", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--artifact-root", type=Path)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--provenance", type=Path)
    parser.add_argument("--recognition-root", type=Path)
    args = parser.parse_args(argv)
    provenance = packaging.load_json(args.provenance) if args.provenance else None
    print(json.dumps(stage_payload(args.release, args.licenses, args.output, args.commit, args.report,
                                   provenance=provenance, artifact_root=args.artifact_root,
                                   recognition_root=args.recognition_root), ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, OSError, KeyError) as error:
        raise SystemExit(str(error)) from error
