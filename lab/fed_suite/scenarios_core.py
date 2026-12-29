"""Core federation scenarios: peering, route ACL denial, and independent policies."""

from __future__ import annotations

import contextlib
import socket
import time
from pathlib import Path
from typing import Any

from _shared import require, wait_until

from .harness import (
    PROTOCOL_VERSION,
    PeerProcess,
    connect_bidirectional,
    publish_frame,
    wire_recv_frame,
    wire_send_frame,
)


def scenario_fresh_mars_peering_during_earth_outage(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    # Start Earth hub then take it completely offline before the Mars and station peers are created.
    earth = PeerProcess("earth-hub", root / "earth-hub")
    earth.start(stack)
    dead_earth_addr = earth.fed_addr
    earth.stop()

    host, port_s = dead_earth_addr.rsplit(":", 1)
    earth_unreachable = False
    try:
        with socket.create_connection((host, int(port_s)), timeout=0.5):
            pass
    except OSError:
        earth_unreachable = True
    require(earth_unreachable, "earth-hub must be offline")

    # Provision a surface network and an orbital station during Earth outage with out-of-band per-peer trust only.
    alpha = PeerProcess("mars-alpha", root / "mars-alpha")
    beta = PeerProcess("station-relay", root / "station-relay")
    alpha.start(stack)
    beta.start(stack)

    alpha.add_peer("earth-hub", dead_earth_addr, [earth.cert_path], ["earth.pub/*"], ["mars.public/*"])
    connect_bidirectional(
        alpha,
        beta,
        a_import=["station.ops/*"],
        a_export=["mars.public/*"],
        b_import=["mars.public/*"],
        b_export=["station.ops/*"],
    )

    base_alpha = alpha.metrics()

    r_pub = alpha.publish(
        "pub-doc-01",
        "mars.public/bulletin-01",
        "pressure_pa=610;temp_c=-63",
        ttl_s=600,
        classification="public_export",
        export_grant=True,
    )
    require(r_pub["ok"] and r_pub["federated"] is True)
    require(set(r_pub["queued_peers"]) == {"earth-hub", "station-relay"})

    r_priv = alpha.publish(
        "priv-msg-01",
        "mars.public/bulletin-01",
        "private-internal-note",
        ttl_s=600,
        classification="private",
        export_grant=True,
    )
    require(r_priv["ok"] and r_priv["federated"] is False)

    r_nogrant = alpha.publish(
        "nogrant-msg-01",
        "mars.public/bulletin-01",
        "ungranted-draft",
        ttl_s=600,
        classification="public_export",
        export_grant=False,
    )
    require(r_nogrant["ok"] and r_nogrant["federated"] is False)

    require(wait_until(lambda: beta.get("pub-doc-01")["found"]))
    got = beta.get("pub-doc-01")
    require(got["item"]["payload"] == "pressure_pa=610;temp_c=-63")
    require(not beta.get("priv-msg-01")["found"])
    require(not beta.get("nogrant-msg-01")["found"])

    reply = beta.publish(
        "relay-pass-01",
        "station.ops/pass",
        "next_contact_s=540",
        ttl_s=600,
        classification="public_export",
        export_grant=True,
    )
    require(reply["queued_peers"] == ["mars-alpha"])
    lookup = {"cmd": "get", "id": "relay-pass-01"}
    require(wait_until(lambda: alpha.ctl(lookup)["found"]))
    received = alpha.ctl(lookup)["item"]
    require(received["origin"] == "station-relay" and received["payload"] == "next_contact_s=540")
    require(got["item"]["origin"] == "mars-alpha")
    st_alpha = alpha.status()
    non_pub_delta = st_alpha["metrics"]["non_public_blocked"] - base_alpha["non_public_blocked"]
    require(st_alpha["queues"]["station-relay"]["items"] == 0)
    require(st_alpha["queues"]["earth-hub"]["items"] == 1)
    require(non_pub_delta >= 2)

    return {
        "earth_unreachable": earth_unreachable,
        "mars_direct_delivery": True,
        "station_to_mars_delivery": True,
        "peers": [got["item"]["origin"], received["origin"]],
        "earth_queue_retained_during_outage": st_alpha["queues"]["earth-hub"]["items"],
        "non_public_blocked_delta": non_pub_delta,
    }


def scenario_unauthorized_route_denial(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    a = PeerProcess("station-a", root / "station-a")
    b = PeerProcess("station-b", root / "station-b")
    a.start(stack)
    b.start(stack)

    connect_bidirectional(
        a,
        b,
        a_import=["mars.weather/*"],
        a_export=["mars.weather/*", "mars.restricted/*"],
        b_import=["mars.weather/*"],
        b_export=["mars.weather/*"],
    )

    base_a = a.metrics()
    base_b = b.metrics()

    require(a.publish("wx-1", "mars.weather/ok", "clear", ttl_s=300)["ok"])
    require(a.publish("sec-1", "mars.restricted/ops", "denied-route-data", ttl_s=300)["ok"])

    require(wait_until(lambda: b.get("wx-1")["found"] and a.status()["queues"]["station-b"]["items"] == 0))
    require(not b.get("sec-1")["found"])

    now_s = int(time.time())
    with a.connect_to(b) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "station-a"})
        ack = wire_recv_frame(s)
        require(ack["type"] == "hello_ack")

        wire_send_frame(
            s,
            publish_frame(
                "station-a", "probe-acl", "mars.restricted/probe", 50, "probe", created_at=now_s, expires_at=now_s + 300
            ),
        )
        nack_acl = wire_recv_frame(s)
        require(nack_acl["type"] == "nack" and nack_acl["code"] == "unauthorized_route")

        wire_send_frame(
            s,
            publish_frame(
                "station-a",
                "probe-priv",
                "mars.weather/ok",
                51,
                "secret",
                created_at=now_s,
                expires_at=now_s + 300,
                classification="private",
            ),
        )
        nack_priv = wire_recv_frame(s)
        require(nack_priv["type"] == "nack" and nack_priv["code"] == "non_public_export")

    m_a = a.metrics()
    m_b = b.metrics()
    acl_delta = m_b["acl_denied"] - base_b["acl_denied"]
    non_pub_delta = m_b["non_public_blocked"] - base_b["non_public_blocked"]
    nack_delta = m_a["remote_nacks"] - base_a["remote_nacks"]
    require(acl_delta >= 2)
    require(non_pub_delta >= 1)
    require(nack_delta >= 1)

    return {
        "authorized_item_delivered": True,
        "unauthorized_item_absent": not b.get("sec-1")["found"],
        "unauthorized_route_nack_code": nack_acl["code"],
        "non_public_nack_code": nack_priv["code"],
        "receiver_acl_denied_delta": acl_delta,
        "sender_remote_nacks_delta": nack_delta,
    }


