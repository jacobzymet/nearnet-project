"""Multi-process mTLS federation verification suite."""

from _shared import run_cmd, wait_past_unix_s, wait_until

from .harness import (
    MAX_FRAME_BYTES,
    MAX_PAYLOAD_BYTES,
    PEER_BIN,
    PROTOCOL_VERSION,
    REPO_ROOT,
    RESULTS_PATH,
    PeerProcess,
    collect_input_hashes,
    connect_bidirectional,
    gen_peer_cert,
    mtls_connect,
    port_closed,
    quiesce_live_queues,
    sha256_file,
    wire_recv_frame,
    wire_send_frame,
)
from .runner import SCENARIOS, collect_environment, main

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
