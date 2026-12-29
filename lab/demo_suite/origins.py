"""Local HTTPS origin handlers and SQLite action store for the Nearnet demo."""

from __future__ import annotations

import base64
import contextlib
import json
import queue
import sqlite3
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler
from pathlib import Path
from typing import Any, cast

from _shared.browser import count

from .vault_cli import AUDIENCE, CORS_ORIGIN, run_vault


def _server(handler: BaseHTTPRequestHandler) -> Any:
    return cast(Any, handler.server)


EXPOSE_HEADERS = (
    "X-Nearnet-Source, X-Nearnet-Status, X-Nearnet-Age, X-Nearnet-Version, X-Nearnet-Bundle, "
    "X-Nearnet-Publisher, X-Nearnet-Expires-In, X-Nearnet-Archive-Kind, "
    "X-Nearnet-Carriage-Hops, X-Nearnet-Carriage-Bytes, X-Nearnet-Reason, "
    "ETag, Cache-Control, Vary"
)


def send_cors(handler: BaseHTTPRequestHandler) -> None:
    handler.send_header("Access-Control-Allow-Origin", CORS_ORIGIN)
    handler.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
    handler.send_header("Access-Control-Allow-Headers", "Content-Type, X-Theme, If-None-Match, Authorization")
    handler.send_header("Access-Control-Expose-Headers", EXPOSE_HEADERS)


def _reply_bytes(
    handler: BaseHTTPRequestHandler,
    code: int,
    body: bytes,
    content_type: str,
    headers: dict[str, str] | None = None,
    *,
    cors: bool = True,
) -> None:
    handler.send_response(code)
    if cors:
        send_cors(handler)
    handler.send_header("Content-Type", content_type)
    handler.send_header("Content-Length", str(len(body)))
    for k, v in (headers or {}).items():
        handler.send_header(k, v)
    handler.end_headers()
    if body:
        handler.wfile.write(body)


def _reply_json(
    handler: BaseHTTPRequestHandler,
    code: int,
    data: dict[str, Any],
    *,
    cors: bool = False,
    extra_headers: dict[str, str] | None = None,
) -> None:
    headers = {"Cache-Control": "no-store", **(extra_headers or {})}
    _reply_bytes(handler, code, json.dumps(data).encode(), "application/json", headers, cors=cors)


def _send_options(handler: BaseHTTPRequestHandler) -> None:
    handler.send_response(204)
    send_cors(handler)
    handler.end_headers()


def _read_json_body(handler: BaseHTTPRequestHandler) -> dict[str, Any]:
    length = int(handler.headers.get("Content-Length", "0"))
    return json.loads(handler.rfile.read(length).decode() or "{}")


def _is_trusted_json_post(handler: BaseHTTPRequestHandler) -> bool:
    return handler.headers.get("Origin") == CORS_ORIGIN and handler.headers.get_content_type() == "application/json"


def init_action_db(db_path: Path) -> None:
    """Create the Earth origin SQLite idempotency/revision table."""
    with contextlib.closing(sqlite3.connect(db_path)) as db:
        db.execute("CREATE TABLE actions(seq INTEGER PRIMARY KEY, id TEXT UNIQUE, intent TEXT)")


