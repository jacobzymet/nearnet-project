#!/usr/bin/env python3
"""End-to-end multi-process mTLS federation verification suite for Nearnet.

CLI shim and public helper re-export layer over ``lab/fed_suite``.
"""

from __future__ import annotations

from fed_suite import (
    MAX_FRAME_BYTES,
    MAX_PAYLOAD_BYTES,
    PEER_BIN,
    PROTOCOL_VERSION,
    REPO_ROOT,
    RESULTS_PATH,
    SCENARIOS,
    PeerProcess,
    collect_environment,
    collect_input_hashes,
    connect_bidirectional,
    gen_peer_cert,
    main,
    mtls_connect,
    port_closed,
    quiesce_live_queues,
    run_cmd,
    sha256_file,
    wait_past_unix_s,
    wait_until,
    wire_recv_frame,
    wire_send_frame,
)

__all__ = [
    "MAX_FRAME_BYTES",
    "MAX_PAYLOAD_BYTES",
    "PEER_BIN",
    "PROTOCOL_VERSION",
    "REPO_ROOT",
    "RESULTS_PATH",
    "SCENARIOS",
    "PeerProcess",
    "collect_environment",
    "collect_input_hashes",
    "connect_bidirectional",
    "gen_peer_cert",
    "main",
    "mtls_connect",
    "port_closed",
    "quiesce_live_queues",
    "run_cmd",
    "sha256_file",
    "wait_past_unix_s",
    "wait_until",
    "wire_recv_frame",
    "wire_send_frame",
]


if __name__ == "__main__":
    raise SystemExit(main())
