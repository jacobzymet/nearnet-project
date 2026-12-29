"""Modular Nearnet interactive browser demo and 13-check verification suite."""

from .assets import FIXTURES, LAB_DIR
from .env import DemoEnv
from .live_archive import LIVE_MANAGED_PATHS, LiveCarriageArchive
from .runner import collect_provenance_meta, main, run_interactive, run_tests
from .vault_cli import AUDIENCE, CORS_ORIGIN, DEFAULT_DELAY_US, REPO_ROOT, VAULT, run_vault

__all__ = [
    "AUDIENCE",
    "CORS_ORIGIN",
    "DEFAULT_DELAY_US",
    "DemoEnv",
    "FIXTURES",
    "LAB_DIR",
    "LIVE_MANAGED_PATHS",
    "LiveCarriageArchive",
    "REPO_ROOT",
    "VAULT",
    "collect_provenance_meta",
    "main",
    "run_interactive",
    "run_tests",
    "run_vault",
]
