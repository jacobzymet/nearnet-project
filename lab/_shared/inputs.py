"""Centralized repo-relative input lists for manifest provenance."""

from __future__ import annotations

from collections.abc import Sequence
from pathlib import Path

from .paths import REPO_ROOT


def sorted_repo_glob(pattern: str, root: Path = REPO_ROOT) -> list[str]:
    """Return sorted repo-relative file paths matching a glob pattern."""
    return sorted(path.relative_to(root).as_posix() for path in root.glob(pattern) if path.is_file())


def shared_lab_inputs(root: Path = REPO_ROOT) -> list[str]:
    """Return sorted repo-relative paths for the shared lab helper modules."""
    return sorted_repo_glob("lab/_shared/*.py", root)


def with_shared_lab_inputs(files: Sequence[str], root: Path = REPO_ROOT) -> list[str]:
    """Append shared helper modules to a manifest input list without duplicates."""
    merged = list(files)
    for rel in shared_lab_inputs(root):
        if rel not in merged:
            merged.append(rel)
    return merged


def rust_inputs(*binaries: str) -> list[str]:
    """Collect common sources, CLI entry points and each probe's Rust modules."""
    files = ["Cargo.toml", "Cargo.lock", "src/lib.rs", "src/cli.rs", "src/fs_util.rs", "src/util.rs"]
    if {"study", "trunk", "replay", "orbit"}.intersection(binaries):
        files.append("src/sim_common.rs")
        files.extend(sorted_repo_glob("src/sim_common/**/*.rs"))
    modules = {"peer": ("fed",), "carriage": ("carriage", "fed", "vault"), "replay": ("replay", "fed")}
    for binary in binaries:
        files.append(f"src/bin/{binary}.rs")
        for module in modules.get(binary, (binary,)):
            files.extend(sorted_repo_glob(f"src/{module}/**/*.rs"))
    return list(dict.fromkeys(files))
