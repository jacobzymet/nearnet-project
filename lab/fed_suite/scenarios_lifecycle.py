"""Federation lifecycle scenarios: rotation, expiry/withdrawal, and restart queues."""

from __future__ import annotations

import contextlib
import ssl
import time
from pathlib import Path
from typing import Any

from _shared import require, wait_past_unix_s, wait_until

from .harness import (
    PROTOCOL_VERSION,
    PeerProcess,
    connect_bidirectional,
    gen_peer_cert,
    mtls_connect,
    publish_frame,
    wire_recv_frame,
    wire_send_frame,
)


def scenario_credential_rotation(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    a = PeerProcess("rot-a", root / "rot-a")
    b = PeerProcess("rot-b", root / "rot-b")
    a.start(stack)
    b.start(stack)
    connect_bidirectional(
        a, b, a_import=["mars.rot/*"], a_export=["mars.rot/*"], b_import=["mars.rot/*"], b_export=["mars.rot/*"]
    )

    base_b = b.metrics()

    # Step 1: initial credential A1 delivers item 1.
    require(a.publish("rot-1", "mars.rot/v1", "under-a1", ttl_s=300)["ok"])
    require(wait_until(lambda: b.get("rot-1")["found"]))

    # Step 2: generate new credential A2; verify A2 is rejected BEFORE B adds it.
    old_cert, old_key = a.cert_path, a.key_path
    new_cert, new_key, _ = gen_peer_cert(a.dir, "identity_v2")

    unpinned_rejected = False
    try:
        with mtls_connect(b.fed_addr, b.cert_der, new_cert, new_key) as s:
            wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "rot-a"})
            wire_recv_frame(s)
    except (ssl.SSLError, OSError, EOFError):
        unpinned_rejected = True
    require(unpinned_rejected, "unpinned A2 must be rejected before trust update")

    # Step 3: overlap phase — B trusts [A1, A2]; A switches to A2 via hot reload (no restart).
    b.config["peers"]["rot-a"]["trust_certs"] = [str(old_cert), str(new_cert)]
    b.write_config()
    require(b.ctl({"cmd": "reload"})["ok"])

    a.config["cert_path"] = str(new_cert)
    a.config["key_path"] = str(new_key)
    a.write_config()
    require(a.ctl({"cmd": "reload"})["ok"])

    require(a.publish("rot-2", "mars.rot/v2", "under-a2-overlap", ttl_s=300)["ok"])
    require(wait_until(lambda: b.get("rot-2")["found"]))

    # Step 4: cutover — B removes A1, trusting ONLY [A2].
    b.config["peers"]["rot-a"]["trust_certs"] = [str(new_cert)]
    b.write_config()
    require(b.ctl({"cmd": "reload"})["ok"])

    revoked_rejected = False
    try:
        with mtls_connect(b.fed_addr, b.cert_der, old_cert, old_key) as s:
            wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "rot-a"})
            wire_recv_frame(s)
    except (ssl.SSLError, OSError, EOFError):
        revoked_rejected = True
    require(revoked_rejected, "revoked A1 must be rejected after cutover")

    require(a.publish("rot-3", "mars.rot/v3", "under-a2-cutover", ttl_s=300)["ok"])
    require(wait_until(lambda: b.get("rot-3")["found"]))

    require(wait_until(lambda: b.metrics()["tls_rejected"] - base_b["tls_rejected"] >= 2))
    m_b = b.metrics()
    tls_rej_delta = m_b["tls_rejected"] - base_b["tls_rejected"]
    reload_delta = m_b["reloads"] - base_b["reloads"]
    require(reload_delta >= 2)

    return {
        "pre_overlap_new_cert_rejected": unpinned_rejected,
        "overlap_hot_reload_delivery": True,
        "post_cutover_old_cert_rejected": revoked_rejected,
        "post_cutover_new_cert_delivery": True,
        "receiver_tls_rejected_delta": tls_rej_delta,
        "receiver_reloads_delta": reload_delta,
    }


