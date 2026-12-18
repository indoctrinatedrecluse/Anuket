#!/usr/bin/env python3
"""Tiny local HTTP server used to populate the API Client surface for demos.

Listens on 127.0.0.1:8787 by default and serves a few JSON endpoints that
match the sample API workspace in `examples/demo-workspace/.anuket/api/`:

    GET  /api/v1/health    -> {"status": "ok", ...}
    GET  /api/v1/tasks     -> {"tasks": [...]}  (honours ?limit=N)
    POST /api/v1/projects  -> echoes the created project back with 201

Usage:
    python scripts/demo-api-server.py [--port 8787]
"""

from __future__ import annotations

import argparse
import json
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

TASKS = [
    {"id": 1, "title": "Scan workspace files", "status": "done"},
    {"id": 2, "title": "Write anuket-demo/hello.txt", "status": "done"},
    {"id": 3, "title": "Run approval-gated command", "status": "done"},
    {"id": 4, "title": "Review combined diff", "status": "pending"},
    {"id": 5, "title": "Send API health check", "status": "pending"},
]


class Handler(BaseHTTPRequestHandler):
    server_version = "AnuketDemoAPI/1.0"

    def _send_json(self, status: int, payload: dict) -> None:
        body = json.dumps(payload, indent=2).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("X-Anuket-Demo", "true")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        if parsed.path == "/api/v1/health":
            self._send_json(
                200,
                {
                    "status": "ok",
                    "service": "anuket-demo-api",
                    "version": "1.0.0",
                    "uptime_secs": int(time.time()) % 100000,
                    "features": ["collections", "environments", "history"],
                },
            )
        elif parsed.path == "/api/v1/tasks":
            limit = int(parse_qs(parsed.query).get("limit", ["20"])[0])
            tasks = TASKS[: max(1, min(limit, len(TASKS)))]
            self._send_json(
                200,
                {"count": len(tasks), "tasks": tasks},
            )
        else:
            self._send_json(404, {"error": "not_found", "path": parsed.path})

    def do_POST(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        length = int(self.headers.get("Content-Length", "0") or 0)
        raw = self.rfile.read(length) if length else b"{}"
        try:
            payload = json.loads(raw.decode("utf-8") or "{}")
        except json.JSONDecodeError:
            self._send_json(400, {"error": "invalid_json"})
            return
        if parsed.path == "/api/v1/projects":
            self._send_json(
                201,
                {
                    "id": "prj_anuket_demo",
                    "name": payload.get("name", "untitled"),
                    "language": payload.get("language", "unknown"),
                    "template": payload.get("template", "default"),
                    "created": True,
                },
            )
        else:
            self._send_json(404, {"error": "not_found", "path": parsed.path})

    def log_message(self, fmt: str, *args) -> None:  # noqa: A003
        print(f"[demo-api] {self.address_string()} {fmt % args}", flush=True)


def main() -> None:
    parser = argparse.ArgumentParser(description="Anuket demo API server")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8787)
    args = parser.parse_args()
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    print(f"[demo-api] listening on http://{args.host}:{args.port}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