def _process_action_request(server: Any, req: dict[str, Any], *, lookup: bool) -> tuple[int, dict[str, Any], bool]:
    action_id = req.get("action_id", "")
    expected_rev = req.get("expected_revision")
    drop_ack = bool(req.get("drop_ack", False))

    if (
        not isinstance(action_id, str)
        or not action_id.strip()
        or len(action_id.encode()) > 128
        or not isinstance(req.get("payload"), dict)
        or (expected_rev is not None and (type(expected_rev) is not int or expected_rev < 0))
    ):
        return 400, {"ok": False, "error": "invalid_action"}, False

    intent = json.dumps([req["payload"], expected_rev], sort_keys=True, allow_nan=False)
    with server.action_lock, contextlib.closing(sqlite3.connect(server.action_db)) as db:
        if not lookup:
            server.mutation_requests += 1
        if server.fail_next_action:
            server.fail_next_action = False
            return 503, {"ok": False, "error": "transient_origin_error"}, False
        if server.wrong_receipt:
            return 200, {"ok": True, "action_id": "unrelated-action", "commit_seq": 7, "revision": 7}, False

        db.execute("BEGIN" if lookup else "BEGIN IMMEDIATE")
        row = db.execute("SELECT intent, seq FROM actions WHERE id=?", (action_id,)).fetchone()
        revision = db.execute("SELECT COALESCE(MAX(seq),0) FROM actions").fetchone()[0]
        if row:
            if row[0] != intent:
                return 409, {"ok": False, "action_id": action_id, "error": "idempotency_conflict"}, False
            return (
                200,
                {
                    "ok": True,
                    "action_id": action_id,
                    "commit_seq": row[1],
                    "revision": row[1],
                    "deduplicated": True,
                    "total_commits": revision,
                },
                False,
            )
        if lookup:
            return 404, {"ok": False, "action_id": action_id, "error": "unknown"}, False
        if expected_rev is not None and expected_rev != revision:
            return (
                409,
                {
                    "ok": False,
                    "action_id": action_id,
                    "error": "revision_conflict",
                    "current_revision": revision,
                    "total_commits": revision,
                },
                False,
            )

        seq = revision + 1
        db.execute("INSERT INTO actions(seq,id,intent) VALUES (?,?,?)", (seq, action_id, intent))
        db.commit()
        server.total_commits = seq
        receipt = {
            "ok": True,
            "action_id": action_id,
            "commit_seq": seq,
            "revision": seq,
            "deduplicated": False,
            "total_commits": seq,
        }
        return 200, receipt, drop_ack