def scenario_expiry_and_withdrawal(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    a = PeerProcess("ew-a", root / "ew-a")
    b = PeerProcess("ew-b", root / "ew-b")
    c = PeerProcess("ew-c", root / "ew-c")
    for n in (a, b, c):
        n.start(stack)
    connect_bidirectional(
        a, b, a_import=["mars.pub/*"], a_export=["mars.pub/*"], b_import=["mars.pub/*"], b_export=["mars.pub/*"]
    )
    connect_bidirectional(
        b, c, a_import=["mars.pub/*"], a_export=["mars.pub/*"], b_import=["mars.pub/*"], b_export=["mars.pub/*"]
    )

    base_b = b.metrics()
    base_c = c.metrics()

    # 1. Short-TTL expiry across multi-hop using a 3s TTL to avoid sub-second boundary races.
    require(a.publish("exp-1", "mars.pub/brief", "ephemeral", ttl_s=3)["ok"])
    exp_item = a.get("exp-1")
    require(exp_item["found"])
    exp_deadline = int(exp_item["item"]["expires_at"])

    require(wait_until(lambda: c.get("exp-1")["found"]))
    wait_past_unix_s(exp_deadline)

    require(not a.get("exp-1")["found"])
    require(not b.get("exp-1")["found"])
    require(not c.get("exp-1")["found"])
    require(c.metrics()["expired_dropped"] - base_c["expired_dropped"] >= 1)

    # Direct expired publish probe -> Nack("expired").
    now_s = int(time.time())
    with a.connect_to(b) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "ew-a"})
        require(wire_recv_frame(s)["type"] == "hello_ack")
        wire_send_frame(
            s,
            publish_frame(
                "ew-a", "already-exp", "mars.pub/brief", 90, "stale", created_at=now_s - 60, expires_at=now_s - 5
            ),
        )
        nack_exp = wire_recv_frame(s)
        require(nack_exp["type"] == "nack" and nack_exp["code"] == "expired")

    # 2. Multi-hop withdrawal propagation + resurrection rejection + unauthorized origin withdrawal denial.
    require(a.publish("wd-target", "mars.pub/bulletin", "v1", ttl_s=600)["ok"])
    require(a.publish("keep-active", "mars.pub/bulletin", "stay", ttl_s=600)["ok"])
    require(wait_until(lambda: c.get("wd-target")["found"] and c.get("keep-active")["found"]))
    orig_item = b.get("wd-target")["item"]

    with c.connect_to(b) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "ew-c"})
        require(wire_recv_frame(s)["type"] == "hello_ack")
        wire_send_frame(
            s,
            {
                "type": "withdraw",
                "version": PROTOCOL_VERSION,
                "id": "keep-active",
                "route": "mars.pub/bulletin",
                "origin": "ew-c",
                "seq": 10,
                "created_at": now_s,
                "expires_at": now_s + 600,
                "hop_limit": 4,
                "path": ["ew-c"],
                "reason": "forged",
            },
        )
        nack_forged_wd = wire_recv_frame(s)
        require(nack_forged_wd["type"] == "nack" and nack_forged_wd["code"] == "origin_mismatch")
    require(b.get("keep-active")["found"])

    require(a.ctl({"cmd": "withdraw", "id": "wd-target", "route": "mars.pub/bulletin", "reason": "superseded"})["ok"])
    require(
        wait_until(lambda: c.get("wd-target")["status"] == "withdrawn" and b.get("wd-target")["status"] == "withdrawn")
    )

    with a.connect_to(b) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "ew-a"})
        require(wire_recv_frame(s)["type"] == "hello_ack")
        replay_frame = dict(orig_item)
        replay_frame["type"] = "publish"
        replay_frame["path"] = ["ew-a"]
        wire_send_frame(s, replay_frame)
        nack_resurrect = wire_recv_frame(s)
        require(nack_resurrect["type"] == "nack" and nack_resurrect["code"] == "withdrawn")

    m_b = b.metrics()
    require(m_b["withdrawn_rejected"] - base_b["withdrawn_rejected"] >= 1)
    require(m_b["origin_mismatches"] - base_b["origin_mismatches"] >= 1)

    _check_withdrawal_backlog(a, b, c, stack)
    return {
        "withdrawal_backlog_survived_restart": True,
        "short_ttl_expired_all_hops": True,
        "expired_publish_nack_code": nack_exp["code"],
        "forged_withdrawal_nack_code": nack_forged_wd["code"],
        "multihop_withdrawal_propagated": True,
        "resurrection_nack_code": nack_resurrect["code"],
    }


