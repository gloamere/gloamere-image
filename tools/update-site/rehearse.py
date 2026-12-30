"""Single-use loopback HTTPS repository. Never imports or persists a release key.

Run from an operator terminal with a *new* output directory. Compile the public
test inputs into the source-version installer only. After checking the target
installer write its exact SHA-256 to publish.sha256 in the output directory.
The server signs once, accepts no HTTP writes and exits on a local stop file.
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import importlib.util
import io
import ipaddress
import json
import os
from pathlib import Path
import re
import ssl
import tempfile
import threading
import time

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization as ser
from cryptography.hazmat.primitives.asymmetric import ec, ed25519
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

from server import Origin

# Share the operator tool's restricted TUF JSON encoding, never its vault.
_spec = importlib.util.spec_from_file_location(
    "provision_keys", Path(__file__).resolve().parents[1] / "release-key-provisioner/provision_keys.py")
_format = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_format)
canonical = _format.canonical
LIMIT = 64 * 1024 * 1024


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def role_header(role: str) -> dict:
    now = dt.datetime.now(dt.timezone.utc).replace(microsecond=0)
    return {"_type": role, "version": 1, "spec_version": "1.0.0",
            "issued": _format.utc(now), "expires": _format.utc(now + dt.timedelta(hours=24))}


class LocalRepository:
    def __init__(self):
        self._keys = {}
        self.publication = "not_configured"
        self.requests = []
        root = dict(role_header("root"), consistent_snapshot=True, keys={}, roles={})
        for role, labels in _format.ROLES.items():
            ids = []
            for _ in labels:
                key = ed25519.Ed25519PrivateKey.generate()
                public = {"keytype": "ed25519", "scheme": "ed25519",
                          "keyval": {"public": key.public_key().public_bytes_raw().hex()}}
                kid = digest(canonical(public))
                root["keys"][kid] = public
                self._keys.setdefault(role, []).append((kid, key))
                ids.append(kid)
            root["roles"][role] = {"keyids": ids, "threshold": 2 if role == "root" else 1}
        self.files = {("metadata", "1.root.json"): self._sign(root)}

    def _sign(self, body):
        return canonical({"signed": body, "signatures": [
            {"keyid": kid, "sig": key.sign(canonical(body)).hex()}
            for kid, key in self._keys.pop(body["_type"])]})

    def publish(self, package: bytes, sha256: str, version: str, release: int):
        if (not self._keys or not package.startswith(b"MZ") or len(package) > LIMIT
                or digest(package) != sha256 or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version)
                or not 1 <= release <= 1_000_000_000):
            raise ValueError("Refusing repeated or mismatched local release")
        parent = ("releases", "windows-x64", "stable", str(release))
        custom = {"product": "gloamere-image", "kind": "app", "version": version, "release_id": release,
                  "channel": "stable", "platform": "windows-x64", "install_scope": "current-user",
                  "min_updater_protocol": 1, "min_launcher_protocol": 1, "settings_compat": [1],
                  "ai_worker_protocol": 1, "rollout_percent": 100, "rollout_seed": "local-rehearsal"}
        target = {"length": len(package), "hashes": {"sha256": sha256}, "custom": custom}
        targets = self._sign(dict(role_header("targets"), targets={"/".join(parent + ("Setup.exe",)): target}))

        def link(name, data):
            return {name: {"length": len(data), "version": 1, "hashes": {"sha256": digest(data)}}}

        snapshot = self._sign(dict(role_header("snapshot"), meta=link("targets.json", targets)))
        stamp = self._sign(dict(role_header("timestamp"), meta=link("snapshot.json", snapshot)))
        self.files = {**self.files, parent + (sha256 + ".Setup.exe",): package,
                      ("metadata", "1.targets.json"): targets, ("metadata", "1.snapshot.json"): snapshot,
                      ("metadata", "timestamp.json"): stamp}
        self.publication = "timestamp_present"

    def open_file(self, parts):
        data = self.files.get(parts)
        if data is None:
            raise FileNotFoundError()
        self.requests.append({"time": _format.utc(dt.datetime.now(dt.timezone.utc)),
                              "file": "/".join(parts), "bytes": len(data)})
        return io.BytesIO(data), len(data)


def _tls(directory):
    now = dt.datetime.now(dt.timezone.utc)
    issuer = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Gloamere loopback rehearsal")])
    ca_key = ec.generate_private_key(ec.SECP256R1())
    leaf_key = ec.generate_private_key(ec.SECP256R1())

    def certificate(key, name, ca):
        return (x509.CertificateBuilder().issuer_name(issuer).subject_name(name)
                .public_key(key.public_key()).serial_number(x509.random_serial_number())
                .not_valid_before(now - dt.timedelta(minutes=1)).not_valid_after(now + dt.timedelta(hours=24))
                .add_extension(x509.BasicConstraints(ca, 0 if ca else None), critical=True)
                .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
                .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(ca_key.public_key()), critical=False)
                .add_extension(x509.KeyUsage(not ca, False, False, False, False, ca, ca, False, False), critical=True))

    ca = certificate(ca_key, issuer, True).sign(ca_key, hashes.SHA256())
    address = ipaddress.ip_address("127.0.0.1")
    leaf = (certificate(leaf_key, x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, str(address))]), False)
            .add_extension(x509.SubjectAlternativeName([x509.IPAddress(address)]), critical=False)
            .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
            .sign(ca_key, hashes.SHA256()))
    (directory / "ca.pem").write_bytes(ca.public_bytes(ser.Encoding.PEM))
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    # Python's TLS loader requires a path. Only an encrypted disposable leaf
    # exists for this call. The CA signing key never leaves the process.
    password = os.urandom(32).hex().encode("ascii")
    with tempfile.NamedTemporaryFile(dir=directory, delete_on_close=False) as scratch:
        scratch.write(leaf.public_bytes(ser.Encoding.PEM))
        scratch.write(leaf_key.private_bytes(ser.Encoding.PEM, ser.PrivateFormat.PKCS8,
                                             ser.BestAvailableEncryption(password)))
        scratch.close()
        context.load_cert_chain(scratch.name, password=password)
    return context


class LocalOrigin(Origin):
    def handle_error(self, request, client_address):
        # Clients without this temporary CA are expected to abort the handshake.
        import sys
        if not isinstance(sys.exception(), (ssl.SSLError, ConnectionError)):
            super().handle_error(request, client_address)


def serve_local(repo, directory):
    tls = _tls(directory)
    site = LocalOrigin(("127.0.0.1", 0), repo)
    try:
        site.socket = tls.wrap_socket(site.socket, server_side=True, do_handshake_on_connect=False)
        root = repo.files[("metadata", "1.root.json")]
        bundle = _format.public_bundle(root)
        bundle["repository_origin"] = "https://127.0.0.1:" + str(site.server_port)
        (directory / "root.json").write_bytes(root)
        (directory / "public-bundle.json").write_bytes(canonical(bundle))
        return site
    except BaseException:
        site.server_close()
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--installer", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--release", type=int, required=True)
    args = parser.parse_args()
    directory = args.output.resolve()
    directory.mkdir(mode=0o700, exist_ok=False)
    repo = LocalRepository()
    with serve_local(repo, directory) as site:
        print("Loopback HTTPS ready", site.server_address, "PID", os.getpid(), flush=True)
        shutdown = time.monotonic() + 23 * 3600
        worker = threading.Thread(target=site.serve_forever, daemon=True)
        worker.start()
        seen = 0
        try:
            while time.monotonic() < shutdown and not (directory / "stop").exists():
                trigger = directory / "publish.sha256"
                if repo.publication == "not_configured" and trigger.is_file():
                    if trigger.stat().st_size > 68 or args.installer.stat().st_size > LIMIT:
                        raise ValueError("Oversized input")
                    pin = trigger.read_text("ascii").strip()
                    report = json.loads(args.installer.with_name("installer-build.json").read_bytes())
                    if (report["version"] != args.version or report["product"] != "gloamere-image"
                            or report["artifact"] != args.installer.name or report["sha256"] != pin
                            or report["size_bytes"] != args.installer.stat().st_size):
                        raise ValueError("Release differs from the installer build report")
                    with args.installer.open("rb") as stream:
                        repo.publish(stream.read(LIMIT + 1), pin, args.version, args.release)
                    for parts, data in repo.files.items():
                        if parts[0] == "metadata":
                            (directory / parts[-1]).write_bytes(data)
                    print("Signed local release", args.version, pin, flush=True)
                while seen < len(repo.requests):
                    print(json.dumps(repo.requests[seen]), flush=True)
                    seen += 1
                time.sleep(0.25)
        finally:
            site.shutdown()
            worker.join(timeout=5)
    print("Loopback HTTPS stopped", flush=True)


if __name__ == "__main__":
    main()
