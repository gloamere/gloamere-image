"""Validate internal staging and compile the EXE-only Windows distribution.

Use a locally installed official Inno Setup 6.7.3 compiler. This script never
fetches a compiler. Importing this module is safe on Linux; compilation is Windows
only. The generated report distinguishes compilation from unrun lifecycle QA.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import tomllib
import unicodedata
from pathlib import Path

PRODUCT = "gloamere-image"
PROJECT = Path(__file__).resolve().parent.parent


def candidate_version(project: Path = PROJECT) -> str:
    """Use paired Cargo package versions, not a second release-version constant."""
    versions = []
    for relative in ("Cargo.toml", "crates/provenance-worker/Cargo.toml"):
        package = tomllib.loads((project / relative).read_text("utf-8"))["package"]
        version = package["version"]
        if not isinstance(version, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
            raise ValueError("Candidate version must be a three-part numeric version")
        if any(int(part) > 65535 for part in version.split(".")):
            raise ValueError("Candidate version exceeds Windows resource bounds")
        versions.append(version)
    if versions[0] != versions[1]:
        raise ValueError("Main and worker candidate versions must match")
    return versions[0]


VERSION = candidate_version()
PRODUCT_ID = "9CCB6F43-7782-4F69-9E91-67C6D144737B"
OWNER_MARKER = "LIGHT-IMAGE-INSTALL.txt"
COMPILER_VERSION = "6.7.3"
COMPILER_MAX_BYTES = 64 * 1024 * 1024
PROBE_MARKER = "GLOAMERE_COMPILER_VERSION_PROBE"
PROBE_INPUT = f"#error {PROBE_MARKER}\n"
PROBE_TIMEOUT_SECONDS = 15
PROBE_MAX_OUTPUT_BYTES = 64 * 1024
COMPILER_COMPONENTS = ("ISCC.exe", "ISCmplr.dll", "ISPP.dll")
SETUP_ORIGINAL_FILENAME_CAPACITY = 50
RESOURCE_HELPER = Path(__file__).resolve().parent.parent / "build-support/verify_windows_resources.py"
INSTALLER_NAME = f"{PRODUCT}-{VERSION}-Win64-Setup-unsigned.exe"
REQUIRED_FILES = {
    "gloamere-image.exe", "runtime/gloamere-image-ui.exe", "runtime/gloamere-image-worker.exe", "assets/gloamere-image.ico",
    "runtime/gloamere-pdf-worker.exe", "gloamere_shell.dll",
    "README.md", "VALIDATION.md", "LICENSE-MIT", "LICENSE-APACHE",
    "third-party-notices/inventory.json",
}
RESERVED_FILES = {"manifest.json", OWNER_MARKER.casefold()}
CODEC_RUNTIME_PREFIX = "third-party-notices/codecs/runtime/"
CODEC_MATERIAL_PREFIX = "third-party-notices/codecs/"
CODEC_CORE_FILES = {"avifdec.exe", "heif-decoder.exe", "heif.dll", "libde265.dll"}
CODEC_REQUIRED_PACKAGES = {"libavif", "libheif", "libde265", "dav1d", "aom", "libyuv", "libpng", "zlib", "libjpeg-turbo"}


def sha256(path: Path) -> str:
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256")
    return digest.hexdigest()


def safe_relative_path(value: str) -> str:
    """Accept canonical slash paths with unambiguous Windows/Inno semantics."""
    if not isinstance(value, str) or not value or len(value) > 240:
        raise ValueError("Invalid or overlong payload path")
    if any(ord(c) < 32 or ord(c) == 127 or c in '\\<>:"|?*;{}' for c in value):
        raise ValueError(f"Unsafe payload path: {value!r}")
    parts = value.split("/")
    for part in parts:
        if not part or part in (".", "..") or part.endswith((".", " ")):
            raise ValueError(f"Noncanonical payload path: {value!r}")
        if part != unicodedata.normalize("NFC", part):
            raise ValueError(f"Noncanonical Unicode payload path: {value!r}")
        stem = part.split(".", 1)[0].upper()
        if re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³]", stem):
            raise ValueError(f"Reserved Windows device path: {value!r}")
    return value


def check_path_collisions(paths: list[str]) -> None:
    nodes: dict[str, tuple[str, bool]] = {}
    for relative in paths:
        safe_relative_path(relative)
        parts = relative.split("/")
        for index in range(1, len(parts) + 1):
            text = "/".join(parts[:index])
            key = text.casefold()
            is_file = index == len(parts)
            previous = nodes.get(key)
            if previous is not None:
                if previous[0] != text or previous[1] != is_file or is_file:
                    raise ValueError(f"Duplicate, case collision or file/directory collision: {text}")
            else:
                nodes[key] = (text, is_file)


def reject_reparse(path: Path) -> os.stat_result:
    result = path.lstat()
    # st_file_attributes is available on Windows. Avoid Path.is_junction(),
    # which is absent on Python 3.11 and misses other reparse point types.
    if stat.S_ISLNK(result.st_mode) or getattr(result, "st_file_attributes", 0) & 0x400:
        raise ValueError(f"Reparse/symlink path is not permitted: {path}")
    return result


def require_regular_file(path: Path) -> None:
    if not stat.S_ISREG(reject_reparse(path).st_mode):
        raise ValueError(f"Not a regular file: {path}")


def require_plain_ancestors(path: Path) -> None:
    absolute = Path(os.path.abspath(path))
    for parent in reversed((absolute, *absolute.parents)):
        if parent.exists() or parent.is_symlink():
            reject_reparse(parent)


def ensure_under_dist(path: Path, project: Path = PROJECT) -> Path:
    return ensure_under_artifact_root(path, project)


def ensure_under_artifact_root(path: Path, project: Path = PROJECT,
                               artifact_root: Path | None = None) -> Path:
    require_plain_ancestors(path)
    root = Path(artifact_root) if artifact_root is not None else project / "dist"
    require_plain_ancestors(root)
    if not root.is_absolute():
        raise ValueError("Artifact root must be an explicit absolute directory")
    result, root = path.resolve(), root.resolve()
    if root == Path(root.anchor) or root == project.resolve() or root in project.resolve().parents:
        raise ValueError("Artifact root must be a dedicated artifact directory")
    try:
        result.relative_to(root)
    except ValueError as error:
        raise ValueError("Output escapes the declared artifact root") from error
    if result == root:
        raise ValueError("Choose a child output, not the artifact root itself")
    return result


def recognition_pins(project: Path | None = None) -> dict[str, str]:
    project = PROJECT if project is None else project
    lock = load_json(project / "src/recognition/runtime-lock.json")
    files, notices = lock.get("files", {}), lock.get("notices", {})
    expected = {"det.onnx", "rec.onnx", "onnxruntime.dll", "onnxruntime_providers_shared.dll"}
    if lock.get("schema") != 1 or set(files) != expected or set(notices) != {"LICENSE", "ThirdPartyNotices.txt"}:
        raise ValueError("Incomplete offline recognition component lock")
    pins = {"runtime/" + name: digest for name, digest in files.items()}
    pins.update(notices)
    pins["NOTICE.md"] = sha256(project / "src/recognition/NOTICE.md")
    pins["LICENSE-APACHE"] = sha256(project / "LICENSE-APACHE")
    if any(not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value) for value in pins.values()):
        raise ValueError("Invalid recognition component hash")
    return pins


def recognition_inventory(root: Path, project: Path | None = None) -> dict:
    pins = recognition_pins(project)
    require_plain_ancestors(root)
    if {path.relative_to(root).as_posix() for path in regular_tree(root)} != set(pins):
        raise ValueError("Unexpected or missing offline recognition files")
    record = {"name": "PP-OCRv5-mobile-ONNXRuntime", "version": "1.24.4",
              "license": "Apache-2.0 AND MIT", "external_recognition": True,
              "repository": "https://github.com/RapidAI/RapidOCR",
              "bundled_notices": [], "bundled_runtime": []}
    for name, digest in sorted(pins.items()):
        path = root / name
        require_plain_ancestors(path)
        require_regular_file(path)
        if sha256(path) != digest:
            raise ValueError("Offline recognition component hash mismatch: " + name)
        group = "bundled_runtime" if name.startswith("runtime/") else "bundled_notices"
        record[group].append({"original_published_path": name,
                              "payload_path": "third-party-notices/recognition/" + name, "sha256": digest})
    return record


def codec_runtime_lock(project: Path | None = None) -> dict[str, str]:
    project = PROJECT if project is None else project
    lock = load_json(project / "src/modern_formats/codecs-lock.json")
    files = lock.get("files")
    if lock.get("schema") != 1 or not isinstance(files, dict) or not 4 <= len(files) <= 32 or not CODEC_CORE_FILES.issubset(files):
        raise ValueError("Missing or incomplete fixed codec runtime lock")
    check_path_collisions(list(files))
    for name, digest in files.items():
        safe_relative_path(name)
        if "/" in name or Path(name).suffix.lower() not in (".exe", ".dll") or not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise ValueError("Invalid fixed codec runtime identity")
    return files


def codec_distribution_lock(project: Path | None = None) -> dict:
    project = PROJECT if project is None else project
    lock = load_json(project / "scripts/codec-distribution-lock.json")
    materials, packages = lock.get("materials"), lock.get("packages")
    if lock.get("schema") != 1 or not isinstance(materials, dict) or not materials or not isinstance(packages, list) or not packages:
        raise ValueError("Missing fixed codec corresponding-source/license inventory")
    check_path_collisions(list(materials))
    for relative, item in materials.items():
        safe_relative_path(relative)
        if not relative.startswith("materials/") or not isinstance(item, dict) or not isinstance(item.get("sha256"), str) or not re.fullmatch(r"[0-9a-f]{64}", item["sha256"]) or item.get("role") not in (
            "license", "patent", "corresponding_source", "build_instructions", "upstream_binary", "redistribution_notice") or not isinstance(item.get("source_url"), str) or not item["source_url"]:
            raise ValueError("Invalid codec source/license material identity")
    names, referenced, assigned_runtime = set(), set(), set()
    pins = codec_runtime_lock(project)
    for package in packages:
        if not isinstance(package, dict):
            raise ValueError("Invalid codec package record")
        for key in ("name", "version", "license", "repository"):
            if not isinstance(package.get(key), str) or not package[key]:
                raise ValueError("Incomplete codec package identity")
        package_id = safe_relative_path(package["name"] + "-" + package["version"])
        if "/" in package_id or package["name"] in names:
            raise ValueError("Duplicate or invalid codec package")
        names.add(package["name"])
        paths, runtime = package.get("material_paths"), package.get("runtime_files")
        if not isinstance(paths, list) or not paths or len(paths) != len(set(paths)) or not set(paths).issubset(materials) or not isinstance(runtime, list) or len(runtime) != len(set(runtime)) or not set(runtime).issubset(pins) or assigned_runtime.intersection(runtime):
            raise ValueError("Codec materials or runtime ownership are incomplete")
        roles = {materials[path]["role"] for path in paths}
        if "license" not in roles or ("LGPL" in package["license"] and not {"corresponding_source", "build_instructions"}.issubset(roles)):
            raise ValueError("Codec LGPL corresponding source or rebuild instructions are missing")
        referenced.update(paths)
        assigned_runtime.update(runtime)
    if not CODEC_REQUIRED_PACKAGES.issubset(names) or referenced != set(materials) or assigned_runtime != set(pins):
        raise ValueError("Codec dependency, source/license or runtime inventory is incomplete")
    return lock


def codec_inventory(codecs_root: Path, project: Path | None = None) -> tuple[list[dict], list[tuple[Path, str]]]:
    project = PROJECT if project is None else project
    pins, distribution = codec_runtime_lock(project), codec_distribution_lock(project)
    require_plain_ancestors(codecs_root)
    if load_json(codecs_root / "distribution.json") != distribution:
        raise ValueError("Codec distribution differs from the fixed source/license lock")
    copies, records = [], []
    for name, digest in pins.items():
        source = codecs_root / "runtime" / name
        require_plain_ancestors(source)
        require_regular_file(source)
        if sha256(source) != digest:
            raise ValueError("Codec runtime hash mismatch: " + name)
        with source.open("rb") as stream:
            if stream.read(2) != b"MZ":
                raise ValueError("Expected Windows codec executable/library: " + name)
        copies.append((source, "codecs/runtime/" + name))
    for relative, item in distribution["materials"].items():
        source = codecs_root / relative
        require_plain_ancestors(source)
        require_regular_file(source)
        if sha256(source) != item["sha256"]:
            raise ValueError("Codec source/license material hash mismatch: " + relative)
        copies.append((source, "codecs/" + relative))
    runtime_lock = project / "src/modern_formats/codecs-lock.json"
    material_lock = project / "scripts/codec-distribution-lock.json"
    copies.extend([(runtime_lock, "codecs/codecs-lock.json"), (material_lock, "codecs/distribution.json")])
    for package in distribution["packages"]:
        record = {key: package[key] for key in ("name", "version", "license", "repository")}
        record.update(external_codec=True, notices=[], bundled_notices=[], bundled_runtime=[])
        for relative in package["material_paths"]:
            item = distribution["materials"][relative]
            record["bundled_notices"].append({"original_published_path": item["source_url"],
                "payload_path": CODEC_MATERIAL_PREFIX + relative, "sha256": item["sha256"], "role": item["role"]})
        for name in package["runtime_files"]:
            record["bundled_runtime"].append({"original_published_path": package["repository"],
                "payload_path": CODEC_RUNTIME_PREFIX + name, "sha256": pins[name], "role": "runtime"})
        if package["name"] == "libavif":
            for source, relative in copies[-2:]:
                record["bundled_notices"].append({"original_published_path": relative,
                    "payload_path": "third-party-notices/" + relative, "sha256": sha256(source), "role": "build_metadata"})
        records.append(record)
    return records, copies


def validate_codec_payload(payload: Path, project: Path | None = None) -> None:
    project = PROJECT if project is None else project
    prefix = payload / "third-party-notices/codecs"
    records, _ = codec_inventory(prefix, project)
    inventory = load_json(payload / "third-party-notices/inventory.json")
    bundled = [record for record in inventory.get("packages", []) if record.get("external_codec")]
    if bundled != records:
        raise ValueError("Codec runtime/source/license inventory differs from the fixed distribution")
    for record in records:
        for item in record["bundled_notices"] + record["bundled_runtime"]:
            local = payload / item["payload_path"]
            require_plain_ancestors(local)
            require_regular_file(local)
            if sha256(local) != item["sha256"]:
                raise ValueError("Codec bundled inventory hash mismatch: " + item["payload_path"])


def stage_test_codecs(codecs_root: Path, binary_root: Path, artifact_root: Path,
                      project: Path | None = None) -> dict:
    project = PROJECT if project is None else project
    binary_root = ensure_under_artifact_root(binary_root, project, artifact_root)
    codec_inventory(codecs_root, project)
    pins = codec_runtime_lock(project)
    runtime = binary_root / CODEC_RUNTIME_PREFIX
    copies = []
    reused = 0
    for name, digest in pins.items():
        destination = runtime / name
        require_plain_ancestors(destination)
        if destination.exists():
            require_regular_file(destination)
            if sha256(destination) != digest:
                raise ValueError("Conflicting test codec runtime; existing file is preserved: " + str(destination))
            reused += 1
        else:
            copies.append((codecs_root / "runtime" / name, destination, digest))
    runtime.mkdir(parents=True, exist_ok=True)
    for source, destination, digest in copies:
        # Exclusive creation preserves any concurrently created file as well.
        with destination.open("xb") as output:
            try:
                with source.open("rb") as original:
                    shutil.copyfileobj(original, output)
            except BaseException:
                output.close()
                destination.unlink()
                raise
        if sha256(destination) != digest:
            destination.unlink()
            raise ValueError("Test codec runtime changed during copy: " + source.name)
    return {"test_codec_staging": "passed", "binary_root": str(binary_root),
            "copied": len(copies), "reused": reused, "pinned_files": len(pins)}


def regular_tree(root: Path) -> list[Path]:
    require_plain_ancestors(root)
    if not stat.S_ISDIR(reject_reparse(root).st_mode):
        raise ValueError(f"Not a directory: {root}")
    files = []
    directories = []
    for current, dirs, names in os.walk(root, followlinks=False):
        for name in dirs:
            local = Path(current) / name
            if not stat.S_ISDIR(reject_reparse(local).st_mode):
                raise ValueError(f"Not a regular directory: {local}")
            directories.append(local.relative_to(root).as_posix())
        for name in names:
            local = Path(current) / name
            require_regular_file(local)
            files.append(local)
    paths = [local.relative_to(root).as_posix() for local in files]
    check_path_collisions(paths)
    for directory in directories:
        safe_relative_path(directory)
        if not any(name.startswith(directory + "/") for name in paths):
            raise ValueError(f"Unexpected empty directory: {directory}")
    return sorted(files)


def load_json(path: Path) -> dict:
    require_regular_file(path)
    def unique_object(pairs):
        value = {}
        for key, item in pairs:
            if key in value:
                raise ValueError(f"Duplicate JSON key: {key}")
            value[key] = item
        return value
    value = json.loads(path.read_text("utf-8-sig"), object_pairs_hook=unique_object)
    if not isinstance(value, dict):
        raise ValueError(f"Expected JSON object: {path}")
    return value


def validate_payload(payload: Path, project: Path | None = None) -> dict:
    project = PROJECT if project is None else project
    payload = Path(payload)
    actual = {local.relative_to(payload).as_posix() for local in regular_tree(payload)}
    manifest = load_json(payload / "MANIFEST.json")
    if manifest.get("product") != PRODUCT or manifest.get("version") != VERSION:
        raise ValueError("Unexpected product or version")
    if manifest.get("architecture") != "x86_64-pc-windows-msvc":
        raise ValueError("Unexpected payload architecture")
    if not isinstance(manifest.get("source_commit"), str) or not manifest["source_commit"]:
        raise ValueError("Missing source provenance")
    records = manifest.get("files")
    if not isinstance(records, list) or not records:
        raise ValueError("Missing payload file records")
    paths = []
    for entry in records:
        if not isinstance(entry, dict) or set(entry) != {"path", "size_bytes", "sha256"}:
            raise ValueError("Malformed payload record")
        relative = safe_relative_path(entry["path"])
        if relative.casefold() in RESERVED_FILES:
            raise ValueError(f"Reserved manifest path: {relative}")
        if type(entry["size_bytes"]) is not int or entry["size_bytes"] < 0:
            raise ValueError(f"Invalid payload size: {relative}")
        if not isinstance(entry["sha256"], str) or not re.fullmatch(r"[0-9a-f]{64}", entry["sha256"]):
            raise ValueError(f"Invalid SHA-256: {relative}")
        paths.append(relative)
    check_path_collisions(paths + ["MANIFEST.json", OWNER_MARKER])
    expected = set(paths) | {"MANIFEST.json"}
    if actual != expected:
        raise ValueError("Unexpected or missing payload files: " + repr(sorted(actual ^ expected)))
    codec_files = {CODEC_RUNTIME_PREFIX + name for name in codec_runtime_lock(project)}
    codec_files.update(CODEC_MATERIAL_PREFIX + relative for relative in codec_distribution_lock(project)["materials"])
    codec_files.update({"third-party-notices/codecs/codecs-lock.json", "third-party-notices/codecs/distribution.json"})
    required = REQUIRED_FILES | codec_files
    if not required.issubset(paths):
        raise ValueError("Required payload files missing: " + repr(sorted(required - set(paths))))
    for entry in records:
        local = payload / entry["path"]
        require_regular_file(local)
        if local.stat().st_size != entry["size_bytes"] or sha256(local) != entry["sha256"]:
            raise ValueError("Payload hash/size mismatch: " + entry["path"])
    icon = (payload / "assets/gloamere-image.ico").read_bytes()
    if len(icon) < 6 or icon[:4] != b"\x00\x00\x01\x00" or icon[4:6] == b"\x00\x00":
        raise ValueError("Required product icon is not an ICO file")
    for name in ("gloamere-image.exe", "runtime/gloamere-image-ui.exe", "runtime/gloamere-image-worker.exe",
                 "runtime/gloamere-pdf-worker.exe", "gloamere_shell.dll"):
        with (payload / name).open("rb") as stream:
            if stream.read(2) != b"MZ":
                raise ValueError(f"Expected Windows executable: {name}")
    validate_codec_payload(payload, project)
    recognition = recognition_inventory(payload / "third-party-notices/recognition", project)
    inventory = load_json(payload / "third-party-notices/inventory.json")
    if [item for item in inventory["packages"] if item.get("external_recognition")] != [recognition]:
        raise ValueError("Offline recognition component inventory mismatch")
    return manifest


def generate_includes(paths: list[str], directory: Path) -> tuple[Path, Path]:
    check_path_collisions(paths + [OWNER_MARKER])
    entries = []
    for relative in sorted(paths, key=lambda value: (value != "gloamere-image.exe", value)):
        source = relative.replace("/", "\\")
        folder = source.rpartition("\\")[0]
        destination = "{app}" + ("\\" + folder if folder else "")
        if relative == "gloamere-image.exe":
            # Native begin atomically publishes the first launcher. Inno must
            # never truncate/copy the only recovery entry, including bootstrap.
            continue
        entries.append(f'Source: "{{#PayloadDir}}\\{source}"; DestDir: "{destination}"; Flags: ignoreversion')
    entries.append('Source: "{#OwnerMarker}"; DestDir: "{app}"; Flags: ignoreversion')
    file_list = directory / "payload-files.iss"
    file_list.write_text("\n".join(entries) + "\n", "utf-8")
    recovery = ["procedure PopulateRecoveryPaths(Paths: TStringList);", "begin"]
    for relative in sorted(paths + [OWNER_MARKER]):
        escaped = relative.replace("/", "\\").replace("'", "''")
        recovery.append(f"  Paths.Add('{escaped}');")
    recovery.append("end;")
    recovery_list = directory / "payload-recovery.iss"
    recovery_list.write_text("\n".join(recovery) + "\n", "utf-8")
    return file_list, recovery_list


def generate_transaction_plan(payload: Path, manifest: dict, directory: Path, *,
                              replace_launcher_sha256: str | None = None) -> Path:
    records = [{"path": entry["path"], "length": entry["size_bytes"], "sha256": entry["sha256"]}
               for entry in manifest["files"]]
    records.append({"path": "MANIFEST.json", "length": (payload / "MANIFEST.json").stat().st_size,
                    "sha256": sha256(payload / "MANIFEST.json")})
    marker = PRODUCT_ID.encode("ascii")
    records.append({"path": OWNER_MARKER, "length": len(marker), "sha256": hashlib.sha256(marker).hexdigest()})
    if len(records) > 4096 or sum(entry["length"] for entry in records) > 2 * 1024**3:
        raise ValueError("Installer plan exceeds native transaction bounds")
    plan = {"schema": 1, "product_id": PRODUCT_ID, "version": VERSION,
            "launcher_protocol": 1, "files": sorted(records, key=lambda entry: entry["path"])}
    if replace_launcher_sha256 is not None:
        if not re.fullmatch(r"[0-9a-f]{64}", replace_launcher_sha256):
            raise ValueError("Expected one lowercase SHA-256 of the previous stable launcher")
        launchers = [r for r in records if r["path"] == "gloamere-image.exe"]
        if len(launchers) != 1 or replace_launcher_sha256 == launchers[0]["sha256"]:
            raise ValueError("A launcher transition must pin a distinct previous launcher")
        plan["replace_launcher_sha256"] = replace_launcher_sha256
    path = directory / "installer-plan.json"
    path.write_text(json.dumps(plan, ensure_ascii=False, indent=2) + "\n", "utf-8")
    return path


def running_on_windows() -> bool:
    return os.name == "nt"


def compiler_identity(compiler: Path) -> dict:
    """Read the selected front-end file's descriptive PE identity, not its engine version.

    This is a compatibility/identity check, not publisher authentication. The
    developer still supplies the preinstalled compiler from its official source.
    """
    require_regular_file(compiler)
    if compiler.name.casefold() != "iscc.exe":
        raise ValueError("Supply the installed official Inno Setup ISCC.exe")
    with compiler.open("rb") as stream:
        data = stream.read(COMPILER_MAX_BYTES + 1)
    if len(data) > COMPILER_MAX_BYTES:
        raise ValueError("Compiler exceeds the bounded PE inspection size")
    spec = importlib.util.spec_from_file_location("gloamere_pe_resources", RESOURCE_HELPER)
    if spec is None or spec.loader is None:
        raise ValueError("Required PE resource verifier is unavailable")
    verifier = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(verifier)
    try:
        resources = verifier.pe_resources(data)
        versions = [(key, block) for key, block in resources.items() if key[0] == 16]
        if not versions or len(versions) > 16:
            raise ValueError("Compiler has missing or excessive RT_VERSION resources")
        observed_versions = set()
        for _key, block in versions:
            root, fixed, children = verifier.version_node(block)
            if root != "VS_VERSION_INFO" or len(fixed) != 52:
                raise ValueError("Compiler has invalid VS_FIXEDFILEINFO")
            numbers = verifier.unpack("<13I", fixed)
            if numbers[0] != 0xFEEF04BD or numbers[1] != 0x10000:
                raise ValueError("Compiler has invalid fixed-version signature/structure")
            file_version = (numbers[2] >> 16, numbers[2] & 0xFFFF,
                            numbers[3] >> 16, numbers[3] & 0xFFFF)
            product_version = (numbers[4] >> 16, numbers[4] & 0xFFFF,
                               numbers[5] >> 16, numbers[5] & 0xFFFF)
            observed_versions.add((file_version, product_version))
            if len(observed_versions) != 1:
                raise ValueError("Compiler has conflicting descriptive fixed-version resources")
            tables = []
            for child_name, _child_value, child_tables in children:
                if child_name == "StringFileInfo":
                    tables.extend(child_tables)
            if not tables or len(tables) > 16:
                raise ValueError("Compiler version resource has missing/excessive identity tables")
            for table_name, _table_value, fields in tables:
                if not re.fullmatch(r"[0-9a-fA-F]{8}", table_name):
                    raise ValueError("Compiler version resource has an invalid language/codepage")
                strings = {}
                for field, value, nested in fields:
                    if field in strings or nested:
                        raise ValueError("Compiler version resource has conflicting identity fields")
                    strings[field] = value.decode("utf-16-le").rstrip("\0")
                if strings.get("ProductName") != "Inno Setup" or strings.get("FileDescription") != "Inno Setup Command-Line Compiler":
                    raise ValueError("Compiler version resource identity is not Inno Setup Command-Line Compiler")
                # Official OriginalFilename/InternalName may be empty. Human
                # FileVersion text is not the authoritative fixed version.
    except RecursionError as error:
        raise ValueError("Compiler version resource nesting is invalid") from error
    return {
        "file_version": ".".join(map(str, file_version)),
        "product_version": ".".join(map(str, product_version)),
        "product_name": "Inno Setup",
        "file_description": "Inno Setup Command-Line Compiler",
        "version_source": "PE RT_VERSION / VS_FIXEDFILEINFO",
        "component": "ISCC.exe command-line front end",
        "engine_version_authoritative": False,
        "sha256": hashlib.sha256(data).hexdigest(),
        "publisher_authentication": "not_performed",
    }


def compiler_snapshot(compiler: Path) -> dict[str, str]:
    """Hash the known front end, engine and preprocessor used by Inno 6.7.3."""
    result = {}
    for name in COMPILER_COMPONENTS:
        path = compiler if name == "ISCC.exe" else compiler.parent / name
        require_regular_file(path)
        if path.stat().st_size > COMPILER_MAX_BYTES:
            raise ValueError(f"Compiler component exceeds inspection size: {name}")
        result[name] = sha256(path)
    return result


def require_compiler_snapshot(compiler: Path, expected: dict[str, str]) -> None:
    if compiler_snapshot(compiler) != expected:
        raise ValueError("Compiler components changed after inspection; refusing compilation/publication")


def parse_engine_probe(result: subprocess.CompletedProcess) -> dict:
    if result.returncode != 2:
        raise ValueError(f"Compiler version probe must fail intentionally with exit 2, got {result.returncode}")
    stdout, stderr = result.stdout or "", result.stderr or ""
    if len((stdout + stderr).encode("utf-8")) > PROBE_MAX_OUTPUT_BYTES:
        raise ValueError("Compiler version probe output exceeds the accepted size")
    output_lines = [line.strip() for line in stdout.splitlines() if line.strip()]
    error_lines = [line.strip() for line in stderr.splitlines() if line.strip()]
    engine_lines = [line for line in output_lines + error_lines if "compiler engine version" in line.casefold()]
    if engine_lines != [f"Compiler engine version: Inno Setup {COMPILER_VERSION}"]:
        raise ValueError("Compiler probe did not report exactly one supported engine version")
    expected_error = f"Error on line 1 in <stdin>: {PROBE_MARKER}."
    if (len(error_lines) != 2 or error_lines[0] != expected_error
            or error_lines[1] != "Compile aborted."
            or (stdout + stderr).count(PROBE_MARKER) != 1
            or any(re.match(r"(?i)^(?:error|internal error|fatal error)\b", line) for line in output_lines)
            or any(re.search(r"(?i)successful compile|output was disabled", line) for line in output_lines)):
        raise ValueError("Compiler probe did not produce only the expected line-1 #error failure")
    return {"engine_version": COMPILER_VERSION,
            "version_source": "ISCC stdin #error probe / compiler engine banner",
            "expected_failure_marker": PROBE_MARKER, "exit_code": 2,
            "outputs_created": False}


def probe_compiler_engine(compiler: Path, expected: dict[str, str]) -> dict:
    require_compiler_snapshot(compiler, expected)
    with tempfile.TemporaryDirectory(prefix="gloamere-compiler-probe-") as directory:
        try:
            result = subprocess.run([str(compiler), "-"], input=PROBE_INPUT,
                                    cwd=directory, capture_output=True, text=True,
                                    encoding="utf-8", errors="replace", check=False,
                                    timeout=PROBE_TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired as error:
            raise ValueError("Compiler version probe timed out") from error
        require_compiler_snapshot(compiler, expected)
        if any(Path(directory).iterdir()):
            raise ValueError("Compiler version probe created unexpected files/directories")
        return parse_engine_probe(result)


def validate_setup_filename(name: str) -> None:
    if len(name.encode("utf-16-le")) // 2 > SETUP_ORIGINAL_FILENAME_CAPACITY:
        raise ValueError("Setup filename exceeds Inno 6.7.3 OriginalFileName capacity (50 UTF-16 units)")


def compile_installer(compiler: Path, payload: Path, output: Path,
                      artifact_root: Path | None = None, *,
                      replace_launcher_sha256: str | None = None) -> dict:
    if not running_on_windows():
        raise ValueError("Inno compilation requires Windows; use --validate-only elsewhere")
    payload = ensure_under_artifact_root(payload, PROJECT, artifact_root)
    output = ensure_under_artifact_root(output, PROJECT, artifact_root)
    if output == payload or payload in output.parents or output in payload.parents:
        raise ValueError("Payload and installer output must be separate directories")
    if output.exists():
        raise ValueError("Use a fresh output directory; release evidence is never overwritten")
    manifest = validate_payload(payload)
    compiler = compiler.resolve(strict=True)
    compiler_metadata = compiler_identity(compiler)
    component_hashes = compiler_snapshot(compiler)
    if component_hashes["ISCC.exe"] != compiler_metadata["sha256"]:
        raise ValueError("Compiler changed after its identity inspection")
    engine_probe = probe_compiler_engine(compiler, component_hashes)
    validate_setup_filename(INSTALLER_NAME)
    output.mkdir(parents=True, exist_ok=True)
    installer = output / INSTALLER_NAME
    hash_file = output / (INSTALLER_NAME + ".sha256")
    report_file = output / "installer-build.json"
    if any(path.exists() for path in (installer, hash_file, report_file)):
        raise ValueError("Use a fresh output directory; release files are never overwritten")
    for path in (payload, output, compiler):
        if any(character in str(path) for character in '\r\n"{};'):
            raise ValueError("Unsafe Inno build location")
    with tempfile.TemporaryDirectory(prefix="inno-build-", dir=payload.parent) as temporary:
        internal = Path(temporary)
        marker = internal / OWNER_MARKER
        marker.write_text(PRODUCT_ID, "ascii")
        file_list, recovery_list = generate_includes(
            [entry["path"] for entry in manifest["files"]] + ["MANIFEST.json"], internal)
        plan_file = generate_transaction_plan(payload, manifest, internal,
                                              replace_launcher_sha256=replace_launcher_sha256)
        # Recheck immediately before the compiler reads the exact generated list.
        validate_payload(payload)
        require_compiler_snapshot(compiler, component_hashes)
        subprocess.run([
            str(compiler), "/Qp", "/DPayloadDir=" + str(payload),
            "/DOutputDir=" + str(internal), "/DProductVersion=" + VERSION,
            "/DPayloadFileList=" + str(file_list), "/DPayloadRecoveryList=" + str(recovery_list),
            "/DOwnerMarker=" + str(marker), "/DTransactionPlan=" + str(plan_file), str(PROJECT / "installer/light-image-tool.iss"),
        ], check=True)
        require_compiler_snapshot(compiler, component_hashes)
        built = internal / INSTALLER_NAME
        require_regular_file(built)
        with built.open("rb") as stream:
            if stream.read(2) != b"MZ":
                raise ValueError("Compiler did not produce a Windows Setup executable")
        validate_payload(payload)
        result = {
            "product": PRODUCT, "version": VERSION, "artifact": INSTALLER_NAME,
            "size_bytes": built.stat().st_size, "sha256": sha256(built),
            "source_commit": manifest["source_commit"], "product_id": PRODUCT_ID,
            "compiler": f"Inno Setup {COMPILER_VERSION}", "compiler_sha256": compiler_metadata["sha256"],
            "compiler_identity": compiler_metadata, "compiler_engine_probe": engine_probe,
            "compiler_components_sha256": component_hashes,
            "signature_status": "NotSigned", "distribution": "Setup EXE only",
            "payload_manifest_sha256": sha256(payload / "MANIFEST.json"),
            "stages": {"payload_validation": "passed", "inno_compile": "passed",
                       "windows_install_upgrade_rollback_uninstall": "not_run",
                       "windows_visual_qa": "not_run"},
            "per_user": True, "default_associations_changed": False,
            "application_screenshots_included": False,
            "limitations": ["Unsigned test build; no signing or trust validation claimed.",
                            "Local path/hash checks do not provide atomic protection against concurrent mutation."],
        }
        if replace_launcher_sha256 is not None:
            result["replace_launcher_sha256"] = replace_launcher_sha256
        built.rename(installer)
    hash_file.write_text(f'{result["sha256"]}  {INSTALLER_NAME}\n', "ascii")
    report_file.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", "utf-8")
    return result


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, help="Preinstalled official Inno Setup 6.7.3 ISCC.exe")
    parser.add_argument("--payload", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--artifact-root", type=Path, help="Explicit absolute artifact root; payload and output must remain below it")
    parser.add_argument("--replace-launcher-sha256",
                        help="Explicit migration only: SHA-256 of the installed stable launcher to replace")
    parser.add_argument("--stage-test-codecs", action="store_true")
    parser.add_argument("--codecs-root", type=Path)
    parser.add_argument("--binary-root", type=Path)
    parser.add_argument("--validate-only", action="store_true")
    parser.add_argument("--print-version", action="store_true", help="Print the paired Cargo candidate version, without building")
    args = parser.parse_args(argv)
    if args.print_version:
        print(VERSION)
        return 0
    if args.stage_test_codecs:
        if args.codecs_root is None or args.binary_root is None or args.artifact_root is None:
            parser.error("--stage-test-codecs requires --codecs-root, --binary-root and --artifact-root")
        print(json.dumps(stage_test_codecs(args.codecs_root, args.binary_root, args.artifact_root), indent=2))
        return 0
    if args.payload is None:
        parser.error("--payload is required unless --print-version")
    if args.validate_only:
        ensure_under_artifact_root(args.payload, PROJECT, args.artifact_root)
        manifest = validate_payload(args.payload)
        print(json.dumps({"payload_validation": "passed", "files": len(manifest["files"]),
                          "version": manifest["version"], "inno_compile": "not_run"}, indent=2))
    else:
        if args.compiler is None or args.output is None:
            parser.error("--compiler and --output are required unless --validate-only")
        result = compile_installer(args.compiler, args.payload, args.output, args.artifact_root,
                                   replace_launcher_sha256=args.replace_launcher_sha256)
        print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from error
