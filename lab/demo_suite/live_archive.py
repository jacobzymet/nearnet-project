"""Live 3-process Rust carriage replica manager for the Nearnet interactive demo.

Runs real earth -> relay -> mars mTLS Rust carriage nodes via helpers in lab/carriage.py,
keeping the live carriage store completely separate from the standalone `vault` CLI
seeded fixture store.
"""

from __future__ import annotations

import contextlib
import hashlib
import json
import threading
import time
from collections.abc import Callable
from pathlib import Path

from _shared import require
from _shared.archive import vault_item
from carriage_suite import (
    CARRIAGE_BIN,
    NodeHandle,
    carriage_keygen,
    carriage_sign_bundle,
    carriage_sign_revocation,
    wait_until,
)
from carriage_suite.harness import start_chain

from .carriage_link import CarriageLink

AUDIENCE = "mars-region"
ORIGIN = "earth.test"
PUBLISHER_ID = "pub-earth-live"
PUBLIC_ROUTE = "archive.public/earth.test"
REVOCATION_ROUTE = "archive.revocations/earth.test"
LIVE_MANAGED_PATHS = ("/docs/orbital-relay",)


def _publisher_key_fp(public_key_hex: str) -> str:
    return hashlib.sha256(public_key_hex.strip().lower().encode()).hexdigest()[:16]


def _carriage_record_bytes(kind: str, obj: dict) -> int:
    field = {"bundle": ("signed_bundle", "bundle"), "revocation": ("signed_revocation", "revocation")}.get(kind)
    if field is None:
        raise ValueError(f"unknown carriage kind: {kind}")
    record = {"carriage_kind": field[0], field[1]: obj}
    return len(json.dumps(record, separators=(",", ":")).encode())


def _checked_ctl(handle: NodeHandle, payload: dict, context: str) -> dict:
    resp = handle.ctl(payload)
    if not resp.get("ok"):
        raise RuntimeError(f"{context} on {handle.node_id}: {resp}")
    return resp


def _node_summary(st: dict) -> dict:
    return {
        "fed_addr": st.get("fed_addr"),
        "vault_items_count": st.get("vault_items_count", 0),
        "vault_revocations_count": st.get("vault_revocations_count", 0),
        "fed_metrics": st.get("fed_metrics", {}),
        "carriage_metrics": st.get("carriage_metrics", {}),
        "partitioned": st.get("partitioned", []),
    }


