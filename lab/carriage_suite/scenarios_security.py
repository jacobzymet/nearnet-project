"""Carriage security scenarios: S3 public-only/mTLS, S4 partition revocation, S5 stale replay."""

from __future__ import annotations

import copy
import json
from typing import TYPE_CHECKING

from _shared import require, wait_until

from .harness import carriage_raw_send_probe, carriage_sign_bundle, carriage_sign_revocation, make_item, wait_for_sync

if TYPE_CHECKING:
    from .scenarios import CarriageContext


def scenario_s3_public_only_and_mtls(ctx: CarriageContext, bundle_v1: dict) -> dict:
    non_public_results = {}
    for label, cc, online_only, priv_p in [
        ("cache_control_private", "private, max-age=60", False, None),
        ("cache_control_no_store", "no-store", False, None),
        ("online_only_flag", "public, max-age=60", True, None),
        ("private_principal", "public, max-age=60", False, "user-01"),
    ]:
        b_np = ctx.sign_bundle(
            f"bundle-{label}",
            99,
            [
                make_item(
                    f"/public/{label}",
                    label,
                    f"secret-{label}",
                    cache_control=cc,
                    online_only=online_only,
                    private_principal=priv_p,
                )
            ],
        )
        r_np = ctx.earth.publish_bundle(b_np)
        require(r_np["ok"] is False and r_np["code"] == "non_public_item_rejected", (label, r_np))
        non_public_results[label] = r_np["code"]

    raw_ctl_res = ctx.earth.ctl(
        {"cmd": "publish", "id": "raw-1", "route": "archive.public/earth.test", "payload": "UNPROTECTED_ARBITRARY_DATA"}
    )
    require(raw_ctl_res["ok"] is False and raw_ctl_res["code"] == "unknown_or_forbidden_cmd", raw_ctl_res)

    missing_bundle_res = ctx.earth.ctl(
        {"cmd": "publish_bundle", "route": "archive.public/earth.test", "payload": "UNPROTECTED_ARBITRARY_DATA"}
    )
    require(
        missing_bundle_res["ok"] is False and missing_bundle_res["code"] == "unprotected_payload_rejected",
        missing_bundle_res,
    )

    raw_wire_item = {
        "version": 1,
        "id": "raw-unprotected-probe-1",
        "route": "archive.public/earth.test",
        "origin": "earth",
        "seq": 9001,
        "classification": "public_export",
        "export_grant": True,
        "created_at": ctx.now_s,
        "expires_at": ctx.now_s + 600,
        "hop_limit": 4,
        "path": ["earth"],
        "payload": "ARBITRARY_UNPROTECTED_WIRE_PAYLOAD",
    }
    raw_wire_resp = carriage_raw_send_probe(
        "earth", ctx.earth.cert, ctx.earth.key, "relay", ctx.relay.cert, ctx.relay.fed_addr, raw_wire_item
    )
    require(raw_wire_resp["ok"] is True, raw_wire_resp)
    ctx.relay.sync()
    ctx.mars.sync()
    relay_after_raw = ctx.relay.status()
    require(raw_wire_resp["frame"]["code"] == "policy_rejected")
    require(relay_after_raw["fed_metrics"]["policy_rejected"] >= 1)
    require(relay_after_raw["fed_items_count"] == 0, "unprotected item must be purged from fed store")
    require(relay_after_raw["fed_queues"].get("mars", {}).get("items", 0) == 0)

    tampered = copy.deepcopy(bundle_v1)
    tampered["payload"]["bundle_id"] = "bundle-tampered"
    tampered["payload"]["version"] = 50
    res_tampered = ctx.earth.publish_bundle(tampered)
    require(res_tampered["ok"] is False and res_tampered["code"] == "signature_or_publisher_rejected", res_tampered)

    wrong_pub_bundle = carriage_sign_bundle(
        ctx.pub_rogue["pkcs8_hex"],
        {
            "bundle_id": "bundle-rogue-origin",
            "origin": "earth.test",
            "publisher_id": "pub-rogue",
            "version": 51,
            "issued_at": ctx.now_s - 5,
            "expires_at": ctx.now_s + 3600,
            "audience": "mars-region",
            "items": [make_item("/public/spoof", "Spoof", "spoofed")],
        },
    )
    res_wrong_pub = ctx.earth.publish_bundle(wrong_pub_bundle)
    require(res_wrong_pub["ok"] is False and res_wrong_pub["code"] == "signature_or_publisher_rejected", res_wrong_pub)

    rogue_probe = carriage_raw_send_probe(
        "rogue", ctx.rogue_cert, ctx.rogue_key, "mars", ctx.mars.cert, ctx.mars.fed_addr, raw_wire_item
    )
    require(rogue_probe["ok"] is False, rogue_probe)
    require(rogue_probe["stage"] in ("tls_handshake", "hello_write", "hello_read"), rogue_probe)
    require(
        (
            "AlertReceived" in rogue_probe.get("error", "")
            or "UnknownCA" in rogue_probe.get("error", "")
            or rogue_probe["stage"] == "tls_handshake"
        ),
        rogue_probe,
    )
    require(
        wait_until(lambda: ctx.mars.status()["fed_metrics"]["tls_rejected"] >= 1, timeout_s=5.0, poll_s=0.03),
        "timed out waiting for mars tls_rejected increment",
    )
    mars_after_rogue = ctx.mars.status()
    require(mars_after_rogue["fed_metrics"]["tls_rejected"] >= 1)

    return {
        "passed": True,
        "non_public_blocked": non_public_results,
        "raw_ctl_publish_code": raw_ctl_res["code"],
        "missing_bundle_ctl_code": missing_bundle_res["code"],
        "wire_unprotected_payload_denied_before_persistence": {
            "nack": raw_wire_resp["frame"]["code"],
            "relay_fed_items_remaining": relay_after_raw["fed_items_count"],
        },
        "tampered_signature_code": res_tampered["code"],
        "unauthorized_publisher_origin_code": res_wrong_pub["code"],
        "untrusted_mtls_peer_rejected": {
            "probe_stage": rogue_probe["stage"],
            "mars_tls_rejected_count": mars_after_rogue["fed_metrics"]["tls_rejected"],
        },
    }


