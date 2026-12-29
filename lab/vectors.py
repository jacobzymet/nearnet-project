#!/usr/bin/env python3
"""Nearnet executable interoperability vector generator and verifier.

CLI shim delegating to the modular ``lab/vectors_suite`` package.
"""

from __future__ import annotations

from vectors_suite import (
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
    build_vectors,
    connect_mtls_peer,
    encode_fed_frame,
    ensure_binaries,
    gen_self_signed_cert,
    main,
    normalize_dynamic_fields,
    peer_ctl,
    read_exact,
    read_fed_frame,
    run_vault_cli,
    start_echo_server,
    start_gate,
    start_peer,
    verify_vectors,
)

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


if __name__ == "__main__":
    raise SystemExit(main())
