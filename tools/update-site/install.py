#!/usr/bin/env python3
"""Install only this project's loopback service; run its tests before invoking as root."""
import datetime
import json
import os
from pathlib import Path
import pwd
import shutil
import stat
import subprocess
import tempfile

CODE = Path("/opt/gloamere-image-updates")
DATA = Path("/srv/gloamere-image")
UNIT = Path("/etc/systemd/system/gloamere-image-updates.service")
ACCOUNT = "gloamere-image-updates"
MARKER = ".gloamere-image-updates"
IDENTITY = b"gloamere-image loopback update origin v1\n"
FILES = ("server.py", "test_server.py", "install.py", "image.gloamere.cn.nginx.conf.template")


def command(*arguments):
    subprocess.run(arguments, check=True)


def directory(path):
    for item in reversed([path, *path.parents]):
        if item == Path("/"):
            continue
        try:
            current = item.lstat()
        except FileNotFoundError:
            item.mkdir(mode=0o755)
            current = item.lstat()
        if not stat.S_ISDIR(current.st_mode) or current.st_uid != 0:
            raise RuntimeError(f"Expected a root-owned real directory: {item}")


def regular(path):
    current = path.lstat()
    if not stat.S_ISREG(current.st_mode):
        raise RuntimeError(f"Expected a regular public project file: {path}")


def atomic_copy(source, destination):
    regular(source)
    if destination.exists() or destination.is_symlink():
        regular(destination)
    descriptor, temporary = tempfile.mkstemp(prefix=".install-", dir=destination.parent)
    try:
        with os.fdopen(descriptor, "wb") as output, source.open("rb") as input_file:
            shutil.copyfileobj(input_file, output)
            output.flush()
            os.fsync(output.fileno())
        os.chmod(temporary, 0o644)
        os.replace(temporary, destination)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def main():
    if os.geteuid() != 0:
        raise SystemExit("Run this project installer with sudo after its tests pass")
    sources = Path(__file__).absolute().parent
    for name in (*FILES, UNIT.name):
        regular(sources / name)
    owned = CODE.is_dir() and not CODE.is_symlink() and (CODE / MARKER).is_file() and not (CODE / MARKER).is_symlink() and (CODE / MARKER).read_bytes() == IDENTITY
    if not owned and (CODE.exists() or CODE.is_symlink() or DATA.exists() or DATA.is_symlink() or UNIT.exists() or UNIT.is_symlink()):
        raise RuntimeError("Project destination already exists without its ownership marker; preserve and inspect it")
    try:
        account = pwd.getpwnam(ACCOUNT)
        if not owned or not 0 < account.pw_uid < 1000 or account.pw_shell != "/usr/sbin/nologin":
            raise RuntimeError("Service account already exists without matching project ownership")
    except KeyError:
        command("/usr/sbin/useradd", "--system", "--no-create-home", "--home-dir", "/nonexistent", "--shell", "/usr/sbin/nologin", ACCOUNT)
    directory(CODE)
    directory(DATA / "public")
    if owned:
        backup = CODE / "backups" / datetime.datetime.now(datetime.UTC).strftime("%Y%m%dT%H%M%S%fZ")
        directory(backup)
        for name in FILES:
            previous = CODE / name
            if previous.exists():
                regular(previous)
                shutil.copy2(previous, backup / name)
        if UNIT.exists():
            regular(UNIT)
            shutil.copy2(UNIT, backup / UNIT.name)
    (CODE / MARKER).write_bytes(IDENTITY)
    os.chmod(CODE / MARKER, 0o644)
    for name in FILES:
        atomic_copy(sources / name, CODE / name)
    atomic_copy(sources / UNIT.name, UNIT)
    command("/usr/bin/systemd-analyze", "verify", str(UNIT))
    command("/usr/bin/systemctl", "daemon-reload")
    command("/usr/bin/systemctl", "enable", UNIT.name)
    command("/usr/bin/systemctl", "restart", UNIT.name)
    print(json.dumps({"installed": True, "service": UNIT.name, "code": str(CODE), "public": str(DATA / "public"), "listen": "127.0.0.1:18741", "public_https_enabled": False, "signed_repository_published": False}))


if __name__ == "__main__":
    main()