def scenario_s4_partition_revocation(ctx: CarriageContext) -> tuple[dict, dict, dict]:
    require(ctx.relay.ctl({"cmd": "partition", "peer_id": "mars"})["ok"])
    require(ctx.mars.ctl({"cmd": "partition", "peer_id": "relay"})["ok"])

    mars_during_partition_hit = ctx.mars.query("earth.test", "/public/reference", audience="mars-region")
    require(mars_during_partition_hit["status"] == "hit" and mars_during_partition_hit["allowed"] is True)

    bundle_v4_pending = ctx.sign_bundle(
        "bundle-v4-pending",
        4,
        [make_item("/public/pending-retract", "Pending Retract", "should-be-purged-before-delivery")],
        issued_at=ctx.now_s - 2,
    )
    pub_v4 = ctx.earth.publish_bundle(bundle_v4_pending, hop_limit=4)
    require(pub_v4["ok"] and pub_v4["forwarded"] is True)

    wait_for_sync(
        ctx.earth,
        ctx.relay,
        until=lambda: ctx.relay.status()["fed_queues"].get("mars", {}).get("items", 0) == 1,
        message="timed out waiting for bundle-v4-pending queued on relay for partitioned mars",
    )

    rev_1 = carriage_sign_revocation(
        ctx.pub_earth["pkcs8_hex"],
        {
            "revocation_id": "rev-1",
            "origin": "earth.test",
            "publisher_id": "pub-earth",
            "seq": 1,
            "issued_at": ctx.now_s,
            "revoke_bundle_id": "bundle-v1",
            "revoke_path": "/public/reference",
            "revoke_before_version": None,
            "reason": "superseded_safety_notice",
        },
    )
    rev_2 = carriage_sign_revocation(
        ctx.pub_earth["pkcs8_hex"],
        {
            "revocation_id": "rev-2",
            "origin": "earth.test",
            "publisher_id": "pub-earth",
            "seq": 2,
            "issued_at": ctx.now_s,
            "revoke_bundle_id": "bundle-v4-pending",
            "revoke_path": "/public/pending-retract",
            "revoke_before_version": None,
            "reason": "retracted_during_partition",
        },
    )
    for rev in (rev_1, rev_2):
        require(
            ctx.earth.ctl(
                {
                    "cmd": "publish_revocation",
                    "revocation": rev,
                    "route": "archive.revocations/earth.test",
                    "hop_limit": 4,
                }
            )["ok"]
        )

    wait_for_sync(
        ctx.earth,
        ctx.relay,
        until=lambda: ctx.relay.status()["vault_max_revocation_seq"].get("earth.test") == 2,
        message="timed out waiting for rev-1 and rev-2 delivery earth -> relay during relay<->mars partition",
    )

    relay_part_st = ctx.relay.status()
    require(relay_part_st["fed_queues"].get("mars", {}).get("items") == 2, relay_part_st["fed_queues"])
    require(ctx.relay.query("earth.test", "/public/reference")["status"] == "revoked")
    require(ctx.mars.query("earth.test", "/public/reference")["status"] == "hit")

    require(ctx.mars.ctl({"cmd": "heal", "peer_id": "relay"})["ok"])
    require(ctx.relay.ctl({"cmd": "heal", "peer_id": "mars"})["ok"])

    wait_for_sync(
        ctx.relay,
        ctx.mars,
        until=lambda: (
            ctx.mars.status()["vault_max_revocation_seq"].get("earth.test") == 2
            and ctx.relay.status()["fed_queues"].get("mars", {}).get("items", 0) == 0
        ),
        message="timed out waiting for queued revocations delivered to mars after heal",
    )

    mars_after_rev = ctx.mars.query("earth.test", "/public/reference", audience="mars-region")
    require(mars_after_rev["status"] == "revoked")
    require(mars_after_rev["allowed"] is False and mars_after_rev["body_utf8"] is None)

    require(ctx.mars.status()["vault_max_bundle_version"].get("earth.test") == 1)
    mars_pending_retract = ctx.mars.query("earth.test", "/public/pending-retract", audience="mars-region")
    require(mars_pending_retract["status"] in ("revoked", "miss"), mars_pending_retract)
    require(mars_pending_retract["allowed"] is False and mars_pending_retract["body_utf8"] is None)

    doc_v5_body = "<h1>Synthetic Reference Document v5</h1><p>Post-revocation verified update.</p>"
    bundle_v5 = ctx.sign_bundle(
        "bundle-v5", 5, [make_item("/public/reference-v5", "Reference Document v5", doc_v5_body)], issued_at=ctx.now_s
    )
    require(ctx.earth.publish_bundle(bundle_v5, hop_limit=4)["ok"])
    wait_for_sync(
        ctx.earth,
        ctx.relay,
        ctx.mars,
        until=lambda: ctx.mars.status()["vault_max_bundle_version"].get("earth.test") == 5,
        message="timed out waiting for bundle-v5 delivery to mars",
    )
    mars_v5_hit = ctx.mars.query("earth.test", "/public/reference-v5", audience="mars-region")
    require(mars_v5_hit["status"] == "hit" and mars_v5_hit["body_utf8"] == doc_v5_body)

    result = {
        "passed": True,
        "read_before_revocation": mars_during_partition_hit["status"],
        "relay_queued_items_during_partition_after_purge": relay_part_st["fed_queues"]["mars"]["items"],
        "read_after_heal_and_revocation": {
            "status": mars_after_rev["status"],
            "allowed": mars_after_rev["allowed"],
            "reason": mars_after_rev["reason"],
        },
        "retracted_pending_bundle_status_on_mars": mars_pending_retract["status"],
        "replacement_v5_status_on_mars": mars_v5_hit["status"],
    }
    return rev_1, bundle_v5, result


