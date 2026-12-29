"""End-to-end integration test and results generator for Nearnet Rust peer + vault carriage.

CLI shim and public helper re-export layer over ``lab/carriage_suite``.
"""

from __future__ import annotations

from carriage_suite import (
    CARRIAGE_BIN,
    REPO_ROOT,
    RESULTS_PATH,
    NodeHandle,
    build_manifest,
    carriage_keygen,
    carriage_raw_send_probe,
    carriage_sign_bundle,
    carriage_sign_revocation,
    cmd_output,
    ensure_binary,
    gen_synthetic_tls_identity,
    input_files,
    main,
    make_item,
    run_suite,
    sha256_file,
    wait_until,
)

__all__ = [
    "CARRIAGE_BIN",
    "REPO_ROOT",
    "RESULTS_PATH",
    "NodeHandle",
    "build_manifest",
    "carriage_keygen",
    "carriage_raw_send_probe",
    "carriage_sign_bundle",
    "carriage_sign_revocation",
    "cmd_output",
    "ensure_binary",
    "gen_synthetic_tls_identity",
    "input_files",
    "main",
    "make_item",
    "run_suite",
    "sha256_file",
    "wait_until",
]


if __name__ == "__main__":
    main()
