"""Topology setup, S1 multi-hop carriage, S2 operator ACLs, and suite orchestration."""

from __future__ import annotations

import contextlib
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from _shared import require

from .harness import (
    ChainNode,
    carriage_keygen,
    carriage_sign_bundle,
    gen_synthetic_tls_identity,
    make_item,
    start_chain,
    wait_for_sync,
)
from .scenarios_security import (
    scenario_s3_public_only_and_mtls,
    scenario_s4_partition_revocation,
    scenario_s5_stale_replay_after_restart,
)


@dataclass
class CarriageContext:
    earth: ChainNode
    relay: ChainNode
    mars: ChainNode
    rogue_cert: Path
    rogue_key: Path
    pub_earth: dict
    pub_rogue: dict
    now_s: int

    def sign_bundle(self, bundle_id: str, version: int, items: list[dict], *, issued_at: int | None = None) -> dict:
        return carriage_sign_bundle(
            self.pub_earth["pkcs8_hex"],
            {
                "bundle_id": bundle_id,
                "origin": "earth.test",
                "publisher_id": "pub-earth",
                "version": version,
                "issued_at": self.now_s - 5 if issued_at is None else issued_at,
                "expires_at": self.now_s + 3600,
                "audience": "mars-region",
                "items": items,
            },
        )


def setup_topology(root: Path, stack: contextlib.ExitStack) -> CarriageContext:
    earth, relay, mars = start_chain(root, stack)
    rogue_cert, rogue_key = gen_synthetic_tls_identity(root / "certs", "rogue")
    pub_earth = carriage_keygen()
    pub_rogue = carriage_keygen()

    for h in (earth, relay, mars):
        for pub_id, pk_hex, origins in (
            ("pub-earth", pub_earth["public_key_hex"], ["earth.test"]),
            ("pub-rogue", pub_rogue["public_key_hex"], ["rogue.test"]),
        ):
            r = h.ctl(
                {"cmd": "add_publisher", "publisher_id": pub_id, "public_key_hex": pk_hex, "allowed_origins": origins}
            )
            require(r["ok"], r)

    acl_plan = [
        (earth, "earth.test", "/", "mars-region", True, True, True, True),
        (earth, "earth.test", "/no-export", "mars-region", True, True, True, False),
        (earth, "earth.test", "/no-reach", "mars-region", False, False, False, True),
        (earth, "earth.test", "/no-store", "mars-region", True, False, False, True),
        (relay, "earth.test", "/", "mars-region", True, True, True, True),
        (relay, "earth.test", "/local-only", "mars-region", True, True, True, False),
        (mars, "earth.test", "/", "mars-region", True, True, True, False),
        (mars, "earth.test", "/public/reference", "guest-region", True, True, True, False),
        (mars, "earth.test", "/staged", "mars-region", True, True, False, False),
    ]
    for h, origin, prefix, aud, reach, store, serve, forward in acl_plan:
        resp = h.ctl(
            {
                "cmd": "set_acl",
                "origin": origin,
                "path_prefix": prefix,
                "audience": aud,
                "reach": reach,
                "store": store,
                "serve": serve,
                "forward": forward,
            }
        )
        require(resp["ok"], resp)

    return CarriageContext(
        earth=earth,
        relay=relay,
        mars=mars,
        rogue_cert=rogue_cert,
        rogue_key=rogue_key,
        pub_earth=pub_earth,
        pub_rogue=pub_rogue,
        now_s=int(time.time()),
    )