def scenario_s5_stale_replay_after_restart(ctx: CarriageContext, bundle_v1: dict, bundle_v5: dict, rev_1: dict) -> dict:
    # A late independent v4 must cross both hops after v5 has already arrived.
    late_path = "/public/delayed"
    late = carriage_sign_bundle(
        ctx.pub_earth["pkcs8_hex"],
        {
            **bundle_v5["payload"],
            "bundle_id": "delayed-v4",
            "version": 4,
            "items": [make_item(late_path, "Delayed", "late independent body")],
        },
    )
    published = ctx.earth.publish_bundle(late, hop_limit=4)
    require(published["ok"] and published["forwarded"], published)

    def late_delivered() -> bool:
        ctx.earth.sync()
        ctx.relay.sync()
        ctx.mars.sync()
        return ctx.mars.query("earth.test", late_path).get("body_utf8") == "late independent body"

    require(wait_until(late_delivered, timeout_s=5.0, poll_s=0.03), "independent delayed bundle did not arrive")
    ctx.mars.stop()
    ctx.mars.start()
    require(ctx.mars.query("earth.test", late_path).get("body_utf8") == "late independent body", "lost delayed body")

    mars_post_restart_st = ctx.mars.status()
    require(mars_post_restart_st["vault_max_bundle_version"].get("earth.test") == 5)
    require(mars_post_restart_st["vault_max_revocation_seq"].get("earth.test") == 2)
    require(ctx.mars.query("earth.test", "/public/reference")["status"] == "revoked")
    require(ctx.mars.query("earth.test", "/public/reference-v5")["status"] == "hit")

    def _probe(item_id: str, route: str, origin: str, seq: int, path: list[str], payload_obj: dict) -> dict:
        resp = carriage_raw_send_probe(
            "relay",
            ctx.relay.cert,
            ctx.relay.key,
            "mars",
            ctx.mars.cert,
            ctx.mars.fed_addr,
            {
                "version": 1,
                "id": item_id,
                "route": route,
                "origin": origin,
                "seq": seq,
                "classification": "public_export",
                "export_grant": True,
                "created_at": ctx.now_s,
                "expires_at": ctx.now_s + 1800,
                "hop_limit": 2,
                "path": path,
                "payload": json.dumps(payload_obj),
            },
        )
        require(resp["ok"] is True, resp)
        return resp

    replay_late = _probe(
        "bundle:earth.test:delayed-replay",
        "archive.public/earth.test",
        "relay",
        9100,
        ["relay"],
        {"carriage_kind": "signed_bundle", "bundle": late},
    )
    require(replay_late["frame"].get("code") == "policy_rejected", replay_late)

    p5a = _probe(
        "bundle:earth.test:stale-replay-after-restart-v1",
        "archive.public/earth.test",
        "earth",
        9101,
        ["earth", "relay"],
        {"carriage_kind": "signed_bundle", "bundle": bundle_v1},
    )
    ctx.mars.sync()
    require(p5a["frame"]["code"] == "policy_rejected", p5a)
    require(ctx.mars.query("earth.test", "/public/reference")["status"] == "revoked")

    p5b = _probe(
        "rev:earth.test:stale-rev-replay-after-restart-1",
        "archive.revocations/earth.test",
        "earth",
        9102,
        ["earth", "relay"],
        {"carriage_kind": "signed_revocation", "revocation": rev_1},
    )
    ctx.mars.sync()
    require(p5b["frame"]["code"] == "policy_rejected", p5b)

    p5c = _probe(
        "bundle:earth.test:bundle-v5",
        "archive.public/earth.test",
        "earth",
        9103,
        ["earth", "relay"],
        {"carriage_kind": "signed_bundle", "bundle": bundle_v5},
    )
    require(p5c["frame"]["type"] == "nack" and p5c["frame"]["code"] == "duplicate_replay", p5c)

    return {
        "passed": True,
        "independent_delayed_bundle_survived_restart": True,
        "post_restart_watermarks": {
            "max_bundle_version": mars_post_restart_st["vault_max_bundle_version"],
            "max_revocation_seq": mars_post_restart_st["vault_max_revocation_seq"],
        },
        "stale_signed_bundle_with_fresh_fed_id_rejected": True,
        "stale_signed_revocation_with_fresh_fed_id_rejected": True,
        "replay_nacks": [p5a["frame"]["code"], p5b["frame"]["code"]],
        "duplicate_fed_id_nack_code": p5c["frame"]["code"],
        "revoked_doc_still_denied_after_replay": ctx.mars.query("earth.test", "/public/reference")["status"],
    }
