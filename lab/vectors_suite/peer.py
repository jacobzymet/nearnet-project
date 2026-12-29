"""Federation wire protocol v1 and 3-node multi-hop transit vectors."""

from __future__ import annotations

import contextlib
import json
import ssl
import struct
import tempfile
import time
from pathlib import Path
from typing import Any

from _shared import require, terminate_process

from .common import (
    FED_MAX_TTL_S,
    TS_FED_CREATED,
    TS_FED_EXCESSIVE_TTL,
    TS_FED_EXPIRED,
    TS_FED_VALID_EXP,
    connect_mtls_peer,
    encode_fed_frame,
    gen_self_signed_cert,
    peer_ctl,
    read_fed_frame,
    start_peer,
)


def _single_node_fed_vectors() -> list[dict[str, Any]]:
    fed_vectors: list[dict[str, Any]] = []
    with tempfile.TemporaryDirectory(prefix="nearnet-vec-fed-") as td, contextlib.ExitStack() as stack:
        root = Path(td)
        certs_dir = root / "certs"
        certs_dir.mkdir()
        a_cert, a_key = gen_self_signed_cert(certs_dir, "mars-a")
        b_cert, b_key = gen_self_signed_cert(certs_dir, "mars-b")
        rogue_cert, rogue_key = gen_self_signed_cert(certs_dir, "rogue-x")

        b_dir = root / "mars-b"
        b_dir.mkdir()
        b_cfg = {
            "node_id": "mars-b",
            "listen_addr": "127.0.0.1:0",
            "ctl_addr": "127.0.0.1:0",
            "cert_path": str(b_cert),
            "key_path": str(b_key),
            "max_store_items": 100,
            "max_store_bytes": 1_048_576,
            "max_seen_entries": 1000,
            "sync_interval_ms": 50,
            "peers": {
                "mars-a": {
                    "addr": None,
                    "trust_certs": [str(a_cert)],
                    "allow_import_routes": ["mars.public/*"],
                    "allow_export_routes": ["mars.public/*"],
                    "allow_transit": True,
                    "max_ttl_s": FED_MAX_TTL_S,
                    "max_item_bytes": 1024,
                    "max_queue_items": 16,
                    "max_queue_bytes": 65536,
                    "enabled": True,
                }
            },
        }
        (b_dir / "config.json").write_text(json.dumps(b_cfg, indent=2))
        _, b_info = start_peer(stack, b_dir)
        fed_addr = b_info["fed_addr"]
        ctl_addr = b_info["ctl_addr"]

        def run_session(
            name: str,
            first_frame: dict[str, Any],
            followup_frames: list[dict[str, Any]] | None = None,
            raw_override_hex: str | None = None,
        ) -> None:
            with connect_mtls_peer(fed_addr, a_cert, a_key, b_cert) as tls:
                tx0 = bytes.fromhex(raw_override_hex) if raw_override_hex else encode_fed_frame(first_frame)
                tls.sendall(tx0)
                rx0_raw, rx0_obj = read_fed_frame(tls)
                exchanges = [
                    {
                        "tx_frame": first_frame if raw_override_hex is None else None,
                        "tx_hex": tx0.hex(),
                        "rx_frame": rx0_obj,
                        "rx_hex": rx0_raw.hex(),
                    }
                ]
                for f in followup_frames or []:
                    tx = encode_fed_frame(f)
                    tls.sendall(tx)
                    rx_raw, rx_obj = read_fed_frame(tls)
                    exchanges.append({"tx_frame": f, "tx_hex": tx.hex(), "rx_frame": rx_obj, "rx_hex": rx_raw.hex()})
                fed_vectors.append({"name": name, "exchanges": exchanges})

        hello_ok = {"type": "hello", "version": 1, "node_id": "mars-a"}

        run_session("hello_unsupported_version", {"type": "hello", "version": 99, "node_id": "mars-a"})
        run_session("hello_identity_mismatch", {"type": "hello", "version": 1, "node_id": "mars-spoof"})
        run_session("protocol_error_before_hello", {"type": "ack", "id": "x", "kind": "publish"})

        pub_valid = {
            "type": "publish",
            "version": 1,
            "id": "vec-weather-001",
            "route": "mars.public/bulletin-01",
            "origin": "mars-a",
            "seq": 1,
            "classification": "public_export",
            "export_grant": True,
            "created_at": TS_FED_CREATED,
            "expires_at": TS_FED_VALID_EXP,
            "hop_limit": 4,
            "path": ["mars-a"],
            "payload": "sample-01 metric=610 status=ok",
        }
        withdraw_valid = {
            "type": "withdraw",
            "version": 1,
            "id": "vec-weather-001",
            "route": "mars.public/bulletin-01",
            "origin": "mars-a",
            "seq": 2,
            "created_at": TS_FED_CREATED + 10,
            "expires_at": TS_FED_VALID_EXP,
            "hop_limit": 4,
            "path": ["mars-a"],
            "reason": "sensor-calibration-errata",
        }

        run_session(
            "federation_publish_validation_and_withdrawal_lifecycle",
            hello_ok,
            [
                pub_valid,
                pub_valid,
                {**pub_valid, "id": "vec-private-002", "classification": "private", "export_grant": False},
                {**pub_valid, "id": "vec-unauth-003", "route": "mars.private/user-record"},
                {**pub_valid, "id": "vec-loop-004", "origin": "mars-x", "path": ["mars-x", "mars-b", "mars-a"]},
                {**pub_valid, "id": "vec-origin-005", "origin": "mars-x", "path": ["mars-a"]},
                {**pub_valid, "id": "vec-expired-006", "expires_at": TS_FED_EXPIRED},
                {**pub_valid, "id": "vec-ttlcap-007", "expires_at": TS_FED_EXCESSIVE_TTL},
                {**pub_valid, "id": "vec-sizecap-008", "payload": "A" * 1025},
                withdraw_valid,
                pub_valid,
            ],
        )

        run_session("malformed_unknown_field_rejected", {**hello_ok, "extra_field": 123})
        run_session("malformed_empty_frame_rejected", {}, raw_override_hex="00000000")
        run_session("malformed_oversize_frame_rejected", {}, raw_override_hex=struct.pack(">I", 131_073).hex())

        tls_rejected = False
        try:
            with connect_mtls_peer(fed_addr, rogue_cert, rogue_key, b_cert) as tls:
                tls.sendall(encode_fed_frame(hello_ok))
                _ = read_fed_frame(tls)
        except (ssl.SSLError, EOFError, ConnectionResetError, BrokenPipeError, OSError):
            tls_rejected = True
        require(tls_rejected, "rogue unpinned certificate was NOT rejected!")
        time.sleep(0.05)
        status = peer_ctl(ctl_addr, {"cmd": "status"})
        require(status["metrics"]["tls_rejected"] >= 1)
        fed_vectors.append(
            {
                "name": "mtls_unpinned_client_cert_rejected",
                "expect_tls_reject": True,
                "observed_tls_rejected_metric_min": 1,
            }
        )
    return fed_vectors