class LiveCarriageArchive:
    """Manages three real Rust `carriage` processes (earth -> relay -> mars, pinned mTLS).

    Mars starts completely empty. Content only reaches Mars when Earth signs a real
    Ed25519 SignedBundle and publishes it through the relay over pinned TLS 1.3 mTLS.
    Revocations signed by Earth while Relay <-> Mars is partitioned queue durably on
    Relay and arrive on Mars upon reconnect.
    """

    def __init__(
        self,
        root: Path,
        stack: contextlib.ExitStack,
        docs_by_path: dict[str, dict],
        *,
        delay_us: int,
        emit: Callable[[object], None],
        managed_paths: tuple[str, ...] = LIVE_MANAGED_PATHS,
        bundle_ttl_s: int = 1800,
    ):
        if not CARRIAGE_BIN.exists():
            raise RuntimeError(f"missing built binary {CARRIAGE_BIN}; run `cargo build --locked --bins`")

        self.root = root / "live_carriage"
        self.managed_paths = tuple(managed_paths)
        self.docs_by_path = {p: docs_by_path[p] for p in self.managed_paths}
        self.bundle_ttl_s = int(bundle_ttl_s)
        self._lock = threading.RLock()

        # Disposable synthetic Ed25519 publisher authority for live carriage.
        self.pub_keys = carriage_keygen()
        self.publisher_id = PUBLISHER_ID
        self.publisher_key_fp = _publisher_key_fp(self.pub_keys["public_key_hex"])

        self.emit = emit
        self.timeout = 6 + delay_us * 16 / 1e6

        def delayed_link(receiver: NodeHandle) -> str:
            direction = "mr" if receiver.node_id == "mars" else "re"
            link = CarriageLink(stack, receiver.fed_addr, delay_us, lambda *args: emit([direction, *args, "signed"]))
            if receiver.node_id == "mars":
                self.last_link = link
            return link.addr

        self.earth, self.relay, self.mars = start_chain(self.root, stack, link=delayed_link)

        # Register live publisher authority and 4-bit ACLs (Mars is terminal receiver: forward=False).
        for handle in (self.earth, self.relay, self.mars):
            _checked_ctl(
                handle,
                {
                    "cmd": "add_publisher",
                    "publisher_id": self.publisher_id,
                    "public_key_hex": self.pub_keys["public_key_hex"],
                    "allowed_origins": [ORIGIN],
                },
                "failed to register publisher",
            )
            _checked_ctl(
                handle,
                {
                    "cmd": "set_acl",
                    "origin": ORIGIN,
                    "path_prefix": "/",
                    "audience": AUDIENCE,
                    "reach": True,
                    "store": True,
                    "serve": True,
                    "forward": handle is not self.mars,
                },
                "failed to set ACL",
            )

        self._link_up = True
        self._version = 0
        self._rev_seq = 0
        self._last_bundle_id: str | None = None
        self._revoked_bundles: set[str] = set()
        self._records: list[dict] = []

    def manages(self, origin: str, path: str) -> bool:
        return origin.strip().lower() == ORIGIN and path in self.docs_by_path

    def state_files(self) -> list[Path]:
        files: list[Path] = []
        for node_name in ("earth", "relay", "mars"):
            base = self.root / node_name
            for rel in ("fed/state.json", "vault/vault.sqlite3", "vault/vault_state.json", "carriage_state.json"):
                fp = base / rel
                if fp.exists():
                    files.append(fp)
        return files

    def _compute_delivered_bytes(self, relay_st: dict, mars_st: dict) -> tuple[int, int]:
        relay_wm = {
            "bundle": int(relay_st.get("vault_max_bundle_version", {}).get(ORIGIN, 0)),
            "revocation": int(relay_st.get("vault_max_revocation_seq", {}).get(ORIGIN, 0)),
        }
        mars_wm = {
            "bundle": int(mars_st.get("vault_max_bundle_version", {}).get(ORIGIN, 0)),
            "revocation": int(mars_st.get("vault_max_revocation_seq", {}).get(ORIGIN, 0)),
        }
        e_to_r = r_to_m = 0
        for rec in self._records:
            b = int(rec["payload_bytes"])
            if rec["seq_or_ver"] <= relay_wm[rec["kind"]]:
                e_to_r += b
            if rec["seq_or_ver"] <= mars_wm[rec["kind"]]:
                r_to_m += b
        return e_to_r, r_to_m

    def _wait_propagation(self, metric_key: str, target: int, label: str) -> None:
        require(
            wait_until(
                lambda: (
                    self.earth.sync(),
                    self.relay.sync(),
                    int(self.relay.status().get(metric_key, {}).get(ORIGIN, 0)) >= target,
                )[-1],
                timeout_s=self.timeout,
                poll_s=0.03,
            ),
            f"timed out waiting for {label} delivery earth->relay",
        )
        self._report_queue()
        if not self.last_link.cut.is_set():
            require(
                wait_until(
                    lambda: (
                        self.last_link.cut.is_set()
                        or (
                            self.relay.sync(),
                            self.mars.sync(),
                            int(self.mars.status().get(metric_key, {}).get(ORIGIN, 0)) >= target
                            and self._report_queue() == 0,
                        )[-1]
                    ),
                    timeout_s=self.timeout,
                    poll_s=0.03,
                ),
                f"timed out waiting for {label} delivery relay->mars",
            )
        else:
            self.relay.sync()

    def _report_queue(self) -> int:
        queue = self.relay.status().get("fed_queues", {}).get("mars", {})
        items = int(queue.get("items", 0))
        self.emit({"queued": items})
        return items

    def set_link(self, up: bool) -> dict:
        # Interrupt an ongoing transfer even if publication owns the status lock.
        if not up:
            self.last_link.set_up(False)
            self.emit({"online": False})
        with self._lock:
            self._link_up = bool(up)
            if not self._link_up:
                r1 = self.relay.ctl({"cmd": "partition", "peer_id": "mars"})
                r2 = self.mars.ctl({"cmd": "partition", "peer_id": "relay"})
                if not (r1.get("ok") and r2.get("ok")):
                    raise RuntimeError(f"failed to partition relay<->mars: {r1}, {r2}")
            else:
                self.last_link.set_up(True)
                self.emit({"online": True})
                # Heal receiver first, then sender, then drain any queued signed exports/withdrawals.
                r1 = self.mars.ctl({"cmd": "heal", "peer_id": "relay"})
                r2 = self.relay.ctl({"cmd": "heal", "peer_id": "mars"})
                if not (r1.get("ok") and r2.get("ok")):
                    raise RuntimeError(f"failed to heal relay<->mars: {r1}, {r2}")

                need_bundle_ver = (
                    self._version if (self._last_bundle_id and self._last_bundle_id not in self._revoked_bundles) else 0
                )
                need_rev_seq = self._rev_seq

                def _drained() -> bool:
                    self.earth.sync()
                    self.relay.sync()
                    self.mars.sync()
                    r_st = self.relay.status()
                    m_st = self.mars.status()
                    q_items = r_st.get("fed_queues", {}).get("mars", {}).get("items", 0)
                    m_ver = int(m_st.get("vault_max_bundle_version", {}).get(ORIGIN, 0))
                    m_rev = int(m_st.get("vault_max_revocation_seq", {}).get(ORIGIN, 0))
                    self.emit({"queued": q_items})
                    return self.last_link.cut.is_set() or (
                        q_items == 0
                        and m_st.get("fed_items_count", 0) == 0
                        and m_ver >= need_bundle_ver
                        and m_rev >= need_rev_seq
                    )

                require(
                    wait_until(_drained, timeout_s=self.timeout, poll_s=0.03),
                    "timed out waiting for relay->mars carriage drain on reconnect",
                )
            return self.status()

    def deliver(self) -> dict:
        with self._lock:
            now_s = int(time.time())
            version = self._version + 1
            bundle_id = f"live-orbital-v{version}"
            items = [
                vault_item(
                    doc["path"],
                    "text/html; charset=utf-8",
                    doc["title"],
                    body_utf8=doc["body_html"],
                    cache_control=doc["cache_control"],
                    etag=f'"live-orbital-v{version}"',
                    links=doc.get("links", []),
                )
                for path in self.managed_paths
                for doc in (self.docs_by_path[path],)
            ]
            signed = carriage_sign_bundle(
                self.pub_keys["pkcs8_hex"],
                {
                    "bundle_id": bundle_id,
                    "origin": ORIGIN,
                    "publisher_id": self.publisher_id,
                    "version": version,
                    "issued_at": now_s - 10,
                    "expires_at": now_s + self.bundle_ttl_s,
                    "audience": AUDIENCE,
                    "items": items,
                },
            )
            payload_bytes = _carriage_record_bytes("bundle", signed)
            pub_res = self.earth.ctl(
                {
                    "cmd": "publish_bundle",
                    "bundle": signed,
                    "route": PUBLIC_ROUTE,
                    "ttl_s": self.bundle_ttl_s,
                    "hop_limit": 4,
                    "now": now_s,
                    "uncertainty": 0,
                }
            )
            if not pub_res.get("ok"):
                return {"ok": False, "error": pub_res.get("error", "publish_failed"), "detail": pub_res}

            self._version = version
            self._last_bundle_id = bundle_id
            self._records.append(
                {"kind": "bundle", "id": bundle_id, "seq_or_ver": version, "payload_bytes": payload_bytes}
            )
            self._wait_propagation("vault_max_bundle_version", version, f"bundle {bundle_id}")
            status = self.status()
            return {
                "ok": True,
                "bundle_id": bundle_id,
                "version": version,
                "payload_bytes": payload_bytes,
                "delivered_to_mars": status["mars_max_version"] >= version,
                "publish_result": pub_res,
                "status": status,
            }

    def revoke(self, reason: str = "errata_withdrawal_while_disconnected") -> dict:
        with self._lock:
            if not self._last_bundle_id:
                return {
                    "ok": False,
                    "error": "no_delivered_bundle",
                    "message": "Deliver a signed replica bundle before issuing a revocation.",
                    "status": self.status(),
                }
            if self._last_bundle_id in self._revoked_bundles:
                return {
                    "ok": False,
                    "error": "already_revoked",
                    "message": f"Bundle {self._last_bundle_id} was already revoked.",
                    "status": self.status(),
                }

            seq = self._rev_seq + 1
            rev_id = f"rev-live-{seq}"
            target_bundle = self._last_bundle_id
            signed_rev = carriage_sign_revocation(
                self.pub_keys["pkcs8_hex"],
                {
                    "revocation_id": rev_id,
                    "origin": ORIGIN,
                    "publisher_id": self.publisher_id,
                    "seq": seq,
                    "issued_at": int(time.time()),
                    "revoke_bundle_id": target_bundle,
                    "revoke_path": None,
                    "revoke_before_version": None,
                    "reason": reason,
                },
            )
            payload_bytes = _carriage_record_bytes("revocation", signed_rev)
            pub_res = self.earth.ctl(
                {
                    "cmd": "publish_revocation",
                    "revocation": signed_rev,
                    "route": REVOCATION_ROUTE,
                    "hop_limit": 4,
                    "ttl_s": 3600,
                }
            )
            if not pub_res.get("ok"):
                return {"ok": False, "error": pub_res.get("error", "revoke_failed"), "detail": pub_res}

            self._rev_seq = seq
            self._revoked_bundles.add(target_bundle)
            self._records.append(
                {"kind": "revocation", "id": rev_id, "seq_or_ver": seq, "payload_bytes": payload_bytes}
            )
            self._wait_propagation("vault_max_revocation_seq", seq, f"revocation {rev_id}")
            status = self.status()
            return {
                "ok": True,
                "revocation_id": rev_id,
                "seq": seq,
                "revoke_bundle_id": target_bundle,
                "reason": reason,
                "payload_bytes": payload_bytes,
                "delivered_to_mars": status["mars_max_rev_seq"] >= seq,
                "publish_result": pub_res,
                "status": status,
            }

    def query(
        self,
        origin: str,
        path: str,
        audience: str = AUDIENCE,
        now: int | None = None,
        uncertainty: int = 5,
        headers: dict[str, str] | None = None,
    ) -> dict:
        with self._lock:
            req: dict = {
                "cmd": "query",
                "origin": origin,
                "path": path,
                "audience": audience,
                "uncertainty": uncertainty,
                "headers": headers or {},
            }
            if now is not None:
                req["now"] = int(now)
            return self.mars.ctl(req)

    def search(
        self, query_text: str, audience: str = AUDIENCE, now: int | None = None, uncertainty: int = 5
    ) -> list[dict]:
        needle = (query_text or "").strip().lower()
        hits: list[dict] = []
        with self._lock:
            for path in self.managed_paths:
                res = self.query(ORIGIN, path, audience=audience, now=now, uncertainty=uncertainty)
                if not res.get("allowed"):
                    continue
                title = res.get("title") or path
                body = res.get("body_utf8") or ""
                if not needle or needle in title.lower() or needle in body.lower() or needle in path.lower():
                    hits.append(
                        {
                            "origin": ORIGIN,
                            "path": path,
                            "title": title,
                            "snippet": body[:180],
                            "version": res.get("version"),
                            "age_s": res.get("age_s", 0),
                            "bundle_id": res.get("bundle_id"),
                            "publisher_id": res.get("publisher_id"),
                            "archive_kind": "live_carriage",
                        }
                    )
        return hits

    def status(self, now: int | None = None, uncertainty: int = 5) -> dict:
        with self._lock:
            earth_st = self.earth.status()
            relay_st = self.relay.status()
            mars_st = self.mars.status()
            e_to_r_bytes, r_to_m_bytes = self._compute_delivered_bytes(relay_st, mars_st)
            relay_q = relay_st.get("fed_queues", {}).get("mars", {"items": 0, "bytes": 0})
            primary_path = self.managed_paths[0]
            mars_q = self.query(ORIGIN, primary_path, audience=AUDIENCE, now=now, uncertainty=uncertainty)

            return {
                "ok": True,
                "transport": "3-process Rust carriage (earth -> relay -> mars, pinned mTLS TLS 1.3)",
                "store_separation": "live carriage nodes use dedicated vault directories separate from standalone vault CLI",
                "link_up": not self.last_link.cut.is_set(),
                "publisher_id": self.publisher_id,
                "publisher_key_fp": self.publisher_key_fp,
                "managed_paths": list(self.managed_paths),
                "last_bundle_id": self._last_bundle_id,
                "last_bundle_revoked": bool(self._last_bundle_id and self._last_bundle_id in self._revoked_bundles),
                "earth_max_version": int(earth_st.get("vault_max_bundle_version", {}).get(ORIGIN, 0)),
                "relay_max_version": int(relay_st.get("vault_max_bundle_version", {}).get(ORIGIN, 0)),
                "mars_max_version": int(mars_st.get("vault_max_bundle_version", {}).get(ORIGIN, 0)),
                "earth_max_rev_seq": int(earth_st.get("vault_max_revocation_seq", {}).get(ORIGIN, 0)),
                "relay_max_rev_seq": int(relay_st.get("vault_max_revocation_seq", {}).get(ORIGIN, 0)),
                "mars_max_rev_seq": int(mars_st.get("vault_max_revocation_seq", {}).get(ORIGIN, 0)),
                "earth_to_relay_bytes": e_to_r_bytes,
                "relay_to_mars_bytes": r_to_m_bytes,
                "total_carriage_bytes": e_to_r_bytes + r_to_m_bytes,
                "relay_queue_for_mars": {"items": int(relay_q.get("items", 0)), "bytes": int(relay_q.get("bytes", 0))},
                "mars_doc_status": {
                    "path": primary_path,
                    "status": mars_q.get("status"),
                    "allowed": bool(mars_q.get("allowed")),
                    "bundle_id": mars_q.get("bundle_id"),
                    "version": mars_q.get("version"),
                    "age_s": mars_q.get("age_s"),
                    "remaining_s": mars_q.get("remaining_s"),
                    "reason": mars_q.get("reason"),
                },
                "nodes": {
                    "earth": _node_summary(earth_st),
                    "relay": _node_summary(relay_st),
                    "mars": _node_summary(mars_st),
                },
            }