def scenario_independent_policies(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    orig = PeerProcess("origin-a", root / "origin-a")
    peer_b = PeerProcess("peer-b", root / "peer-b")
    peer_c = PeerProcess("peer-c", root / "peer-c")
    down_d = PeerProcess("down-d", root / "down-d")
    for n in (orig, peer_b, peer_c, down_d):
        n.start(stack)

    # Peer B: public data only, strict TTL <= 120s, payload <= 64B, NO transit.
    connect_bidirectional(
        orig,
        peer_b,
        a_import=[],
        a_export=["mars.public/*", "mars.sync/*"],
        b_import=["mars.public/*"],
        b_export=[],
        b_transit=False,
        b_max_ttl_s=120,
        b_max_item_bytes=64,
    )
    # Peer C: sync only, TTL <= 3600s, payload <= 4096B, transit ALLOWED.
    connect_bidirectional(
        orig,
        peer_c,
        a_import=[],
        a_export=["mars.public/*", "mars.sync/*"],
        b_import=["mars.sync/*"],
        b_export=[],
        b_transit=True,
        b_max_ttl_s=3600,
        b_max_item_bytes=4096,
    )
    # Downstream D connected to both B and C.
    connect_bidirectional(
        peer_b,
        down_d,
        a_import=[],
        a_export=["mars.public/*"],
        b_import=["mars.public/*"],
        b_export=[],
        a_transit=False,
    )
    connect_bidirectional(
        peer_c, down_d, a_import=[], a_export=["mars.sync/*"], b_import=["mars.sync/*"], b_export=[], a_transit=True
    )

    base_b = peer_b.metrics()
    base_c = peer_c.metrics()

    # Five items exercising each independent restriction cleanly without check-order coupling:
    # 1. sci-ok: accepted by B (not transited to D), ACL-denied by C.
    # 2. sci-long-ttl: on B's allowed route, violates B's max_ttl_s=120; ACL-denied by C.
    # 3. sci-big: on B's allowed route, violates B's max_item_bytes=64; ACL-denied by C.
    # 4. ops-short: within B's TTL/size caps so B rejects strictly by route ACL; accepted+transited by C.
    # 5. ops-transit: long TTL accepted+transited by C to D, rejected by B.
    require(orig.publish("sci-ok", "mars.public/data-1", "ok-16b", ttl_s=60)["ok"])
    require(orig.publish("sci-long-ttl", "mars.public/data-2", "ttl", ttl_s=600)["ok"])
    require(orig.publish("sci-big", "mars.public/data-3", "X" * 200, ttl_s=60)["ok"])
    require(orig.publish("ops-short", "mars.sync/short-1", "ops-s", ttl_s=60)["ok"])
    require(orig.publish("ops-transit", "mars.sync/plan-1", "ops-ok", ttl_s=600)["ok"])

    require(
        wait_until(
            lambda: (
                peer_b.get("sci-ok")["found"]
                and down_d.get("ops-short")["found"]
                and down_d.get("ops-transit")["found"]
                and (orig.status()["queues"]["peer-b"]["items"] == 0)
                and (orig.status()["queues"]["peer-c"]["items"] == 0)
            )
        )
    )
    peer_b.ctl({"cmd": "flush"})

    require(peer_b.get("sci-ok")["found"])
    require(not peer_b.get("sci-long-ttl")["found"])
    require(not peer_b.get("sci-big")["found"])
    require(not peer_b.get("ops-short")["found"])
    require(not peer_b.get("ops-transit")["found"])

    require(not peer_c.get("sci-ok")["found"])
    require(not peer_c.get("sci-long-ttl")["found"])
    require(not peer_c.get("sci-big")["found"])
    require(peer_c.get("ops-short")["found"])
    require(peer_c.get("ops-transit")["found"])

    require(not down_d.get("sci-ok")["found"])
    ops_d = down_d.get("ops-transit")
    require(ops_d["found"] and ops_d["item"]["path"] == ["origin-a", "peer-c"])

    m_b = peer_b.metrics()
    m_c = peer_c.metrics()
    b_policy_delta = m_b["policy_rejected"] - base_b["policy_rejected"]
    b_acl_delta = m_b["acl_denied"] - base_b["acl_denied"]
    c_acl_delta = m_c["acl_denied"] - base_c["acl_denied"]
    require(b_policy_delta >= 2)
    require(b_acl_delta >= 1)
    require(c_acl_delta >= 3)

    return {
        "peer_b_accepted_allowed_science": True,
        "peer_b_rejected_excess_ttl_and_size": True,
        "peer_b_rejected_unlisted_ops_route": True,
        "peer_b_policy_rejected_delta": b_policy_delta,
        "peer_b_acl_denied_delta": b_acl_delta,
        "peer_c_acl_denied_delta": c_acl_delta,
        "peer_b_transit_blocked_downstream": True,
        "peer_c_transit_path": ops_d["item"]["path"],
    }