def scenario_s1_multihop_carriage(ctx: CarriageContext) -> tuple[dict, dict]:
    doc_body = "<h1>Synthetic Reference Document v1</h1><p>Verified public export.</p>"
    staged_body = "<h1>Staged Bulletin</h1><p>Stored on mars, serve ACL denied.</p>"
    bundle_v1 = ctx.sign_bundle(
        "bundle-v1",
        1,
        [
            make_item("/public/reference", "Reference Document v1", doc_body),
            make_item("/staged/bulletin", "Staged Bulletin", staged_body),
        ],
    )
    pub_v1 = ctx.earth.publish_bundle(bundle_v1, ttl_s=1800, hop_limit=4)
    require(pub_v1["ok"] and pub_v1["forwarded"] and pub_v1["queued_peers"] == ["relay"], pub_v1)

    wait_for_sync(
        ctx.earth,
        ctx.relay,
        ctx.mars,
        until=lambda: ctx.mars.status()["vault_max_bundle_version"].get("earth.test") == 1,
        message="timed out waiting for bundle-v1 delivery earth -> relay -> mars",
    )

    mars_hit = ctx.mars.query("earth.test", "/public/reference", audience="mars-region")
    require(mars_hit["status"] == "hit" and mars_hit["allowed"] is True, mars_hit)
    require(mars_hit["body_utf8"] == doc_body)
    require(mars_hit["version"] == 1 and mars_hit["publisher_id"] == "pub-earth")

    mars_unlisted_aud = ctx.mars.query("earth.test", "/public/reference", audience="unlisted-region")
    require(mars_unlisted_aud["status"] == "acl_serve_denied")
    require(mars_unlisted_aud["allowed"] is False and mars_unlisted_aud["body_utf8"] is None)

    mars_wrong_aud = ctx.mars.query("earth.test", "/public/reference", audience="guest-region")
    require(mars_wrong_aud["status"] == "audience_denied", mars_wrong_aud)
    require(mars_wrong_aud["allowed"] is False and mars_wrong_aud["body_utf8"] is None)

    mars_serve_denied = ctx.mars.query("earth.test", "/staged/bulletin", audience="mars-region")
    require(mars_serve_denied["status"] == "acl_serve_denied")
    require(mars_serve_denied["allowed"] is False and mars_serve_denied["body_utf8"] is None)

    result = {
        "passed": True,
        "earth_queued_peers": pub_v1["queued_peers"],
        "mars_authorized_read": {
            "status": mars_hit["status"],
            "allowed": mars_hit["allowed"],
            "version": mars_hit["version"],
            "publisher_id": mars_hit["publisher_id"],
            "publisher_key_fp": mars_hit["publisher_key_fp"],
            "body_bytes": len(mars_hit["body_utf8"]),
        },
        "mars_default_deny_audience": {"status": mars_unlisted_aud["status"], "allowed": mars_unlisted_aud["allowed"]},
        "mars_publisher_audience_denied": {"status": mars_wrong_aud["status"], "allowed": mars_wrong_aud["allowed"]},
        "mars_serve_acl_denied_on_stored_item": {
            "status": mars_serve_denied["status"],
            "allowed": mars_serve_denied["allowed"],
        },
    }
    return bundle_v1, result


