"""Federation resilience scenarios: operator loss, physical vs protocol, replay/partition."""

from __future__ import annotations

import contextlib
import socket
from pathlib import Path
from typing import Any

from _shared import require, wait_past_unix_s, wait_until

from .harness import (
    PROTOCOL_VERSION,
    PeerProcess,
    connect_bidirectional,
    port_closed,
    quiesce_live_queues,
    wire_recv_frame,
    wire_send_frame,
)


def scenario_largest_operator_loss_and_multihop(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    major = PeerProcess("op-major", root / "op-major")
    west = PeerProcess("mars-west", root / "mars-west")
    east = PeerProcess("mars-east", root / "mars-east")
    r1 = PeerProcess("relay-1", root / "relay-1")
    r2 = PeerProcess("relay-2", root / "relay-2")
    spur = PeerProcess("mars-spur", root / "mars-spur")
    survivors = [west, east, r1, r2, spur]
    for n in (major, *survivors):
        n.start(stack)

    both_routes = ["mars.mesh/*", "mars.policy/*"]
    mesh_only = ["mars.mesh/*"]

    for leaf in survivors:
        connect_bidirectional(
            major, leaf, a_import=both_routes, a_export=both_routes, b_import=both_routes, b_export=both_routes
        )

    connect_bidirectional(
        west, r1, a_import=both_routes, a_export=both_routes, b_import=both_routes, b_export=both_routes
    )
    connect_bidirectional(r1, r2, a_import=mesh_only, a_export=both_routes, b_import=mesh_only, b_export=both_routes)
    connect_bidirectional(
        r2, east, a_import=both_routes, a_export=both_routes, b_import=both_routes, b_export=both_routes
    )

    def measure_all_pairs(
        phase: str, active_nodes: list[PeerProcess], dead_peers: set[str]
    ) -> dict[str, dict[tuple[str, str], dict[str, Any]]]:
        route_specs = [("mars.mesh", "mars.mesh/probe"), ("mars.policy", "mars.policy/probe")]
        probe_ids: dict[tuple[str, str], str] = {}
        for rkey, rname in route_specs:
            for src in survivors:
                pid = f"{phase}-{rkey.replace('.', '-')}-{src.node_id}"
                probe_ids[(rkey, src.node_id)] = pid
                resp = src.ctl(
                    {
                        "cmd": "publish",
                        "id": pid,
                        "route": rname,
                        "ttl_s": 300,
                        "hop_limit": 5,
                        "payload": f"{phase}:{rkey}:{src.node_id}",
                    }
                )
                require(resp["ok"] and resp["federated"] is True)

        quiesce_live_queues(active_nodes, dead_peers=dead_peers)

        results: dict[str, dict[tuple[str, str], dict[str, Any]]] = {"mars.mesh": {}, "mars.policy": {}}
        for rkey, _ in route_specs:
            for src in survivors:
                pid = probe_ids[(rkey, src.node_id)]
                for dst in survivors:
                    if src.node_id == dst.node_id:
                        continue
                    results[rkey][(src.node_id, dst.node_id)] = dst.get(pid)
        return results

    total_pairs = len(survivors) * (len(survivors) - 1)
    before = measure_all_pairs("pre", [major, *survivors], dead_peers=set())
    pre_mesh_ok = {p for p, g in before["mars.mesh"].items() if g["found"]}
    pre_policy_ok = {p for p, g in before["mars.policy"].items() if g["found"]}
    require(len(pre_mesh_ok) == total_pairs)
    require(len(pre_policy_ok) == total_pairs)
    pre_path = before["mars.mesh"][("mars-west", "mars-east")]["item"]["path"]

    base_r1_acl = r1.metrics()["acl_denied"]
    base_r2_acl = r2.metrics()["acl_denied"]
    dead_major_addr = major.fed_addr
    major.kill_hard()
    mhost, mport = dead_major_addr.rsplit(":", 1)
    require(wait_until(lambda: port_closed(mhost, int(mport)), timeout_s=3.0, poll_s=0.02))

    after = measure_all_pairs("post", survivors, dead_peers={"op-major"})
    post_mesh_ok = {p for p, g in after["mars.mesh"].items() if g["found"]}
    post_policy_ok = {p for p, g in after["mars.policy"].items() if g["found"]}

    all_pairs = set(before["mars.mesh"].keys())
    mesh_lost = all_pairs - post_mesh_ok
    policy_lost = all_pairs - post_policy_ok

    expected_spur_pairs = {p for p in all_pairs if "mars-spur" in p}
    require(mesh_lost == expected_spur_pairs)
    require(len(post_mesh_ok) == 12)
    require(len(mesh_lost) == 8)

    policy_phys_lost = policy_lost & mesh_lost
    policy_only_lost = policy_lost - mesh_lost
    left_side = {"mars-west", "relay-1"}
    right_side = {"relay-2", "mars-east"}
    expected_crosscut = {(u, v) for u in left_side for v in right_side} | {
        (u, v) for u in right_side for v in left_side
    }
    require(policy_phys_lost == expected_spur_pairs)
    require(policy_only_lost == expected_crosscut)
    require(len(post_policy_ok) == 4)
    require(len(policy_lost) == 16)

    post_acl_delta = (r1.metrics()["acl_denied"] - base_r1_acl) + (r2.metrics()["acl_denied"] - base_r2_acl)
    require(post_acl_delta >= 4)

    post_item = after["mars.mesh"][("mars-west", "mars-east")]["item"]
    require(post_item["path"] == ["mars-west", "relay-1", "relay-2"])
    require("op-major" not in post_item["path"])
    spur_queue_items = spur.status()["queues"]["op-major"]["items"]
    require(spur_queue_items >= 2)

    return {
        "largest_operator_degree": len(survivors),
        "pre_loss_delivery_path": pre_path,
        "post_loss_delivery_path": post_item["path"],
        "redundant_multihop_hops": len(post_item["path"]),
        "survived_largest_operator_loss": True,
        "surviving_nodes": len(survivors),
        "surviving_directed_pairs": total_pairs,
        "physical_bottleneck_node": "mars-spur",
        "policy_restricted_link": ["relay-1", "relay-2"],
        "spur_queue_retained_after_loss": spur_queue_items,
        "routes": {
            "mars.mesh": {
                "before_delivered_pairs": len(pre_mesh_ok),
                "after_delivered_pairs": len(post_mesh_ok),
                "lost_pairs": len(mesh_lost),
                "lost_fraction": round(len(mesh_lost) / total_pairs, 4),
                "physical_bottleneck_lost_pairs": len(mesh_lost),
                "policy_lost_pairs": 0,
            },
            "mars.policy": {
                "before_delivered_pairs": len(pre_policy_ok),
                "after_delivered_pairs": len(post_policy_ok),
                "lost_pairs": len(policy_lost),
                "lost_fraction": round(len(policy_lost) / total_pairs, 4),
                "physical_bottleneck_lost_pairs": len(policy_phys_lost),
                "policy_lost_pairs": len(policy_only_lost),
                "post_loss_policy_acl_denied_delta": post_acl_delta,
            },
        },
    }


def scenario_physical_vs_protocol_connectivity(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    x = PeerProcess("phys-x", root / "phys-x")
    y_untrusted = PeerProcess("phys-y", root / "phys-y")
    z_acl = PeerProcess("phys-z", root / "phys-z")
    relay_nt = PeerProcess("relay-nt", root / "relay-nt")
    end_node = PeerProcess("end-node", root / "end-node")
    for n in (x, y_untrusted, z_acl, relay_nt, end_node):
        n.start(stack)

    host, port_s = y_untrusted.fed_addr.rsplit(":", 1)
    with socket.create_connection((host, int(port_s)), timeout=2):
        tcp_to_y_ok = True
    x.add_peer("phys-y", y_untrusted.fed_addr, [y_untrusted.cert_path], [], ["mars.a/*"])
    require(x.ctl({"cmd": "reload"})["ok"])

    connect_bidirectional(x, z_acl, a_import=[], a_export=["mars.secret/*"], b_import=["mars.other/*"], b_export=[])
    connect_bidirectional(
        x, relay_nt, a_import=[], a_export=["mars.hop/*"], b_import=["mars.hop/*"], b_export=[], b_transit=False
    )
    connect_bidirectional(
        relay_nt, end_node, a_import=[], a_export=["mars.hop/*"], b_import=["mars.hop/*"], b_export=[], a_transit=False
    )

    base_y = y_untrusted.metrics()
    base_z = z_acl.metrics()

    require(x.publish("p-untrusted", "mars.a/1", "no-trust", ttl_s=300)["ok"])
    require(x.publish("p-acl", "mars.secret/1", "no-acl", ttl_s=300)["ok"])
    require(x.publish("p-notransit", "mars.hop/1", "no-transit", ttl_s=300)["ok"])

    require(
        wait_until(
            lambda: (
                relay_nt.get("p-notransit")["found"]
                and y_untrusted.metrics()["tls_rejected"] - base_y["tls_rejected"] >= 1
                and (z_acl.metrics()["acl_denied"] - base_z["acl_denied"] >= 1)
            )
        )
    )
    relay_nt.ctl({"cmd": "flush"})

    require(not y_untrusted.get("p-untrusted")["found"])
    require(not z_acl.get("p-acl")["found"])
    require(not end_node.get("p-notransit")["found"])

    return {
        "case_a_tcp_reachable_mtls_denied": tcp_to_y_ok and not y_untrusted.get("p-untrusted")["found"],
        "case_b_mtls_ok_route_acl_denied": z_acl.metrics()["acl_denied"] - base_z["acl_denied"] >= 1,
        "case_c_two_hop_tcp_mtls_up_transit_blocked": (
            relay_nt.get("p-notransit")["found"] and not end_node.get("p-notransit")["found"]
        ),
    }


def scenario_replay_and_partition(root: Path, stack: contextlib.ExitStack) -> dict[str, Any]:
    a = PeerProcess("rp-a", root / "rp-a")
    b = PeerProcess("rp-b", root / "rp-b")
    a.start(stack)
    b.start(stack)
    connect_bidirectional(
        a, b, a_import=["mars.rp/*"], a_export=["mars.rp/*"], b_import=["mars.rp/*"], b_export=["mars.rp/*"]
    )

    base_a = a.metrics()
    base_b = b.metrics()

    require(a.publish("rep-1", "mars.rp/log", "once", ttl_s=600)["ok"])
    require(wait_until(lambda: b.get("rep-1")["found"]))
    orig = b.get("rep-1")["item"]

    with a.connect_to(b) as s:
        wire_send_frame(s, {"type": "hello", "version": PROTOCOL_VERSION, "node_id": "rp-a"})
        require(wire_recv_frame(s)["type"] == "hello_ack")

        f1 = dict(orig)
        f1["type"] = "publish"
        f1["path"] = ["rp-a"]
        wire_send_frame(s, f1)
        nack_exact = wire_recv_frame(s)
        require(nack_exact["type"] == "nack" and nack_exact["code"] == "duplicate_replay")

        f2 = dict(f1)
        f2["seq"] = f1["seq"] + 50
        wire_send_frame(s, f2)
        nack_bumped = wire_recv_frame(s)
        require(nack_bumped["type"] == "nack" and nack_bumped["code"] == "duplicate_replay")

    require(a.ctl({"cmd": "partition", "peer_id": "rp-b"})["ok"])
    require(b.ctl({"cmd": "partition", "peer_id": "rp-a"})["ok"])

    require(a.publish("part-valid", "mars.rp/sync", "after-heal", ttl_s=600)["ok"])
    require(a.publish("part-expire", "mars.rp/sync", "expires-in-queue", ttl_s=3)["ok"])
    exp_deadline = int(a.get("part-expire")["item"]["expires_at"])
    require(a.publish("part-retract", "mars.rp/sync", "retracted-in-part", ttl_s=600)["ok"])
    require(a.ctl({"cmd": "withdraw", "id": "part-retract", "route": "mars.rp/sync", "reason": "cancelled"})["ok"])

    a.ctl({"cmd": "flush"})
    require(not b.get("part-valid")["found"])
    require(not b.get("part-expire")["found"])
    require(a.status()["queues"]["rp-b"]["items"] == 3)

    wait_past_unix_s(exp_deadline)

    require(a.ctl({"cmd": "heal", "peer_id": "rp-b"})["ok"])
    require(b.ctl({"cmd": "heal", "peer_id": "rp-a"})["ok"])
    require(a.ctl({"cmd": "flush"})["ok"])

    require(
        wait_until(
            lambda: (
                b.get("part-valid")["found"]
                and b.get("part-retract")["status"] == "withdrawn"
                and (a.status()["queues"]["rp-b"]["items"] == 0)
            )
        )
    )
    require(not b.get("part-expire")["found"])

    m_a = a.metrics()
    m_b = b.metrics()
    replay_delta = m_b["replay_rejected"] - base_b["replay_rejected"]
    exp_delta = m_a["expired_dropped"] - base_a["expired_dropped"]
    require(replay_delta >= 2)
    require(exp_delta >= 1)

    return {
        "exact_replay_nack_code": nack_exact["code"],
        "bumped_seq_replay_nack_code": nack_bumped["code"],
        "partition_blocked_delivery": True,
        "expired_dropped_during_partition_delta": exp_delta,
        "post_heal_valid_delivered": True,
        "post_heal_withdrawal_converged": True,
        "replay_rejected_delta": replay_delta,
    }