def _check_withdrawal_backlog(
    origin: PeerProcess, relay: PeerProcess, destination: PeerProcess, stack: contextlib.ExitStack
) -> None:
    """A full outbound queue must not lose a second acknowledged withdrawal on restart."""
    route = "mars.pub/bulletin"
    ids = ("retire-first", "retire-second")
    relay.config["peers"][destination.node_id]["max_queue_items"] = 1
    relay.write_config()
    require(relay.ctl({"cmd": "reload"})["ok"])

    def publish_and_drain(item_id: str) -> None:
        require(origin.publish(item_id, route, "retiring", ttl_s=600)["ok"])
        require(wait_until(lambda: destination.get(item_id)["found"]))
        require(wait_until(lambda: relay.status()["queues"][destination.node_id]["items"] == 0))

    for item_id in ids:
        publish_and_drain(item_id)
    require(relay.ctl({"cmd": "partition", "peer_id": destination.node_id})["ok"])
    for item_id in ids:
        require(origin.ctl({"cmd": "withdraw", "id": item_id, "route": route, "reason": "retired"})["ok"])
    require(wait_until(lambda: origin.status()["queues"][relay.node_id]["items"] == 0))
    state = relay.status()
    require(state["queues"][destination.node_id]["items"] == 1)
    require(state["pending_withdrawals"].get(destination.node_id) == 1)

    relay.kill_hard()
    relay.start(stack)
    require(wait_until(lambda: all(destination.get(key)["status"] == "withdrawn" for key in ids)))
    require(wait_until(lambda: relay.status()["queues"][destination.node_id]["items"] == 0))
    require(not relay.status()["pending_withdrawals"])


def scenario_restart_and_bounded_queues(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    sender = PeerProcess("rst-sender", root / "rst-sender")
    receiver = PeerProcess("rst-receiver", root / "rst-receiver")
    sender.start(stack)
    receiver.start(stack)
    recv_addr = receiver.fed_addr

    connect_bidirectional(
        sender,
        receiver,
        a_import=["mars.q/*"],
        a_export=["mars.q/*"],
        b_import=["mars.q/*"],
        b_export=["mars.q/*"],
        a_max_queue_items=3,
    )

    base_sender = sender.metrics()
    receiver.stop()

    r1 = sender.publish("q-1", "mars.q/a", "p1", ttl_s=600)
    r2 = sender.publish("q-2", "mars.q/a", "p2", ttl_s=600)
    r3 = sender.publish("q-3", "mars.q/a", "p3", ttl_s=600)
    r4 = sender.publish("q-4", "mars.q/a", "p4", ttl_s=600)
    require("rst-receiver" in r1["queued_peers"])
    require("rst-receiver" in r2["queued_peers"])
    require("rst-receiver" in r3["queued_peers"])
    require(r4["skipped_peers"]["rst-receiver"] == "queue_full")

    rw = sender.ctl({"cmd": "withdraw", "id": "q-1", "route": "mars.q/a", "reason": "retracted_offline"})
    require(rw["ok"] and "rst-receiver" in rw["queued_peers"])

    st_before = sender.status()
    drop_delta = st_before["metrics"]["queue_full_drops"] - base_sender["queue_full_drops"]
    require(st_before["queues"]["rst-receiver"]["items"] == 3)
    require(drop_delta >= 1)

    # Hard kill and restart sender to verify durable queue + store + tombstone persistence.
    sender.kill_hard()
    sender.start(stack)
    st_after = sender.status()
    require(st_after["queues"]["rst-receiver"]["items"] == 3)
    require(sender.get("q-1")["status"] == "withdrawn")
    require(sender.get("q-2")["found"])

    # Restart receiver on its original bound address and flush sender.
    receiver.config["listen_addr"] = recv_addr
    receiver.start(stack)
    require(sender.ctl({"cmd": "flush"})["ok"])

    require(
        wait_until(
            lambda: (
                receiver.get("q-2")["found"]
                and receiver.get("q-3")["found"]
                and (receiver.get("q-1")["status"] == "withdrawn")
                and (sender.status()["queues"]["rst-receiver"]["items"] == 0)
            )
        )
    )
    require(not receiver.get("q-4")["found"])

    receiver.stop()
    receiver.start(stack)
    require(receiver.get("q-2")["found"])
    require(receiver.get("q-1")["status"] == "withdrawn")

    return {
        "queue_bound_enforced": True,
        "queue_full_drops_delta": drop_delta,
        "sender_hard_restart_queue_survived": True,
        "receiver_restart_state_survived": True,
        "post_restart_drain_converged": True,
    }