def scenario_s2_operator_acl(ctx: CarriageContext) -> dict:
    def _pub(bundle_id: str, path: str, title: str, body: str, **extra: Any) -> dict[str, Any]:
        bundle = ctx.sign_bundle(bundle_id, extra.pop("version", 2), [make_item(path, title, body)])
        return ctx.earth.ctl({"cmd": "publish_bundle", "bundle": bundle, "route": "archive.public/earth.test", **extra})

    res_no_reach = _pub("bundle-no-reach", "/no-reach/blocked", "No Reach", "blocked")
    require(res_no_reach["ok"] is False and res_no_reach["code"] == "acl_reach_denied", res_no_reach)

    res_no_store = _pub("bundle-no-store", "/no-store/blocked", "No Store", "blocked")
    require(res_no_store["ok"] is False and res_no_store["code"] == "acl_store_denied", res_no_store)

    res_no_export = _pub("bundle-no-export", "/no-export/earth-memo", "Earth Memo", "earth-only-memo")
    require(res_no_export["ok"] is True)
    require(res_no_export["stored_locally"] is True)
    require(res_no_export["forwarded"] is False)
    require(res_no_export["code"] == "acl_forward_denied")
    require(res_no_export["queued_peers"] == [])

    ctx.earth.sync()
    ctx.relay.sync()
    ctx.mars.sync()
    require(ctx.earth.query("earth.test", "/no-export/earth-memo")["status"] == "hit")
    require(ctx.relay.query("earth.test", "/no-export/earth-memo")["status"] == "miss")
    require(ctx.mars.query("earth.test", "/no-export/earth-memo")["status"] == "miss")

    res_relay_only = _pub(
        "bundle-relay-only", "/local-only/relay-brief", "Relay Brief", "relay-local-copy", version=3, hop_limit=4
    )
    require(res_relay_only["ok"] and res_relay_only["forwarded"] is True)

    wait_for_sync(
        ctx.earth,
        ctx.relay,
        until=lambda: ctx.relay.status()["vault_max_bundle_version"].get("earth.test") == 3,
        message="timed out waiting for bundle-relay-only delivery to relay",
    )
    ctx.relay.sync()
    ctx.mars.sync()
    relay_local_read = ctx.relay.query("earth.test", "/local-only/relay-brief")
    mars_denied_fwd_read = ctx.mars.query("earth.test", "/local-only/relay-brief")
    relay_st = ctx.relay.status()
    require(relay_local_read["status"] == "hit" and relay_local_read["body_utf8"] == "relay-local-copy")
    require(mars_denied_fwd_read["status"] == "miss" and mars_denied_fwd_read["allowed"] is False)
    require(relay_st["carriage_metrics"]["acl_forward_denied"] >= 1)
    require(relay_st["fed_queues"].get("mars", {}).get("items", 0) == 0)

    return {
        "passed": True,
        "origin_reach_denied_code": res_no_reach["code"],
        "origin_store_denied_code": res_no_store["code"],
        "origin_forward_denied": {
            "code": res_no_export["code"],
            "stored_locally": res_no_export["stored_locally"],
            "forwarded": res_no_export["forwarded"],
            "relay_status": "miss",
            "mars_status": "miss",
        },
        "relay_forward_denied": {
            "relay_local_status": relay_local_read["status"],
            "mars_status": mars_denied_fwd_read["status"],
            "relay_acl_forward_denied_count": relay_st["carriage_metrics"]["acl_forward_denied"],
        },
    }


def _collect_node_summaries(ctx: CarriageContext) -> dict:
    return {
        name: {
            "carriage_metrics": st["carriage_metrics"],
            "fed_metrics": st["fed_metrics"],
            "vault_items_count": st["vault_items_count"],
            "vault_revocations_count": st["vault_revocations_count"],
        }
        for name, node in (("earth", ctx.earth), ("relay", ctx.relay), ("mars", ctx.mars))
        for st in (node.status(),)
    }


def run_suite(root: Path, stack: contextlib.ExitStack) -> dict:
    ctx = setup_topology(root, stack)
    report: dict = {
        "topology": {
            "nodes": ["earth", "relay", "mars"],
            "hops": ["earth -> relay (mTLS TLS 1.3)", "relay -> mars (mTLS TLS 1.3)"],
            "identities": "disposable synthetic ECDSA P-256 leaf certs + Ed25519 publisher keys",
        },
        "scenarios": {},
    }

    bundle_v1, s1 = scenario_s1_multihop_carriage(ctx)
    report["scenarios"]["s1_multihop_verified_carriage_and_receiver_auth"] = s1
    report["scenarios"]["s2_operator_acl_reach_store_and_denied_forwarding"] = scenario_s2_operator_acl(ctx)
    report["scenarios"]["s3_public_only_and_unprotected_payload_eliminated"] = scenario_s3_public_only_and_mtls(
        ctx, bundle_v1
    )
    rev_1, bundle_v5, s4 = scenario_s4_partition_revocation(ctx)
    report["scenarios"]["s4_signed_revocation_during_partition_queued_and_delivered"] = s4
    report["scenarios"]["s5_signed_stale_replay_rejection_after_restart"] = scenario_s5_stale_replay_after_restart(
        ctx, bundle_v1, bundle_v5, rev_1
    )

    report["node_summaries"] = _collect_node_summaries(ctx)
    report["all_passed"] = all(s["passed"] for s in report["scenarios"].values())
    require(report["all_passed"])
    return report
