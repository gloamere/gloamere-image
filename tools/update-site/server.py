#!/usr/bin/env python3
"""Read-only loopback origin for independently signed Gloamere update artifacts."""
from __future__ import annotations

import argparse
import contextlib
import json
import logging
import os
from pathlib import Path
import re
import stat
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote_to_bytes, urlsplit

LOG = logging.getLogger("gloamere-image-updates")
SEGMENT = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}\Z")
CHUNK_BYTES = 64 * 1024
MAX_FILE_BYTES = 4 * 1024 * 1024 * 1024


def public_path(target: str) -> tuple[str, ...]:
    """Reject ambiguity before touching the filesystem, including encoded separators."""
    if len(target) > 4096:
        raise ValueError("path too long")
    if any(ord(character) < 0x21 or ord(character) > 0x7e for character in target) or "?" in target or "#" in target:
        raise ValueError("unsupported path character")
    parsed = urlsplit(target)
    if parsed.scheme or parsed.netloc or parsed.query or parsed.fragment:
        raise ValueError("only an origin-form path is accepted")
    if not target.startswith("/") or target.startswith("//"):
        raise ValueError("invalid origin path")
    try:
        decoded = unquote_to_bytes(parsed.path).decode("ascii", errors="strict")
    except (UnicodeError, ValueError) as error:
        raise ValueError("invalid path encoding") from error
    parts = tuple(decoded[1:].split("/"))
    if any(not SEGMENT.fullmatch(part) or part in (".", "..") for part in parts):
        raise ValueError("invalid path segment")
    # An encoded slash must not create a second interpretation at a proxy or origin.
    if decoded.count("/") != parsed.path.count("/"):
        raise ValueError("encoded path separator")
    return parts


class SafeRoot:
    """Anchor every open to directory descriptors; no symlink is followed at any level."""

    def __init__(self, path: Path):
        if not hasattr(os, "O_NOFOLLOW") or os.open not in os.supports_dir_fd:
            raise RuntimeError("This origin requires Linux O_NOFOLLOW and directory-fd support")
        flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
        current = os.open("/", flags)
        try:
            for component in Path(os.path.abspath(path)).parts[1:]:
                following = os.open(component, flags, dir_fd=current)
                os.close(current)
                current = following
            self.fd = current
        except BaseException:
            os.close(current)
            raise

    def close(self) -> None:
        os.close(self.fd)

    @property
    def publication(self):
        # Presence is not proof of authenticity, freshness or a complete release.
        try:
            stream, size = self.open_file(("metadata", "timestamp.json"))
        except OSError:
            return "not_configured"
        with stream:
            return "timestamp_present" if size else "not_configured"

    def open_file(self, parts: tuple[str, ...]):
        if not parts or any(not SEGMENT.fullmatch(part) or part in (".", "..") for part in parts):
            raise ValueError("invalid public path")
        current = os.dup(self.fd)
        try:
            for component in parts[:-1]:
                following = os.open(component, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=current)
                os.close(current)
                current = following
            fd = os.open(parts[-1], os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK, dir_fd=current)
        finally:
            os.close(current)
        try:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_FILE_BYTES:
                raise OSError("not an admissible regular file")
            return os.fdopen(fd, "rb"), info.st_size
        except BaseException:
            os.close(fd)
            raise


class Origin(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    request_queue_size = 32

    def __init__(self, address, root, *, workers=16):
        if address[0] != "127.0.0.1":
            raise ValueError("The origin must listen only on IPv4 loopback")
        self.root = root
        self.slots = threading.BoundedSemaphore(workers)
        super().__init__(address, Handler)

    def get_request(self):
        request, address = super().get_request()
        request.settimeout(20)
        return request, address

    def process_request(self, request, address):
        if not self.slots.acquire(blocking=False):
            with contextlib.suppress(OSError):
                request.sendall(b"HTTP/1.0 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, address)
        except BaseException:
            self.slots.release()
            raise

    def process_request_thread(self, request, address):
        try:
            super().process_request_thread(request, address)
        finally:
            self.slots.release()


class Handler(BaseHTTPRequestHandler):
    server_version = "GloamereUpdateOrigin/1"
    sys_version = ""

    def log_message(self, fmt, *args):
        # No request URL, query, authorization, or other request headers enter logs.
        return

    def log_request(self, code="-", size="-"):
        LOG.info("status=%s bytes=%s", code, size)

    def end_headers(self):
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'")
        self.send_header("Connection", "close")
        super().end_headers()

    def send_error(self, code, message=None, explain=None):
        if code == 501:
            code, message = 405, "Method Not Allowed"
        if code == 405:
            body = b"Method Not Allowed\n"
            self.send_response(405, "Method Not Allowed")
            self.send_header("Allow", "GET, HEAD")
            self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)
            return
        super().send_error(code, message, explain)

    def _respond(self, head=False):
        try:
            parts = public_path(self.path)
        except ValueError:
            self.send_error(400, "Invalid public path")
            return
        if parts == ("healthz",):
            status = getattr(self.server.root, "publication", "not_configured")
            body = json.dumps({"service": "gloamere-image-updates", "status": "ok",
                               "publication": status}, separators=(",", ":")).encode("ascii")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if not head:
                self.wfile.write(body)
            return
        try:
            stream, size = self.server.root.open_file(parts)
        except (OSError, ValueError):
            self.send_error(404, "Public file not found")
            return
        with stream:
            self.send_response(200)
            self.send_header("Content-Type", "application/json" if parts[-1].endswith(".json") else "application/octet-stream")
            self.send_header("Content-Length", str(size))
            self.send_header("Accept-Ranges", "none")
            if not parts[-1].endswith(".json"):
                self.send_header("Content-Disposition", 'attachment; filename="' + parts[-1] + '"')
            self.end_headers()
            if not head:
                remaining = size
                while remaining:
                    chunk = stream.read(min(CHUNK_BYTES, remaining))
                    if not chunk:
                        return
                    self.wfile.write(chunk)
                    remaining -= len(chunk)

    def do_GET(self):
        self._respond()

    def do_HEAD(self):
        self._respond(head=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--listen", default="127.0.0.1", choices=["127.0.0.1"])
    parser.add_argument("--port", type=int, default=18741)
    options = parser.parse_args()
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(message)s")
    root = SafeRoot(options.root)
    try:
        with Origin((options.listen, options.port), root) as server:
            LOG.info("listening on IPv4 loopback port %d; %s", server.server_port, root.publication)
            try:
                server.serve_forever(poll_interval=0.5)
            except KeyboardInterrupt:
                pass
    finally:
        root.close()


if __name__ == "__main__":
    main()
