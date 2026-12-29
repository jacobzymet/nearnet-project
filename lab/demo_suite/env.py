"""Test environment orchestrating gateways, local HTTPS origins, vault, and live carriage."""

from __future__ import annotations

import contextlib
import secrets
import threading
from pathlib import Path
from typing import Any

from _shared.browser import RATE, gate, identity, resolve_gate_binary, serve

from .assets import load_fixtures
from .live_archive import LiveCarriageArchive
from .origins import (
    ArchiveOrigin,
    ConsoleOrigin,
    EarthOnlyOrigin,
    EarthOrigin,
    GlobalNoMirrorOrigin,
    HopStream,
    MarsLocalOrigin,
    init_action_db,
)
from .vault_cli import DEFAULT_DELAY_US, init_seeded_vault

DEMO_HOSTS = ["earth.test", "global.test", "earth-only.test", "mars.test", "archive.mars.test", "console.mars.test"]
INTERACTIVE_LIFETIME_S = 14_400  # 4 hours for live presenter walkthroughs
TEST_SEEDED_TTL_S = 600
TEST_LIVE_TTL_S = 1800
TEST_DOC_MAX_AGE_S = 300


class DemoEnv:
    """Provisions the full 3-hop Nearnet demo topology inside a temporary directory."""

    earth_srv: Any
    global_srv: Any
    earth_only_srv: Any
    mars_srv: Any
    archive_srv: Any
    console_srv: Any

    def __init__(
        self,
        root: Path,
        stack: contextlib.ExitStack,
        delay_us: int = DEFAULT_DELAY_US,
        *,
        gate_bin: Path | None = None,
        interactive: bool = False,
    ) -> None:
        self.root: Path = root
        self.stack: contextlib.ExitStack = stack
        self.delay_us = delay_us
        self.interactive = bool(interactive)
        self.gate_bin: Path = gate_bin if gate_bin is not None else resolve_gate_binary("debug")
        self.doc_max_age_s = INTERACTIVE_LIFETIME_S if self.interactive else TEST_DOC_MAX_AGE_S
        self.seeded_bundle_ttl_s = INTERACTIVE_LIFETIME_S if self.interactive else TEST_SEEDED_TTL_S
        self.live_bundle_ttl_s = INTERACTIVE_LIFETIME_S if self.interactive else TEST_LIVE_TTL_S
        self.vault_dir = root / "vault_state"
        raw_manifest, self.svg_bytes, self.png_bytes, self.console_assets = load_fixtures()
        if self.interactive:
            self.manifest = {
                **raw_manifest,
                "earth_docs": [
                    {**doc, "cache_control": f"public, max-age={self.doc_max_age_s}"}
                    for doc in raw_manifest["earth_docs"]
                ],
            }
        else:
            self.manifest = raw_manifest
        self.profile, self.certs = identity(root, DEMO_HOSTS)

        self._start_origins()
        self._start_gateways()

        vault_info = init_seeded_vault(
            self.vault_dir,
            self.manifest,
            self.svg_bytes,
            self.png_bytes,
            self.earth_srv.etag_value,
            self.earth_srv.etag_body,
            bundle_ttl_s=self.seeded_bundle_ttl_s,
            variant_max_age_s=self.doc_max_age_s,
        )
        self.earth_keys = vault_info["earth_keys"]
        self.rogue_keys = vault_info["rogue_keys"]
        self.bundle_issued_at = vault_info["bundle_issued_at"]
        self.bundle_expires_at = vault_info["bundle_expires_at"]
        self.signed_bundle_v1 = vault_info["signed_bundle_v1"]
        self.initial_ingest = vault_info["initial_ingest"]

    def _start_origins(self) -> None:
        self.earth_srv = serve(self.stack, self.certs["earth.test"], EarthOrigin)
        self.earth_srv.docs_by_path = {d["path"]: d for d in self.manifest["earth_docs"]}
        self.earth_srv.svg_bytes = self.svg_bytes
        self.earth_srv.png_bytes = self.png_bytes
        self.earth_srv.secret = f"nonce-{secrets.token_hex(8)}"
        self.earth_srv.private_content = secrets.token_hex(12)
        self.earth_srv.private_cred = secrets.token_hex(12)
        self.earth_srv.private_history = secrets.token_hex(12)
        self.earth_srv.fail_next_action = False
        self.earth_srv.etag_value = '"etag-v1"'
        self.earth_srv.etag_body = "synthetic-etag-document-v1"
        self.earth_srv.etag_cache_control = f"public, max-age={self.doc_max_age_s}"
        self.earth_srv.media_max_age_s = self.doc_max_age_s
        self.earth_srv.action_lock = threading.Lock()
        self.earth_srv.action_db = self.root / "earth-actions.sqlite"
        init_action_db(self.earth_srv.action_db)
        self.earth_srv.wrong_receipt = False
        self.earth_srv.mutation_requests = 0
        self.earth_srv.total_commits = 0

        self.global_srv = serve(self.stack, self.certs["global.test"], GlobalNoMirrorOrigin)
        self.global_srv.info = self.manifest["global_nomirror"]
        self.global_srv.beacon_token = f"ephem-{secrets.token_hex(6)}"

        self.earth_only_srv = serve(self.stack, self.certs["earth-only.test"], EarthOnlyOrigin)
        self.earth_only_srv.info = self.manifest["earth_only"]

        self.mars_srv = serve(self.stack, self.certs["mars.test"], MarsLocalOrigin)
        self.mars_srv.info = self.manifest["mars_local"]
        self.mars_srv.local_writes = 0

        # Separate 3-process Rust carriage network (earth -> relay -> mars, pinned mTLS).
        # Mars starts completely empty and uses vault directories separate from self.vault_dir.
        hops = HopStream()
        self.live_archive = LiveCarriageArchive(
            self.root,
            self.stack,
            self.earth_srv.docs_by_path,
            delay_us=self.delay_us // 2,
            emit=hops.emit,
            bundle_ttl_s=self.live_bundle_ttl_s,
        )

        self.archive_srv = serve(self.stack, self.certs["archive.mars.test"], ArchiveOrigin)
        self.archive_srv.vault_dir = self.vault_dir
        self.archive_srv.live_archive = self.live_archive
        self.archive_srv.clock_override = None
        self.archive_srv.clock_uncertainty_s = 5

        self.console_srv = serve(self.stack, self.certs["console.mars.test"], ConsoleOrigin)
        self.console_srv.hops = hops
        self.console_srv.console_assets = self.console_assets
        self.console_srv.root = self.root
        self.console_srv.vault_dir = self.vault_dir
        self.console_srv.live_archive = self.live_archive
        self.console_srv.archive_srv = self.archive_srv
        self.console_srv.set_link = self.set_link
        self.console_srv.delay_us = self.delay_us

    def _start_gateways(self) -> None:
        hops = self.console_srv.hops
        hop_delay = self.delay_us // 2
        earth_routes = {
            "earth.test:443": [f"127.0.0.1:{self.earth_srv.server_port}", False, 0, RATE],
            "wrong.test:443": [f"127.0.0.1:{self.earth_srv.server_port}", False, 0, RATE],
            "global.test:443": [f"127.0.0.1:{self.global_srv.server_port}", False, 0, RATE],
            "earth-only.test:443": [f"127.0.0.1:{self.earth_only_srv.server_port}", False, 0, RATE],
        }
        self.earth_gate = gate(self.stack, self.root, "earth", earth_routes, gate_bin=self.gate_bin)

        # Relay enforces forward ACL: earth-only.test is NOT forwarded.
        self.relay_routes = {
            "earth.test:443": [self.earth_gate, True, hop_delay, RATE, hop_delay],
            "wrong.test:443": [self.earth_gate, True, hop_delay, RATE, hop_delay],
            "global.test:443": [self.earth_gate, True, hop_delay, RATE, hop_delay],
        }
        self.relay_gate = gate(
            self.stack,
            self.root,
            "relay",
            self.relay_routes,
            on_hop=lambda line: hops.publish("re", line),
            gate_bin=self.gate_bin,
        )

        # Mars routes interplanetary hosts through relay (metered) and local services directly.
        # Pass the full two-hop one-way delay as the path budget so high-delay chains do not time out.
        path_delay = max(self.delay_us, 2 * hop_delay)
        self.mars_routes = {
            "earth.test:443": [self.relay_gate, True, hop_delay, RATE, path_delay],
            "wrong.test:443": [self.relay_gate, True, hop_delay, RATE, path_delay],
            "global.test:443": [self.relay_gate, True, hop_delay, RATE, path_delay],
            "mars.test:443": [f"127.0.0.1:{self.mars_srv.server_port}", False, 0, RATE],
            "archive.mars.test:443": [f"127.0.0.1:{self.archive_srv.server_port}", False, 0, RATE],
            "console.mars.test:443": [f"127.0.0.1:{self.console_srv.server_port}", False, 0, RATE],
        }
        self.mars_gate = gate(
            self.stack,
            self.root,
            "mars",
            self.mars_routes,
            on_hop=lambda line: hops.publish("mr", line),
            gate_bin=self.gate_bin,
        )

    def set_link(self, up: bool) -> dict[str, Any]:
        """Toggle the Relay <-> Mars link for both the proxy gateway and live carriage."""
        down = self.root / "relay/down"
        if up:
            if down.exists():
                down.unlink()
        else:
            down.touch()
        return self.live_archive.set_link(up)
