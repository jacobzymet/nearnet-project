"""Thin re-export for the live 3-process Rust carriage replica manager.

The implementation lives in `demo_suite.live_archive`.
"""

from __future__ import annotations

from demo_suite.live_archive import (
    AUDIENCE,
    LIVE_MANAGED_PATHS,
    ORIGIN,
    PUBLIC_ROUTE,
    PUBLISHER_ID,
    REVOCATION_ROUTE,
    LiveCarriageArchive,
)

__all__ = [
    "AUDIENCE",
    "LIVE_MANAGED_PATHS",
    "ORIGIN",
    "PUBLIC_ROUTE",
    "PUBLISHER_ID",
    "REVOCATION_ROUTE",
    "LiveCarriageArchive",
]
