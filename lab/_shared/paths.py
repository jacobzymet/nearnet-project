"""Repository root anchoring and provenance path sanitization."""

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Sequence
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent.parent


def _absolute(path: Path | str, root: Path) -> Path:
    candidate = Path(path)
    if not candidate.is_absolute():
        candidate = root / candidate
    return Path(os.path.abspath(candidate))


def display_path(path: Path | str, root: Path = REPO_ROOT) -> str:
    """Return a path relative to root when possible, otherwise its basename."""
    root_abs = Path(os.path.abspath(root))
    candidate = Path(path)
    resolved = _absolute(candidate, root_abs)
    try:
        return resolved.relative_to(root_abs).as_posix()
    except ValueError:
        return candidate.name or str(path)


def python_command(root: Path = REPO_ROOT) -> str:
    """Return the active Python interpreter as a repo-relative path when possible."""
    return display_path(sys.executable, root)


def sanitize_command(cmd: Sequence[str], root: Path = REPO_ROOT) -> list[str]:
    """Return command arguments with absolute filesystem paths made relative or bare."""
    sanitized: list[str] = []
    for token in cmd:
        if token.startswith("-") and "=" in token:
            key, value = token.split("=", 1)
            if os.path.isabs(value):
                token = f"{key}={display_path(value, root)}"
        elif os.path.isabs(token):
            token = display_path(token, root)
        sanitized.append(token)
    return sanitized


def sanitize_metadata(value: Any, root: Path = REPO_ROOT) -> Any:
    """Recursively remove absolute repository prefixes from JSON-like metadata."""
    if isinstance(value, str):
        root_abs = os.path.abspath(root)
        if os.path.isabs(value):
            return display_path(value, root)
        if root_abs in value:
            return value.replace(root_abs + os.sep, "")
        return value
    if isinstance(value, (list, tuple)):
        return [sanitize_metadata(item, root) for item in value]
    if isinstance(value, dict):
        return {key: sanitize_metadata(item, root) for key, item in value.items()}
    return value


RECORDING_INPUT_PATHS: tuple[str, ...] = (
    "src",
    "lab",
    "scenarios",
    "data",
    "scripts",
    "dashboard",
    "Makefile",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "rustfmt.toml",
    "pyproject.toml",
    "requirements.txt",
    "requirements-dev.txt",
    ".nvmrc",
)


def dirty_recording_inputs(root: Path = REPO_ROOT) -> str:
    """Return `git status --porcelain` lines for tracked/untracked recording inputs."""
    return subprocess.check_output(
        ["git", "status", "--porcelain", "--untracked-files=all", "--", *RECORDING_INPUT_PATHS], cwd=root, text=True
    ).strip()


def source_dirty(root: Path = REPO_ROOT) -> bool:
    """Return true when recording inputs differ from HEAD (shared with scripts/check-recording.sh)."""
    return bool(dirty_recording_inputs(root))