def _three_node_transit_vector() -> dict[str, Any]:
    with tempfile.TemporaryDirectory(prefix="nearnet-vec-hop-") as td, contextlib.ExitStack() as stack:
        root = Path(td)
        certs_dir = root / "certs"
        certs_dir.mkdir()
        c_a, k_a = gen_self_signed_cert(certs_dir, "hop-a")
        c_b, k_b = gen_self_signed_cert(certs_dir, "hop-b")
        c_c, k_c = gen_self_signed_cert(certs_dir, "hop-c")

        def write_cfg(node_id: str, cert: Path, key: Path, peers: dict[str, Any]) -> Path:
            ndir = root / node_id
            ndir.mkdir()
            (ndir / "config.json").write_text(
                json.dumps(
                    {
                        "node_id": node_id,
                        "listen_addr": "127.0.0.1:0",
                        "ctl_addr": "127.0.0.1:0",
                        "cert_path": str(cert),
                        "key_path": str(key),
                        "sync_interval_ms": 30,
                        "peers": peers,
                    }
                )
            )
            return ndir

        def peer_entry(addr: str | None, cert: Path, imp: list[str], exp: list[str]) -> dict[str, Any]:
            return {
                "addr": addr,
                "trust_certs": [str(cert)],
                "allow_import_routes": imp,
                "allow_export_routes": exp,
                "allow_transit": True,
                "max_ttl_s": FED_MAX_TTL_S,
                "enabled": True,
            }

        dir_c = write_cfg("hop-c", c_c, k_c, {"hop-b": peer_entry(None, c_b, ["mars.transit/*"], [])})
        proc_c, info_c = start_peer(stack, dir_c)

        dir_b = write_cfg(
            "hop-b",
            c_b,
            k_b,
            {
                "hop-a": peer_entry(None, c_a, ["mars.transit/*"], []),
                "hop-c": peer_entry(info_c["fed_addr"], c_c, [], ["mars.transit/*"]),
            },
        )
        _, info_b = start_peer(stack, dir_b)

        dir_a = write_cfg("hop-a", c_a, k_a, {"hop-b": peer_entry(info_b["fed_addr"], c_b, [], ["mars.transit/*"])})
        _, info_a = start_peer(stack, dir_a)

        pub_resp = peer_ctl(
            info_a["ctl_addr"],
            {
                "cmd": "publish",
                "id": "hop-item-1",
                "route": "mars.transit/batch-01",
                "payload": "multi-hop-verified",
                "hop_limit": 4,
                "expires_at": TS_FED_VALID_EXP,
            },
        )
        require(pub_resp["ok"] is True)

        got_c: dict[str, Any] | None = None
        for _ in range(60):
            r = peer_ctl(info_c["ctl_addr"], {"cmd": "get", "id": "hop-item-1"})
            if r.get("found"):
                got_c = r["item"]
                break
            time.sleep(0.05)
        if got_c is None:
            raise RuntimeError("multi-hop item did not reach hop-c")
        require(got_c["origin"] == "hop-a")
        require(got_c["path"] == ["hop-a", "hop-b"])
        require(got_c["hop_limit"] == 3)

        w_resp = peer_ctl(
            info_a["ctl_addr"],
            {
                "cmd": "withdraw",
                "id": "hop-item-1",
                "route": "mars.transit/batch-01",
                "reason": "retracted-upstream",
                "hop_limit": 4,
            },
        )
        require(w_resp["ok"] is True)
        status_after_w: str | None = None
        for _ in range(60):
            r = peer_ctl(info_c["ctl_addr"], {"cmd": "get", "id": "hop-item-1"})
            if r.get("status") == "withdrawn":
                status_after_w = r["status"]
                break
            time.sleep(0.05)
        if status_after_w is None:
            raise RuntimeError("withdrawal did not propagate to hop-c")

        peer_ctl(info_c["ctl_addr"], {"cmd": "shutdown"})
        proc_c.wait(timeout=5)
        terminate_process(proc_c, close_pipes=True)
        _, info_c2 = start_peer(stack, dir_c)
        r_post_restart = peer_ctl(info_c2["ctl_addr"], {"cmd": "get", "id": "hop-item-1"})
        require(r_post_restart["status"] == "withdrawn")

        return {
            "name": "three_node_transit_and_durable_withdrawal",
            "initial_hop_limit": 4,
            "received_hop_limit": got_c["hop_limit"],
            "received_path": got_c["path"],
            "received_origin": got_c["origin"],
            "post_withdraw_status": status_after_w,
            "post_restart_status": r_post_restart["status"],
        }


def build_fed_vectors() -> list[dict[str, Any]]:
    vectors = _single_node_fed_vectors()
    vectors.append(_three_node_transit_vector())
    return vectors