class EarthOrigin(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_OPTIONS(self) -> None:
        _send_options(self)

    def do_GET(self) -> None:
        srv = _server(self)
        parsed = urllib.parse.urlsplit(self.path)
        path = parsed.path
        qs = urllib.parse.parse_qs(parsed.query)
        docs = srv.docs_by_path

        if path == "/" or path == "/docs/index" or path in docs:
            doc = docs["/docs/index"] if path == "/" else docs[path]
            _reply_bytes(
                self,
                200,
                doc["body_html"].encode(),
                "text/html; charset=utf-8",
                {"Cache-Control": doc["cache_control"], "ETag": doc["etag"]},
            )
            return

        if path == "/media/orbital-map.svg":
            _reply_bytes(
                self,
                200,
                srv.svg_bytes,
                "image/svg+xml",
                {"Cache-Control": f"public, max-age={getattr(srv, 'media_max_age_s', 300)}", "ETag": '"media-svg-v1"'},
            )
            return

        if path == "/media/telemetry-chart.png":
            _reply_bytes(
                self,
                200,
                srv.png_bytes,
                "image/png",
                {"Cache-Control": f"public, max-age={getattr(srv, 'media_max_age_s', 300)}", "ETag": '"media-png-v1"'},
            )
            return

        if path == "/search":
            q = qs.get("q", [""])[0].strip().lower()
            hits = [
                {"origin": "earth.test", "path": d["path"], "title": d["title"], "snippet": d["summary"]}
                for d in docs.values()
                if not q or q in f"{d['title']} {d['summary']} {d['body_html']}".lower()
            ]
            _reply_json(self, 200, {"query": q, "hits": hits}, cors=True)
            return

        if path == "/checkout":
            body = (
                b"<h1>Solar Panel Checkout</h1>"
                b"<p>Simulated order page. Submit an idempotent order to test lost confirmations.</p>"
            )
            _reply_bytes(self, 200, body, "text/html; charset=utf-8", {"Cache-Control": "no-store"})
            return

        if path == "/nonce":
            body = (
                "<h1>Live Earth Ticker</h1>"
                "<p>Like a live sports score or clock, this always needs a fresh reply from Earth.</p>"
                f'<p id="nonce-val">{srv.secret}</p>'
            ).encode()
            _reply_bytes(self, 200, body, "text/html; charset=utf-8", {"Cache-Control": "no-store"})
            return

        if path == "/private-feed":
            body = (
                "<article>"
                "<h1>Personal Inbox</h1>"
                "<p>Private to your account (never stored in the shared Mars archive).</p>"
                f'<p>Message ID: <code id="acct-rec">{srv.private_content}</code></p></article>'
            ).encode()
            _reply_bytes(self, 200, body, "text/html; charset=utf-8", {"Cache-Control": "private, no-store"})
            return

        if path == "/untrusted-probe":
            body = (
                b'<img src="x" onerror="window.__inertBroken=1">'
                b"<script>window.__inertBroken=2</script>"
                b'<a href="javascript:window.__inertBroken=3">blocked</a>'
                b'<p id="inert-safe-text">generic-inert-ok</p>'
            )
            _reply_bytes(self, 200, body, "text/html; charset=utf-8", {"Cache-Control": "no-store"})
            return

        if path == "/variant":
            theme = self.headers.get("X-Theme", "default")
            _reply_bytes(
                self,
                200,
                f"variant-theme:{theme}".encode(),
                "text/plain; charset=utf-8",
                {"Cache-Control": "public, max-age=120", "Vary": "X-Theme", "ETag": f'"var-{theme}"'},
            )
            return

        if path == "/etag-doc":
            etag = srv.etag_value
            if self.headers.get("If-None-Match", "") == etag:
                self.send_response(304)
                send_cors(self)
                self.send_header("ETag", etag)
                self.send_header("Cache-Control", srv.etag_cache_control)
                self.end_headers()
                return
            _reply_bytes(
                self,
                200,
                srv.etag_body.encode(),
                "text/plain; charset=utf-8",
                {"Cache-Control": srv.etag_cache_control, "ETag": etag},
            )
            return

        _reply_bytes(self, 404, b"not found", "text/plain", {"Cache-Control": "no-store"})

    def do_POST(self) -> None:
        if not _is_trusted_json_post(self):
            self.send_error(403)
            return
        if self.path not in ("/api/actions", "/api/actions/status"):
            _reply_bytes(self, 404, b'{"error":"not_found"}', "application/json")
            return
        req = _read_json_body(self)
        status, payload, drop_ack = _process_action_request(_server(self), req, lookup=self.path.endswith("/status"))
        if drop_ack:
            # Origin has durably committed the mutation, but drops the socket before sending the HTTP reply.
            try:
                self.connection.shutdown(2)
            except OSError:
                pass
            self.connection.close()
            return
        _reply_json(self, status, payload, cors=True)


class GlobalNoMirrorOrigin(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_OPTIONS(self) -> None:
        _send_options(self)

    def do_GET(self) -> None:
        srv = _server(self)
        info = srv.info
        body = f"<h1>{info['title']}</h1><p>{info['notice']}</p><p>Token: <code>{srv.beacon_token}</code></p>".encode()
        _reply_bytes(self, 200, body, "text/html; charset=utf-8", {"Cache-Control": "no-store"})


class EarthOnlyOrigin(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_GET(self) -> None:
        info = _server(self).info
        body = f"<h1>{info['title']}</h1><p>{info['notice']}</p>".encode()
        _reply_bytes(self, 200, body, "text/html; charset=utf-8", {"Cache-Control": "no-store"})


class MarsLocalOrigin(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_OPTIONS(self) -> None:
        _send_options(self)

    def do_GET(self) -> None:
        srv = _server(self)
        m = srv.info
        body = (
            f"<h1>{m['service_name']}</h1>"
            "<p>Hosted directly on Mars, so this page stays instant even when Earth is "
            "completely unreachable (0 interplanetary bytes).</p>"
            f'<p>Status: <strong id="mars-status">{m["status"]}</strong> | '
            f"Region: <code>{m['region']}</code> | Authority: <code>{m['authority_scope']}</code> | "
            f"Clock: <code>{m['clock_status']}</code> | "
            f'Local Writes: <span id="mars-writes">{srv.local_writes}</span></p>'
        ).encode()
        _reply_bytes(self, 200, body, "text/html; charset=utf-8", {"Cache-Control": "no-store"})

    def do_POST(self) -> None:
        if self.path == "/local-log":
            srv = _server(self)
            length = int(self.headers.get("Content-Length", "0"))
            _ = self.rfile.read(length)
            srv.local_writes += 1
            _reply_json(self, 200, {"ok": True, "local_writes": srv.local_writes}, cors=True)
            return
        _reply_bytes(self, 404, b"", "text/plain")


class ArchiveOrigin(BaseHTTPRequestHandler):
    """Explicit authorized labeled archive backed by live 3-process Rust carriage
    (for live-delivered paths) and a separate pre-provisioned standalone `vault` CLI
    store (explicitly labeled as seeded fixtures).
    """

    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_OPTIONS(self) -> None:
        _send_options(self)

    def _now(self) -> int:
        override = _server(self).clock_override
        return int(override) if override is not None else int(time.time())

    def _handle_search(self, qs: dict[str, list[str]]) -> None:
        srv = _server(self)
        q = qs.get("q", [""])[0]
        now = self._now()
        try:
            res = run_vault(
                srv.vault_dir,
                "search",
                f"--q={q}",
                audience=AUDIENCE,
                now=str(now),
                uncertainty=str(srv.clock_uncertainty_s),
            )
        except RuntimeError:
            _reply_json(self, 400, {"ok": False, "error": "invalid_search_query", "hits": []}, cors=True)
            return
        # Rust `vault search` enforces Vary exclusion on unkeyed search queries.
        seeded_hits = [{**h, "archive_kind": "seeded_fixture"} for h in res.get("hits", [])]
        live: Any = getattr(srv, "live_archive", None)
        live_hits = (
            live.search(q, audience=AUDIENCE, now=now, uncertainty=srv.clock_uncertainty_s) if live is not None else []
        )
        res["hits"] = seeded_hits + live_hits
        res["seeded_count"] = len(seeded_hits)
        res["live_count"] = len(live_hits)
        _reply_json(self, 200, res, cors=True)

    def _handle_snapshot(self, rest: str) -> None:
        srv = _server(self)
        if "/" not in rest:
            _reply_bytes(self, 400, b"", "text/plain")
            return
        origin, doc_path = rest.split("/", 1)
        doc_path = "/" + doc_path
        hdrs = {"X-Theme": self.headers["X-Theme"]} if "X-Theme" in self.headers else {}
        now = self._now()
        live: Any = getattr(srv, "live_archive", None)
        is_live = live is not None and live.manages(origin, doc_path)

        if is_live:
            res = live.query(
                origin, doc_path, audience=AUDIENCE, now=now, uncertainty=srv.clock_uncertainty_s, headers=hdrs
            )
        else:
            res = run_vault(
                srv.vault_dir,
                "query",
                origin=origin,
                path=doc_path,
                audience=AUDIENCE,
                now=str(now),
                uncertainty=str(srv.clock_uncertainty_s),
                headers_json=json.dumps(hdrs),
            )

        archive_kind = "live_carriage" if is_live else "seeded_fixture"
        if not res.get("allowed"):
            st = res.get("status", "miss")
            code = 403 if "denied" in st else 410 if st in ("expired", "revoked", "uncertain_clock") else 404
            extra = {
                "X-Nearnet-Source": f"live-carriage-{st}" if is_live else f"archive-{st}",
                "X-Nearnet-Status": str(st),
                "X-Nearnet-Archive-Kind": archive_kind,
            }
            if is_live:
                extra["X-Nearnet-Carriage-Hops"] = "earth -> relay -> mars (pinned mTLS)"
            if res.get("reason"):
                extra["X-Nearnet-Reason"] = str(res["reason"])
            _reply_json(self, code, {**res, "archive_kind": archive_kind}, cors=True, extra_headers=extra)
            return

        body = (
            base64.b64decode(res["body_b64"])
            if res.get("body_b64") is not None
            else (res.get("body_utf8") or "").encode()
        )
        headers = {
            "Cache-Control": "no-store",
            "X-Nearnet-Source": "live_carriage_replica" if is_live else "authorized_archive",
            "X-Nearnet-Archive-Kind": archive_kind,
            "X-Nearnet-Age": str(res.get("age_s", 0)),
            "X-Nearnet-Expires-In": str(res.get("remaining_s", 0)),
            "X-Nearnet-Version": str(res.get("version", 0)),
            "X-Nearnet-Bundle": str(res.get("bundle_id", "")),
            "X-Nearnet-Publisher": f"{res.get('publisher_id', '')} ({res.get('publisher_key_fp', '')})",
        }
        if is_live:
            st_live = live.status(now=now, uncertainty=srv.clock_uncertainty_s)
            headers["X-Nearnet-Carriage-Hops"] = "earth -> relay -> mars (pinned mTLS)"
            headers["X-Nearnet-Carriage-Bytes"] = str(st_live["relay_to_mars_bytes"])
        if res.get("etag"):
            headers["ETag"] = res["etag"]
        _reply_bytes(self, 200, body, res.get("content_type") or "application/octet-stream", headers)

    def do_GET(self) -> None:
        parsed = urllib.parse.urlsplit(self.path)
        if parsed.path == "/search":
            self._handle_search(urllib.parse.parse_qs(parsed.query))
            return
        if parsed.path.startswith("/snapshot/"):
            self._handle_snapshot(parsed.path[len("/snapshot/") :])
            return
        _reply_bytes(self, 404, b"", "text/plain")


class HopStream:
    """Fan out live gateway events without waiting for slow browser tabs."""

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.clients: set[queue.Queue[bytes]] = set()

    def publish(self, hop: str, line: str) -> None:
        start, duration, reverse = line.split()
        self.emit([hop, int(start), int(duration), reverse == "true"])

    def emit(self, payload: object) -> None:
        event = json.dumps(payload)
        with self.lock:
            for client in self.clients:
                with contextlib.suppress(queue.Full):
                    client.put_nowait(f"data: {event}\n\n".encode())

    def serve(self, handler: BaseHTTPRequestHandler) -> None:
        client: queue.Queue[bytes] = queue.Queue(maxsize=128)
        with self.lock:
            self.clients.add(client)
        try:
            handler.send_response(200)
            handler.send_header("Content-Type", "text/event-stream")
            handler.send_header("Cache-Control", "no-store")
            handler.end_headers()
            handler.wfile.write(b"retry: 300\n\n")
            while True:
                try:
                    data = client.get(timeout=15)
                except queue.Empty:
                    data = b": heartbeat\n\n"
                handler.wfile.write(data)
        finally:
            with self.lock:
                self.clients.discard(client)


class ConsoleOrigin(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        return

    def do_GET(self) -> None:
        path = urllib.parse.urlsplit(self.path).path
        static = _server(self).console_assets.get(path)
        if static is not None:
            body, content_type = static
            _reply_bytes(self, 200, body, content_type, {"Cache-Control": "no-store"}, cors=False)
            return

        if path == "/api/hops":
            _server(self).hops.serve(self)
            return

        if path == "/api/telemetry":
            srv = _server(self)
            root = srv.root
            telemetry = {
                "mars_bytes": count(root / "mars/bytes"),
                "mars_chunks": count(root / "mars/chunks"),
                "relay_bytes": count(root / "relay/bytes"),
                "relay_chunks": count(root / "relay/chunks"),
                "link_up": not (root / "relay/down").exists(),
                "delay_us": srv.delay_us,
            }
            live: Any = getattr(srv, "live_archive", None)
            if live is not None:
                archive_srv = getattr(srv, "archive_srv", None)
                now_override = getattr(archive_srv, "clock_override", None)
                uncertainty = getattr(archive_srv, "clock_uncertainty_s", 5)
                st = live.status(now=now_override, uncertainty=uncertainty)
                telemetry.update(
                    {
                        "carriage_earth_to_relay_bytes": st["earth_to_relay_bytes"],
                        "carriage_relay_to_mars_bytes": st["relay_to_mars_bytes"],
                        "carriage_total_bytes": st["total_carriage_bytes"],
                        "carriage_relay_queued_items": st["relay_queue_for_mars"]["items"],
                        "carriage_relay_queued_bytes": st["relay_queue_for_mars"]["bytes"],
                        "carriage_mars_doc_status": st["mars_doc_status"]["status"],
                    }
                )
            _reply_json(self, 200, telemetry)
            return

        if path == "/api/carriage/status":
            srv = _server(self)
            archive_srv = getattr(srv, "archive_srv", None)
            now_override = getattr(archive_srv, "clock_override", None)
            uncertainty = getattr(archive_srv, "clock_uncertainty_s", 5)
            _reply_json(self, 200, srv.live_archive.status(now=now_override, uncertainty=uncertainty))
            return

        if path == "/api/actions":
            _reply_json(self, 200, run_vault(_server(self).vault_dir, "action-list"))
            return

        _reply_json(self, 404, {"error": "not_found"})

    def do_POST(self) -> None:
        if not _is_trusted_json_post(self):
            self.send_error(403)
            return
        srv = _server(self)
        path = urllib.parse.urlsplit(self.path).path
        req = _read_json_body(self)

        if path == "/api/link":
            carriage_st = srv.set_link(bool(req.get("up", True)))
            _reply_json(
                self, 200, {"ok": True, "link_up": not (srv.root / "relay/down").exists(), "carriage": carriage_st}
            )
            return

        if path == "/api/carriage/deliver":
            res = srv.live_archive.deliver()
            _reply_json(self, 200 if res.get("ok") else 409, res)
            return

        if path == "/api/carriage/revoke":
            reason = str(req.get("reason") or "errata_withdrawal_while_disconnected")
            res = srv.live_archive.revoke(reason=reason)
            _reply_json(self, 200 if res.get("ok") else 409, res)
            return

        if path == "/api/action/create":
            args = [
                "action-create",
                "--id",
                req["action_id"],
                "--origin",
                req.get("origin", "earth.test"),
                "--path",
                req.get("path", "/api/actions"),
                "--payload",
                json.dumps(req.get("payload", {})),
            ]
            if req.get("expected_revision") is not None:
                args += ["--expected-rev", str(req["expected_revision"])]
            res = run_vault(srv.vault_dir, *args, check=False)
            _reply_json(self, 409 if "error" in res else 200, res)
            return

        if path == "/api/action/transition":
            args = ["action-transition", "--id", req["action_id"], "--to", req["to"], "--note", req.get("note", "")]
            if req.get("commit_seq") is not None:
                args += ["--commit-seq", str(req["commit_seq"])]
            if req.get("committed_rev") is not None:
                args += ["--committed-rev", str(req["committed_rev"])]
            if req.get("deduplicated"):
                args += ["--deduplicated", "true"]
            if req.get("conflict_reason"):
                args += ["--conflict-reason", req["conflict_reason"]]
            res = run_vault(srv.vault_dir, *args, check=False)
            code = 200 if res.get("ok", True) and "error" not in res else 409
            _reply_json(self, code, res)
            return

        _reply_json(self, 404, {"error": "not_found"})
