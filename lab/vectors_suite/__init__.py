"""Nearnet executable interoperability vector generator and verifier."""

from _shared import read_exact

from .common import (
    BIN_GATE,
    BIN_PEER,
    BIN_VAULT,
    BUNDLE_DOMAIN,
    FED_MAX_TTL_S,
    REPO_ROOT,
    REVOCATION_DOMAIN,
    TEST_PUB_KEY_COMMENT,
    TS_FED_CREATED,
    TS_FED_EXCESSIVE_TTL,
    TS_FED_EXPIRED,
    TS_FED_VALID_EXP,
    VECTORS_PATH,
    connect_mtls_peer,
    encode_fed_frame,
    ensure_binaries,
    gen_self_signed_cert,
    normalize_dynamic_fields,
    peer_ctl,
    read_fed_frame,
    run_vault_cli,
    start_echo_server,
    start_gate,
    start_peer,
)
from .gate import build_gate_vectors, build_timing_vectors
from .peer import build_fed_vectors
from .runner import main
from .vault import build_vault_vectors
from .verify import build_vectors, verify_vectors

__all__ = [
    "BIN_GATE",
    "BIN_PEER",
    "BIN_VAULT",
    "BUNDLE_DOMAIN",
    "FED_MAX_TTL_S",
    "REPO_ROOT",
    "REVOCATION_DOMAIN",
    "TEST_PUB_KEY_COMMENT",
    "TS_FED_CREATED",
    "TS_FED_EXCESSIVE_TTL",
    "TS_FED_EXPIRED",
    "TS_FED_VALID_EXP",
    "VECTORS_PATH",
    "build_fed_vectors",
    "build_gate_vectors",
    "build_timing_vectors",
    "build_vault_vectors",
    "build_vectors",
    "connect_mtls_peer",
    "encode_fed_frame",
    "ensure_binaries",
    "gen_self_signed_cert",
    "main",
    "normalize_dynamic_fields",
    "peer_ctl",
    "read_exact",
    "read_fed_frame",
    "run_vault_cli",
    "start_echo_server",
    "start_gate",
    "start_peer",
    "verify_vectors",
]
