"""CLI runner for Nearnet interoperability vector generation and verification."""

from __future__ import annotations

import argparse
import json
import sys

from .common import VECTORS_PATH
from .verify import build_vectors, verify_vectors


def main() -> int:
    parser = argparse.ArgumentParser(description="Nearnet interoperability vectors")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--generate", action="store_true", help="Generate data/vectors.json and verify")
    group.add_argument("--verify", action="store_true", help="Verify data/vectors.json against live binaries")
    args = parser.parse_args()

    if args.generate:
        existing_keys = None
        if VECTORS_PATH.exists():
            try:
                existing_keys = json.loads(VECTORS_PATH.read_text())["vault_crypto_and_policy"]["keys"]
            except FileNotFoundError:
                existing_keys = None
        doc = build_vectors(existing_keys=existing_keys)
        VECTORS_PATH.parent.mkdir(parents=True, exist_ok=True)
        VECTORS_PATH.write_text(json.dumps(doc, indent=2) + "\n")
        verify_vectors(doc)
        return 0

    if not VECTORS_PATH.exists():
        print(f"error: {VECTORS_PATH} not found; run with --generate first", file=sys.stderr)
        return 1
    doc = json.loads(VECTORS_PATH.read_text())
    verify_vectors(doc)
    return 0
