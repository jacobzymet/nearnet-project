"""Shared helpers used by the Nearnet lab scripts and suites."""

from __future__ import annotations

from .checks import CheckError, require
from .hashing import sha256_bytes, sha256_file
from .inputs import shared_lab_inputs, sorted_repo_glob, with_shared_lab_inputs
from .paths import REPO_ROOT, display_path, python_command, sanitize_command, sanitize_metadata, source_dirty
from .polling import wait_past_unix_s, wait_until
from .process import (
    BUILD_TIMEOUT_S,
    DEFAULT_CMD_TIMEOUT_S,
    PROBE_TIMEOUT_S,
    ProcessResult,
    run_captured,
    run_cmd,
    terminate_process,
)
from .tls import create_nss_profile, generate_ec_leaf_certificate, run_certutil, run_openssl
from .wire import (
    connect_loopback_mtls,
    encode_wire_frame,
    mtls_client_context,
    read_exact,
    read_wire_frame,
    split_loopback_addr,
)

__all__ = [
    "BUILD_TIMEOUT_S",
    "DEFAULT_CMD_TIMEOUT_S",
    "PROBE_TIMEOUT_S",
    "REPO_ROOT",
    "CheckError",
    "ProcessResult",
    "connect_loopback_mtls",
    "create_nss_profile",
    "display_path",
    "encode_wire_frame",
    "generate_ec_leaf_certificate",
    "mtls_client_context",
    "python_command",
    "read_exact",
    "read_wire_frame",
    "require",
    "run_captured",
    "run_certutil",
    "run_cmd",
    "run_openssl",
    "sanitize_command",
    "sanitize_metadata",
    "sha256_bytes",
    "sha256_file",
    "source_dirty",
    "shared_lab_inputs",
    "sorted_repo_glob",
    "split_loopback_addr",
    "terminate_process",
    "wait_past_unix_s",
    "wait_until",
    "with_shared_lab_inputs",
]
