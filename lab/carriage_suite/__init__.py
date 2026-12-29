"""Integration test suite for Nearnet Rust peer + vault carriage."""

from _shared import sha256_file, wait_until

from .harness import (
    CARRIAGE_BIN,
    REPO_ROOT,
    RESULTS_PATH,
    NodeHandle,
    carriage_keygen,
    carriage_raw_send_probe,
    carriage_sign_bundle,
    carriage_sign_revocation,
    cmd_output,
    ensure_binary,
    gen_synthetic_tls_identity,
    input_files,
    make_item,
)
from .runner import build_manifest, main
from .scenarios import run_suite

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
