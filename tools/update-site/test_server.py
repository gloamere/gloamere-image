import contextlib
import http.client
import io
import json
import os
from pathlib import Path
import tempfile
import threading
import unittest

from server import Origin, SafeRoot, public_path


class Paths(unittest.TestCase):
    def test_public_names_and_nested_tuf_metadata(self):
        self.assertEqual(public_path("/metadata/1.root.json"), ("metadata", "1.root.json"))
        self.assertEqual(public_path("/targets/gloamere-image-0.7.0-Setup.exe"), ("targets", "gloamere-image-0.7.0-Setup.exe"))

    def test_rejects_traversal_absolute_paths_hidden_files_and_encoding_ambiguity(self):
        for path in ["/", "//evil/root.json", "/../secret", "/a/../../b", "/.key", "/a//b", "/a/", "/a\\b", "/%2e%2e/secret", "/a%2fb", "/a%5cb", "/%252e%252e/secret", "/%00secret", "/%zz", "/%ff", "/%E4%B8%AD", "/a?token=private", "/a?", "/a#", "http://evil/a", "/a\n", "/a\t", "/ a", "/" + "x" * 201]:
            with self.subTest(path=path), self.assertRaises(ValueError):
                public_path(path)


class FakeRoot:
    def __init__(self):
        self.opens = []

    def open_file(self, parts):
        self.opens.append(parts)
        if parts == ("metadata", "root.json"):
            return io.BytesIO(b'{"signed":"fixture only"}'), 25
        raise FileNotFoundError()


class HttpBehavior(unittest.TestCase):
    def setUp(self):
        self.root = FakeRoot()
        self.server = Origin(("127.0.0.1", 0), self.root)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)

    def request(self, method, path):
        connection = http.client.HTTPConnection("127.0.0.1", self.server.server_port, timeout=5)
        connection.request(method, path)
        response = connection.getresponse()
        body = response.read()
        headers = dict(response.getheaders())
        status = response.status
        connection.close()
        return status, headers, body

    def test_health_is_readiness_honest_and_head_has_no_body(self):
        status, headers, body = self.request("GET", "/healthz")
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(body)["publication"], "not_configured")
        self.assertEqual(headers["Cache-Control"], "no-store")
        status, head_headers, body = self.request("HEAD", "/healthz")
        self.assertEqual(status, 200)
        self.assertEqual(body, b"")
        self.assertEqual(head_headers["Content-Length"], headers["Content-Length"])
        self.assertEqual(self.root.opens, [])

    def test_get_and_head_read_only_the_named_public_file(self):
        status, headers, body = self.request("GET", "/metadata/root.json")
        self.assertEqual(status, 200)
        self.assertEqual(body, b'{"signed":"fixture only"}')
        self.assertEqual(headers["X-Content-Type-Options"], "nosniff")
        self.assertEqual(self.request("HEAD", "/metadata/root.json")[2], b"")
        self.assertEqual(self.root.opens, [("metadata", "root.json")] * 2)

    def test_rejects_every_write_method_without_touching_public_files(self):
        for method in ["POST", "PUT", "PATCH", "DELETE", "TRACE", "CONNECT", "OPTIONS", "BOGUS"]:
            with self.subTest(method=method):
                status, headers, _ = self.request(method, "/metadata/root.json")
                self.assertEqual(status, 405)
                self.assertEqual(headers["Allow"], "GET, HEAD")
        self.assertEqual(self.root.opens, [])

    def test_invalid_paths_and_missing_files_never_become_indexes(self):
        for path, expected in [("/", 400), ("/%2e%2e/secret", 400), ("/metadata", 404), ("/missing.json", 404), ("/healthz?token=ignored", 400)]:
            self.assertEqual(self.request("GET", path)[0], expected)

    def test_origin_cannot_be_bound_to_a_public_interface(self):
        with self.assertRaises(ValueError):
            Origin(("0.0.0.0", 0), self.root)


LINUX_FD = hasattr(os, "O_NOFOLLOW") and os.open in os.supports_dir_fd


@unittest.skipUnless(LINUX_FD, "requires Linux directory-fd and O_NOFOLLOW semantics")
class FilesystemBoundaries(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.base = Path(self.temp.name)
        self.public = self.base / "public"
        self.public.mkdir()
        (self.public / "metadata").mkdir()
        (self.public / "metadata" / "root.json").write_bytes(b"public test fixture")
        self.root = SafeRoot(self.public)

    def tearDown(self):
        self.root.close()
        self.temp.cleanup()

    def test_reads_public_regular_files_and_reports_bound_length(self):
        stream, size = self.root.open_file(("metadata", "root.json"))
        with stream:
            self.assertEqual(stream.read(), b"public test fixture")
        self.assertEqual(size, len(b"public test fixture"))

    def test_refuses_symlink_file_and_symlink_directory(self):
        outside = self.base / "outside"
        outside.mkdir()
        (outside / "secret.json").write_bytes(b"not public")
        (self.public / "link.json").symlink_to(outside / "secret.json")
        (self.public / "outside").symlink_to(outside, target_is_directory=True)
        for path in [("link.json",), ("outside", "secret.json")]:
            with self.assertRaises(OSError):
                self.root.open_file(path)

    def test_refuses_symlink_root_and_non_regular_files(self):
        alias = self.base / "alias"
        alias.symlink_to(self.public, target_is_directory=True)
        with self.assertRaises(OSError):
            SafeRoot(alias)
        os.mkfifo(self.public / "pipe")
        with self.assertRaises(OSError):
            self.root.open_file(("pipe",))
        with self.assertRaises(OSError):
            self.root.open_file(("metadata",))

    def test_directory_descriptor_survives_a_path_replacement_without_escape(self):
        renamed = self.base / "retained-public"
        self.public.rename(renamed)
        self.public.symlink_to(self.base, target_is_directory=True)
        stream, _ = self.root.open_file(("metadata", "root.json"))
        with stream:
            self.assertEqual(stream.read(), b"public test fixture")
        self.public.unlink()
        renamed.rename(self.public)


if __name__ == "__main__":
    unittest.main()
