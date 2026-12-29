"""Vault Ed25519 signing, ACL, cache policy, revocation, replay, and action vectors."""

from __future__ import annotations

import hashlib
import json
import tempfile
from pathlib import Path
from typing import Any

from _shared import require
from _shared.archive import vault_item
from _shared.process import cli_flags

from .common import BUNDLE_DOMAIN, REVOCATION_DOMAIN, TEST_PUB_KEY_COMMENT, run_vault_cli

_BUNDLE_ITEM_FIELDS = (
    "path",
    "content_type",
    "body_utf8",
    "body_b64",
    "cache_control",
    "vary_headers",
    "vary_values",
    "etag",
    "online_only",
    "private_principal",
    "title",
    "links",
)
_BUNDLE_PAYLOAD_FIELDS = (
    "bundle_id",
    "origin",
    "publisher_id",
    "version",
    "issued_at",
    "expires_at",
    "audience",
    "items",
)
_REVOCATION_PAYLOAD_FIELDS = (
    "revocation_id",
    "origin",
    "publisher_id",
    "seq",
    "issued_at",
    "revoke_bundle_id",
    "revoke_path",
    "revoke_before_version",
    "reason",
)


def canonical_bundle_json(payload: dict[str, Any]) -> bytes:
    """Serialize BundlePayload in exact Rust serde_json struct field order (BTreeMap vary_values sorted)."""
    ordered_items: list[dict[str, Any]] = []
    for item in payload["items"]:
        ordered_item: dict[str, Any] = {}
        for key in _BUNDLE_ITEM_FIELDS:
            if key in item:
                val = item[key]
                if key == "vary_values" and isinstance(val, dict):
                    val = {k: val[k] for k in sorted(val)}
                ordered_item[key] = val
        ordered_items.append(ordered_item)
    ordered: dict[str, Any] = {}
    for key in _BUNDLE_PAYLOAD_FIELDS:
        if key in payload:
            ordered[key] = ordered_items if key == "items" else payload[key]
    return json.dumps(ordered, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def canonical_revocation_json(payload: dict[str, Any]) -> bytes:
    """Serialize RevocationPayload in exact Rust serde_json struct field order."""
    ordered = {key: payload[key] for key in _REVOCATION_PAYLOAD_FIELDS if key in payload}
    return json.dumps(ordered, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def _vault(
    vdir: Path, command: str, stdin_obj: dict[str, Any] | None = None, **flags: str
) -> tuple[int, dict[str, Any]]:
    return run_vault_cli([command, "--state", str(vdir), *cli_flags(**flags)], stdin_obj)


QUERY_SPECS: list[tuple[str, str, str, str, int, int, dict[str, str], str, bool]] = [
    ("hit_valid", "earth.test", "/reference", "mars-region", 1700000120, 5, {}, "hit", True),
    ("acl_serve_denied", "earth.test", "/staged/doc", "mars-region", 1700000120, 5, {}, "acl_serve_denied", False),
    ("audience_denied", "earth.test", "/reference", "other-region", 1700000120, 5, {}, "audience_denied", False),
    ("vary_match", "earth.test", "/variant", "mars-region", 1700000120, 5, {"X-Theme": "dark"}, "hit", True),
    (
        "vary_mismatch",
        "earth.test",
        "/variant",
        "mars-region",
        1700000120,
        5,
        {"X-Theme": "light"},
        "vary_mismatch",
        False,
    ),
    (
        "uncertain_clock_near_expiry",
        "earth.test",
        "/reference",
        "mars-region",
        1700003595,
        10,
        {},
        "uncertain_clock",
        False,
    ),
    (
        "uncertain_clock_before_issued",
        "earth.test",
        "/reference",
        "mars-region",
        1699999900,
        10,
        {},
        "uncertain_clock",
        False,
    ),
    ("expired", "earth.test", "/reference", "mars-region", 1700003600, 0, {}, "expired", False),
]


def _bundle_v1_payload() -> dict[str, Any]:
    return {
        "bundle_id": "bundle-earth-v1",
        "origin": "earth.test",
        "publisher_id": "pub-earth",
        "version": 1,
        "issued_at": 1700000000,
        "expires_at": 1700003600,
        "audience": "mars-region",
        "items": [
            vault_item(
                "/reference",
                "text/html",
                "Reference Document",
                body_utf8="<h1>Reference Document v1</h1>",
                cache_control="public, max-age=3600",
                etag='"ref-v1"',
                links=["/staged/doc"],
            ),
            vault_item(
                "/staged/doc",
                "text/plain",
                "Staged Doc",
                body_utf8="staged-not-yet-served",
                cache_control="public, max-age=3600",
                etag='"staged-1"',
            ),
            vault_item(
                "/variant",
                "text/plain",
                "Theme Variant",
                body_utf8="dark-theme-payload",
                cache_control="public, max-age=3600",
                vary_headers=["X-Theme"],
                vary_values={"X-Theme": "dark"},
                etag='"var-dark"',
            ),
            vault_item("/nostore", "text/plain", "No Store", body_utf8="secret-nonce", cache_control="no-store"),
            vault_item(
                "/private",
                "text/plain",
                "Private",
                body_utf8="user-private",
                cache_control="private, max-age=60",
                private_principal="user-1",
            ),
            vault_item(
                "/live-only",
                "text/plain",
                "Online Only",
                body_utf8="telemetry",
                cache_control="public, max-age=60",
                online_only=True,
            ),
        ],
    }


def _setup_vault_and_acl(
    vdir: Path, pub_hex: str, rogue_pub_hex: str
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    require(_vault(vdir, "init")[0] == 0)
    require(_vault(vdir, "add-publisher", id="pub-earth", pubkey=pub_hex, origins="earth.test")[0] == 0)
    require(_vault(vdir, "add-publisher", id="pub-rogue", pubkey=rogue_pub_hex, origins="other.test")[0] == 0)

    acl_rules: list[dict[str, Any]] = [
        {
            "origin": "earth.test",
            "path_prefix": "/",
            "audience": "mars-region",
            "reach": True,
            "store": True,
            "serve": True,
            "forward": True,
        },
        {
            "origin": "earth.test",
            "path_prefix": "/staged",
            "audience": "mars-region",
            "reach": True,
            "store": True,
            "serve": False,
            "forward": True,
        },
        {
            "origin": "earth.test",
            "path_prefix": "/",
            "audience": "other-region",
            "reach": True,
            "store": True,
            "serve": True,
            "forward": True,
        },
        {
            "origin": "global.test",
            "path_prefix": "/",
            "audience": "*",
            "reach": True,
            "store": False,
            "serve": False,
            "forward": True,
        },
    ]
    for r in acl_rules:
        rc, _ = _vault(
            vdir,
            "acl-set",
            origin=r["origin"],
            path_prefix=r["path_prefix"],
            audience=r["audience"],
            reach=str(r["reach"]).lower(),
            store=str(r["store"]).lower(),
            serve=str(r["serve"]).lower(),
            forward=str(r["forward"]).lower(),
        )
        require(rc == 0)

    acl_checks = []
    for op, origin, path, aud, expected_allowed in [
        ("reach", "global.test", "/", "mars-region", True),
        ("store", "global.test", "/", "mars-region", False),
        ("store", "earth.test", "/staged/doc", "mars-region", True),
        ("serve", "earth.test", "/staged/doc", "mars-region", False),
        ("serve", "earth.test", "/reference", "mars-region", True),
        ("serve", "earth.test", "/reference", "unlisted-aud", False),
    ]:
        rc, res = _vault(vdir, "acl-check", op=op, origin=origin, path=path, audience=aud)
        require(rc == 0)
        require(
            res["allowed"] is expected_allowed,
            f"acl-check {op} {origin}{path} ({aud}): expected {expected_allowed}, got {res['allowed']}",
        )
        acl_checks.append(res)
    return acl_rules, acl_checks


def _load_or_generate_keys(existing_keys: dict[str, Any] | None) -> tuple[str, str, str, str]:
    if existing_keys:
        return (
            existing_keys["pkcs8_hex"],
            existing_keys["public_key_hex"],
            existing_keys["rogue_pkcs8_hex"],
            existing_keys["rogue_public_key_hex"],
        )
    rc, kp = run_vault_cli(["keygen"])
    require(rc == 0)
    rc, kp2 = run_vault_cli(["keygen"])
    require(rc == 0)
    return kp["pkcs8_hex"], kp["public_key_hex"], kp2["pkcs8_hex"], kp2["public_key_hex"]


def _sign_bundle(vdir: Path, key_hex: str, payload: dict[str, Any]) -> dict[str, Any]:
    rc, signed = run_vault_cli(["sign-bundle", "--key", key_hex, "--in", "-"], payload)
    require(rc == 0)
    return signed


def _verify_negative_ingests(
    vdir: Path, bundle_v1_payload: dict[str, Any], signed_v1: dict[str, Any], rogue_pkcs8_hex: str
) -> tuple[dict[str, Any], dict[str, Any]]:
    rogue_payload = {
        **bundle_v1_payload,
        "bundle_id": "bundle-rogue-v1",
        "publisher_id": "pub-rogue",
        "items": [bundle_v1_payload["items"][0]],
    }
    signed_rogue = _sign_bundle(vdir, rogue_pkcs8_hex, rogue_payload)
    rc_rogue, err_rogue = _vault(vdir, "ingest", signed_rogue, in_="-", now="1700000100", uncertainty="5")
    require(rc_rogue != 0 and "unauthorized_publisher_origin" in err_rogue["error"])

    tampered_v1 = json.loads(json.dumps(signed_v1))
    tampered_v1["payload"]["expires_at"] = 1700099999
    rc_tamp, err_tamp = _vault(vdir, "ingest", tampered_v1, in_="-", now="1700000100", uncertainty="5")
    require(rc_tamp != 0 and "invalid_signature" in err_tamp["error"])
    return signed_rogue, tampered_v1


def _ingest_initial_bundle(vdir: Path, signed_v1: dict[str, Any]) -> dict[str, Any]:
    rc, ingest_v1 = _vault(vdir, "ingest", signed_v1, in_="-", now="1700000100", uncertainty="5")
    require(rc == 0)
    return ingest_v1


def _run_query_specs(vdir: Path) -> list[dict[str, Any]]:
    query_results = []
    for qname, origin, path, aud, now_s, unc_s, hdrs, exp_status, exp_allowed in QUERY_SPECS:
        cmd = [
            "query",
            "--state",
            str(vdir),
            "--origin",
            origin,
            "--path",
            path,
            "--audience",
            aud,
            "--now",
            str(now_s),
            "--uncertainty",
            str(unc_s),
        ]
        if hdrs:
            cmd += ["--headers-json", json.dumps(hdrs)]
        rc, qres = run_vault_cli(cmd)
        require(rc == 0)
        require(
            qres["status"] == exp_status and qres["allowed"] is exp_allowed,
            f"vector query {qname}: expected ({exp_status!r}, {exp_allowed}), "
            f"got ({qres['status']!r}, {qres['allowed']})",
        )
        query_results.append(
            {
                "name": qname,
                "origin": origin,
                "path": path,
                "audience": aud,
                "now": now_s,
                "uncertainty": unc_s,
                "headers": hdrs,
                "expected_status": exp_status,
                "expected_allowed": exp_allowed,
                "expected_age_s": qres["age_s"],
                "expected_remaining_s": qres["remaining_s"],
                "expected_publisher_key_fp": qres["publisher_key_fp"],
            }
        )
    return query_results


def _verify_revalidation_304(vdir: Path) -> dict[str, Any]:
    # 304 Not Modified revalidation capped strictly within original signed grant (<= 1700003600)
    rc, _ = run_vault_cli(
        [
            "revalidate",
            "--cache-control",
            "public, max-age=3600",
            "--state",
            str(vdir),
            "--origin",
            "earth.test",
            "--path",
            "/reference",
            "--code",
            "304",
            "--etag",
            '"ref-v1"',
            "--now",
            "1700000150",
            "--expires-at",
            "1700003600",
        ]
    )
    require(rc == 0)
    rc, q_after_reval = _vault(
        vdir, "query", origin="earth.test", path="/reference", audience="mars-region", now="1700000165", uncertainty="5"
    )
    require(rc == 0 and q_after_reval["status"] == "hit" and (q_after_reval["age_s"] == 15))
    return {
        "now": 1700000150,
        "expires_at": 1700003600,
        "query_now": 1700000165,
        "expected_status": q_after_reval["status"],
        "expected_age_s": q_after_reval["age_s"],
    }


def _verify_revocation(vdir: Path, pkcs8_hex: str) -> dict[str, Any]:
    rev_payload = {
        "revocation_id": "rev-earth-001",
        "origin": "earth.test",
        "publisher_id": "pub-earth",
        "seq": 1,
        "issued_at": 1700000200,
        "revoke_bundle_id": "bundle-earth-v1",
        "revoke_path": None,
        "revoke_before_version": None,
        "reason": "errata-recall",
    }
    rc, signed_rev = run_vault_cli(["sign-revocation", "--key", pkcs8_hex, "--in", "-"], rev_payload)
    require(rc == 0)
    canonical_rev = canonical_revocation_json(signed_rev["payload"])
    signing_input_rev = REVOCATION_DOMAIN + canonical_rev

    rc, _ = _vault(vdir, "revoke", signed_rev, in_="-")
    require(rc == 0)
    rc, q_after_rev = _vault(
        vdir, "query", origin="earth.test", path="/reference", audience="mars-region", now="1700000210", uncertainty="5"
    )
    require(rc == 0 and q_after_rev["status"] == "revoked")
    return {
        "domain_prefix_hex": REVOCATION_DOMAIN.hex(),
        "canonical_json_sha256": hashlib.sha256(canonical_rev).hexdigest(),
        "signing_input_sha256": hashlib.sha256(signing_input_rev).hexdigest(),
        "signed_revocation": signed_rev,
        "post_revocation_query_status": q_after_rev["status"],
    }


def _verify_replay_rejected(vdir: Path, signed_v1: dict[str, Any]) -> None:
    rc_rep, err_rep = _vault(vdir, "ingest", signed_v1, in_="-", now="1700000220", uncertainty="5")
    require(rc_rep != 0 and "replay_rejected" in err_rep["error"])


def _verify_action_lifecycle(vdir: Path) -> dict[str, Any]:
    rc, a0 = _vault(
        vdir,
        "action-create",
        id="act-vec-001",
        origin="earth.test",
        path="/api/actions",
        payload='{"item":"config-entry","qty":2}',
        expected_rev="1",
        now="1700000300",
    )
    require(rc == 0 and a0["status"] == "queued")
    rc_bad_tr, err_bad_tr = _vault(
        vdir, "action-transition", id="act-vec-001", to="confirmed", now="1700000301", note="illegal skip"
    )
    require(rc_bad_tr != 0 and "invalid_transition" in err_bad_tr["error"])
    rc, a1 = _vault(vdir, "action-transition", id="act-vec-001", to="in_flight", now="1700000302", note="dispatched")
    require(rc == 0 and a1["status"] == "in_flight" and (a1["attempts"] == 1))
    rc, a2 = _vault(
        vdir, "action-transition", id="act-vec-001", to="uncertain", now="1700000305", note="link lost before ack"
    )
    require(rc == 0 and a2["status"] == "uncertain")
    rc, a3 = _vault(
        vdir,
        "action-transition",
        id="act-vec-001",
        to="confirmed",
        now="1700000400",
        note="reconciled via idempotency key",
        commit_seq="1",
        committed_rev="2",
        deduplicated="true",
    )
    require(rc == 0 and a3["status"] == "confirmed" and (a3["deduplicated"] is True))
    return {"action_id": "act-vec-001", "invalid_transition_error_substr": "invalid_transition", "final_record": a3}


def build_vault_vectors(existing_keys: dict[str, Any] | None = None) -> dict[str, Any]:
    with tempfile.TemporaryDirectory(prefix="nearnet-vec-vault-") as td:
        vdir = Path(td) / "vault_state"
        pkcs8_hex, pub_hex, rogue_pkcs8_hex, rogue_pub_hex = _load_or_generate_keys(existing_keys)
        pub_key_fp = hashlib.sha256(pub_hex.encode("ascii")).hexdigest()[:16]
        acl_rules, acl_checks = _setup_vault_and_acl(vdir, pub_hex, rogue_pub_hex)

        bundle_v1_payload = _bundle_v1_payload()
        signed_v1 = _sign_bundle(vdir, pkcs8_hex, bundle_v1_payload)
        canonical_b1 = canonical_bundle_json(signed_v1["payload"])
        signing_input_b1 = BUNDLE_DOMAIN + canonical_b1

        signed_rogue, tampered_v1 = _verify_negative_ingests(vdir, bundle_v1_payload, signed_v1, rogue_pkcs8_hex)
        ingest_v1 = _ingest_initial_bundle(vdir, signed_v1)
        query_results = _run_query_specs(vdir)
        revalidation = _verify_revalidation_304(vdir)
        revocation = _verify_revocation(vdir, pkcs8_hex)
        _verify_replay_rejected(vdir, signed_v1)
        action_lifecycle = _verify_action_lifecycle(vdir)

        return {
            "keys": {
                "note": TEST_PUB_KEY_COMMENT,
                "pkcs8_hex": pkcs8_hex,
                "public_key_hex": pub_hex,
                "publisher_key_fp": pub_key_fp,
                "rogue_pkcs8_hex": rogue_pkcs8_hex,
                "rogue_public_key_hex": rogue_pub_hex,
            },
            "acl_rules": acl_rules,
            "acl_checks": acl_checks,
            "bundle_v1": {
                "domain_prefix_hex": BUNDLE_DOMAIN.hex(),
                "canonical_json_sha256": hashlib.sha256(canonical_b1).hexdigest(),
                "signing_input_sha256": hashlib.sha256(signing_input_b1).hexdigest(),
                "signed_bundle": signed_v1,
                "expected_ingest": ingest_v1,
            },
            "negative_ingests": {
                "rogue_signed_bundle": signed_rogue,
                "rogue_expected_error_substr": "unauthorized_publisher_origin",
                "tampered_signed_bundle": tampered_v1,
                "tampered_expected_error_substr": "invalid_signature",
                "replay_v1_expected_error_substr": "replay_rejected",
            },
            "queries": query_results,
            "revalidation_304_within_grant": revalidation,
            "revocation_v1": revocation,
            "action_lifecycle": action_lifecycle,
        }
