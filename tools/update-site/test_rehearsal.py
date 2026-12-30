"""End-to-end TLS checks with no system trust or operator vault."""
import hashlib
import http.client
import json
from pathlib import Path
import ssl
import tempfile
import threading
import unittest

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

from rehearse import LocalRepository, canonical, serve_local


class RehearsalTests(unittest.TestCase):
    def test_signed_chain_and_single_package(self):
        repo = LocalRepository()
        package = b"MZ" + bytes(range(255))
        digest = hashlib.sha256(package).hexdigest()
        with self.assertRaises(ValueError):
            repo.publish(package, "0" * 64, "1.0.1", 1)
        self.assertNotIn(("metadata", "timestamp.json"), repo.files)
        repo.publish(package, digest, "1.0.1", 1)
        with self.assertRaises(ValueError):
            repo.publish(package, digest, "1.0.1", 1)
        root = json.loads(repo.files[("metadata", "1.root.json")])["signed"]
        self.assertEqual(len(root["keys"]), 6)
        self.assertEqual(root["roles"]["root"]["threshold"], 2)
        link = None
        for role, name in (("root", "1.root.json"), ("timestamp", "timestamp.json"),
                           ("snapshot", "1.snapshot.json"), ("targets", "1.targets.json")):
            data = repo.files[("metadata", name)]
            if link is not None:
                self.assertEqual(link["length"], len(data))
                self.assertEqual(link["hashes"]["sha256"], hashlib.sha256(data).hexdigest())
            meta = json.loads(data)
            allowed = root["roles"][role]
            verified = set()
            for sig in meta["signatures"]:
                self.assertIn(sig["keyid"], allowed["keyids"])
                pub = root["keys"][sig["keyid"]]["keyval"]["public"]
                key = Ed25519PublicKey.from_public_bytes(bytes.fromhex(pub))
                key.verify(bytes.fromhex(sig["sig"]), canonical(meta["signed"]))
                verified.add(sig["keyid"])
            self.assertGreaterEqual(len(verified), allowed["threshold"])
            link = next(iter(meta["signed"].get("meta", {}).values()), None)
        target = meta["signed"]["targets"]["releases/windows-x64/stable/1/Setup.exe"]
        self.assertEqual(target["hashes"]["sha256"], digest)
        self.assertEqual(target["custom"]["version"], "1.0.1")
        self.assertEqual(repo.files[("releases", "windows-x64", "stable", "1", digest + ".Setup.exe")], package)

    def test_local_tls_requires_this_ca_and_serves_only_public_data(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            repo = LocalRepository()
            with serve_local(repo, directory) as site:
                thread = threading.Thread(target=site.serve_forever, daemon=True)
                thread.start()
                self.addCleanup(thread.join, 3)
                try:
                    self.assertEqual(site.server_address[0], "127.0.0.1")
                    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
                    bad = http.client.HTTPSConnection(*site.server_address, timeout=4, context=ctx)
                    with self.assertRaises(ssl.SSLCertVerificationError):
                        bad.request("GET", "/healthz")
                    bad.close()
                    ctx.load_verify_locations(cafile=str(directory / "ca.pem"))
                    def get(path):
                        c = http.client.HTTPSConnection(*site.server_address, timeout=4, context=ctx)
                        try:
                            c.request("GET", path)
                            r = c.getresponse()
                            return r.status, r.read()
                        finally:
                            c.close()
                    self.assertEqual(get("/metadata/1.root.json"), (200, repo.files[("metadata", "1.root.json")]))
                    self.assertEqual(get("/ca.pem")[0], 404)
                    self.assertEqual(get("/publish.sha256")[0], 404)
                    self.assertEqual(get("/metadata/2.root.json")[0], 404)
                    self.assertEqual(json.loads(get("/healthz")[1])["publication"], "not_configured")
                    data = b"MZ local-only example"
                    repo.publish(data, hashlib.sha256(data).hexdigest(), "1.0.1", 1)
                    self.assertEqual(json.loads(get("/healthz")[1])["publication"], "timestamp_present")
                    self.assertEqual(get("/metadata/timestamp.json")[0], 200)
                    self.assertFalse(any(b"PRIVATE KEY" in p.read_bytes() for p in directory.iterdir() if p.is_file()))
                finally:
                    site.shutdown()


if __name__ == "__main__":
    unittest.main()
