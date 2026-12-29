"""Vector assembly and live binary replay verification."""

from __future__ import annotations

import contextlib
import hashlib
import json
import struct
import subprocess
import tempfile
from pathlib import Path
from typing import Any

from _shared import require

from .common import (
    BUNDLE_DOMAIN,
    FED_MAX_TTL_S,
    REVOCATION_DOMAIN,
    connect_mtls_peer,
    ensure_binaries,
    gen_self_signed_cert,
    normalize_dynamic_fields,
    read_fed_frame,
    start_peer,
)
from .gate import build_gate_vectors, build_timing_vectors
from .peer import build_fed_vectors
from .vault import build_vault_vectors, canonical_bundle_json, canonical_revocation_json

_ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")


def _verify_ed25519(pub_hex: str, message: bytes, sig_hex: str) -> None:
    """Independently verify an Ed25519 signature over raw bytes via OpenSSL."""
    pub_raw = bytes.fromhex(pub_hex)
    require(len(pub_raw) == 32, f"unexpected Ed25519 public key length: {len(pub_raw)}")
    with tempfile.TemporaryDirectory(prefix="nearnet-ed25519-") as td:
        td_path = Path(td)
        pub_der = td_path / "pub.der"
        msg_path = td_path / "msg.bin"
        sig_path = td_path / "sig.bin"
        pub_der.write_bytes(_ED25519_SPKI_PREFIX + pub_raw)
        msg_path.write_bytes(message)
        sig_path.write_bytes(bytes.fromhex(sig_hex))
        proc = subprocess.run(
            [
                "openssl",
                "pkeyutl",
                "-verify",
                "-pubin",
                "-keyform",
                "DER",
                "-inkey",
                str(pub_der),
                "-rawin",
                "-in",
                str(msg_path),
                "-sigfile",
                str(sig_path),
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        require(proc.returncode == 0, f"Ed25519 verification failed: {proc.stderr or proc.stdout}")


def build_vectors(existing_keys: dict[str, Any] | None = None) -> dict[str, Any]:
    """Generate deterministic interoperability vectors by executing real binaries."""
    ensure_binaries()
    return {
        "schema_version": 1,
        "nearnet_spec_version": "0.1",
        "federation_protocol_version": 1,
        "vault_schema_version": 1,
        "transport_scope": "loopback-only (127.0.0.1)",
        "timing_arrival_us": build_timing_vectors(),
        "gate_connect": build_gate_vectors(),
        "federation_wire": build_fed_vectors(),
        "vault_crypto_and_policy": build_vault_vectors(existing_keys=existing_keys),
    }


def verify_vectors(doc: dict[str, Any]) -> None:
    """Replay stored wire bytes and fixtures against live binaries and assert exact matches."""
    ensure_binaries()
    fresh = build_vectors(existing_keys=doc["vault_crypto_and_policy"]["keys"])

    require(doc["schema_version"] == fresh["schema_version"])
    require(normalize_dynamic_fields(doc["timing_arrival_us"]) == normalize_dynamic_fields(fresh["timing_arrival_us"]))
    require(normalize_dynamic_fields(doc["gate_connect"]) == normalize_dynamic_fields(fresh["gate_connect"]))
    require(normalize_dynamic_fields(doc["federation_wire"]) == normalize_dynamic_fields(fresh["federation_wire"]))
    require(
        normalize_dynamic_fields(doc["vault_crypto_and_policy"])
        == normalize_dynamic_fields(fresh["vault_crypto_and_policy"])
    )

    # Replay exact stored tx_hex from data/vectors.json over live mTLS 1.3 loopback to peer
    with tempfile.TemporaryDirectory(prefix="nearnet-vec-replay-") as td, contextlib.ExitStack() as stack:
        root = Path(td)
        certs_dir = root / "certs"
        certs_dir.mkdir()
        a_cert, a_key = gen_self_signed_cert(certs_dir, "mars-a")
        b_cert, b_key = gen_self_signed_cert(certs_dir, "mars-b")
        b_dir = root / "mars-b"
        b_dir.mkdir()
        (b_dir / "config.json").write_text(
            json.dumps(
                {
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
            )
        )
        _, b_info = start_peer(stack, b_dir)
        for fv in doc["federation_wire"]:
            exchanges = fv.get("exchanges")
            if not exchanges:
                continue
            with connect_mtls_peer(b_info["fed_addr"], a_cert, a_key, b_cert) as tls:
                for ex in exchanges:
                    raw_tx = bytes.fromhex(ex["tx_hex"])
                    if ex["tx_frame"] is not None:
                        (n,) = struct.unpack(">I", raw_tx[:4])
                        require(n == len(raw_tx) - 4)
                        require(json.loads(raw_tx[4:].decode("utf-8")) == ex["tx_frame"])
                    tls.sendall(raw_tx)
                    rx_raw, rx_obj = read_fed_frame(tls)
                    require(rx_raw.hex() == ex["rx_hex"], f"wire rx_hex mismatch in {fv['name']}")
                    require(rx_obj == ex["rx_frame"], f"wire rx_frame mismatch in {fv['name']}")

    # Verify Ed25519 domain-prefixed canonical hashes AND signatures directly from stored JSON
    pub_hex = doc["vault_crypto_and_policy"]["keys"]["public_key_hex"]
    vb = doc["vault_crypto_and_policy"]["bundle_v1"]
    canon_b = canonical_bundle_json(vb["signed_bundle"]["payload"])
    require(hashlib.sha256(canon_b).hexdigest() == vb["canonical_json_sha256"])
    require(hashlib.sha256(BUNDLE_DOMAIN + canon_b).hexdigest() == vb["signing_input_sha256"])
    _verify_ed25519(pub_hex, BUNDLE_DOMAIN + canon_b, vb["signed_bundle"]["signature_hex"])

    vr = doc["vault_crypto_and_policy"]["revocation_v1"]
    canon_r = canonical_revocation_json(vr["signed_revocation"]["payload"])
    require(hashlib.sha256(canon_r).hexdigest() == vr["canonical_json_sha256"])
    require(hashlib.sha256(REVOCATION_DOMAIN + canon_r).hexdigest() == vr["signing_input_sha256"])
    _verify_ed25519(pub_hex, REVOCATION_DOMAIN + canon_r, vr["signed_revocation"]["signature_hex"])

    print(
        json.dumps(
            {
                "ok": True,
                "timing_vectors": len(doc["timing_arrival_us"]),
                "gate_vectors": len(doc["gate_connect"]),
                "federation_sessions": len(doc["federation_wire"]),
                "federation_exchanges": sum(len(v.get("exchanges", [])) for v in doc["federation_wire"]),
                "vault_queries": len(doc["vault_crypto_and_policy"]["queries"]),
                "vault_acl_checks": len(doc["vault_crypto_and_policy"]["acl_checks"]),
            }
        )
    )
