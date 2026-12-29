"""Disposable TLS certificate and NSS profile command helpers."""

from __future__ import annotations

import subprocess as sp
from collections.abc import Sequence
from pathlib import Path


def run_openssl(*args: str) -> None:
    """Run an openssl subcommand and discard stdout, raising on failure."""
    sp.run(["openssl", *args], check=True, stdout=sp.DEVNULL, stderr=sp.PIPE)


def run_certutil(*args: str) -> None:
    """Run a certutil subcommand and discard stdout, raising on failure."""
    sp.run(["certutil", *args], check=True, stdout=sp.DEVNULL, stderr=sp.PIPE)


def create_nss_profile(profile: Path, ca_cert: Path, *, nickname: str = "Lab") -> None:
    """Initialize an empty NSS database and trust the given CA certificate."""
    run_certutil("-N", "--empty-password", "-d", "sql:" + str(profile))
    run_certutil("-A", "-d", "sql:" + str(profile), "-t", "C,,", "-n", nickname, "-i", str(ca_cert))


def generate_ec_leaf_certificate(
    cert_path: Path, key_path: Path, *, common_name: str, days: int, extensions: Sequence[str] = ()
) -> None:
    """Generate a disposable self-signed ECDSA P-256 leaf certificate and key."""
    args = [
        "req",
        "-x509",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:prime256v1",
        "-nodes",
        "-days",
        str(days),
        "-subj",
        f"/CN={common_name}",
    ]
    for extension in extensions:
        args.extend(["-addext", extension])
    args.extend(["-keyout", str(key_path), "-out", str(cert_path)])
    run_openssl(*args)
