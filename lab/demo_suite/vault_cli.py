"""Standalone `vault` CLI wrapper, and seeded bundle provisioning."""

from __future__ import annotations

import base64
import json
import subprocess as sp
import time
from pathlib import Path
from typing import Any

from _shared import DEFAULT_CMD_TIMEOUT_S, REPO_ROOT, run_cmd
from _shared.archive import vault_item
from _shared.process import cli_flags

from .live_archive import LIVE_MANAGED_PATHS

VAULT = REPO_ROOT / "target" / "debug" / "vault"
DEFAULT_DELAY_US = 150_000  # 150 ms total one-way (75 ms Mars->Relay + 75 ms Relay->Earth)
AUDIENCE = "mars-region"
CORS_ORIGIN = "https://console.mars.test"


def _error_text(value: bytes | str | None) -> str:
    if isinstance(value, bytes):
        return value.decode("utf-8", errors="replace")
    return value or ""


def run_vault(
    state_dir: Path, *args: str, stdin_json: dict[str, Any] | None = None, check: bool = True, **flags: str
) -> dict[str, Any]:
    """Invoke the standalone Rust `vault` binary against `state_dir`."""
    cmd = [str(VAULT), args[0], "--state", str(state_dir), *args[1:], *cli_flags(**flags)]
    inp = json.dumps(stdin_json) if stdin_json is not None else None
    try:
        stdout = run_cmd(cmd, timeout=DEFAULT_CMD_TIMEOUT_S, stdin_text=inp)
    except sp.CalledProcessError as exc:
        raw = _error_text(exc.stderr) or _error_text(exc.output)
        if check:
            raise RuntimeError(f"vault failed ({cmd}): {raw}") from exc
        try:
            return json.loads(raw)
        except json.JSONDecodeError:
            return {"ok": False, "error": raw.strip()}
    return json.loads(stdout)


def build_seeded_bundle_items(
    manifest: dict[str, Any],
    svg_bytes: bytes,
    png_bytes: bytes,
    etag_value: str,
    etag_body: str,
    *,
    variant_max_age_s: int = 300,
) -> list[dict[str, Any]]:
    """Build seeded fixture items, strictly excluding live-carriage-managed paths."""
    items = [
        vault_item(
            d["path"],
            "text/html; charset=utf-8",
            d["title"],
            body_utf8=d["body_html"],
            cache_control=d["cache_control"],
            etag=d["etag"],
            links=d["links"],
        )
        for d in manifest["earth_docs"]
        if d["path"] not in LIVE_MANAGED_PATHS
    ]
    items.extend(
        [
            vault_item(
                "/media/orbital-map.svg",
                "image/svg+xml",
                "Orbital Map SVG",
                body_utf8=svg_bytes.decode(),
                cache_control=f"public, max-age={variant_max_age_s}",
                etag='"media-svg-v1"',
            ),
            vault_item(
                "/media/telemetry-chart.png",
                "image/png",
                "Telemetry Chart PNG",
                body_b64=base64.b64encode(png_bytes).decode(),
                cache_control=f"public, max-age={variant_max_age_s}",
                etag='"media-png-v1"',
            ),
            vault_item(
                "/variant",
                "text/plain; charset=utf-8",
                "Theme Variant Doc",
                body_utf8="variant-theme:dark",
                cache_control=f"public, max-age={variant_max_age_s}",
                vary_headers=["X-Theme"],
                vary_values={"X-Theme": "dark"},
                etag='"var-dark"',
            ),
            vault_item(
                "/etag-doc",
                "text/plain; charset=utf-8",
                "Revalidation ETag Doc",
                body_utf8=etag_body,
                cache_control=f"public, max-age={variant_max_age_s}",
                etag=etag_value,
            ),
            vault_item(
                "/staged",
                "text/plain; charset=utf-8",
                "Staged Restricted Item",
                body_utf8="staged-but-serve-denied",
                cache_control=f"public, max-age={variant_max_age_s}",
                etag='"staged-v1"',
            ),
        ]
    )
    return items


def init_seeded_vault(
    vault_dir: Path,
    manifest: dict[str, Any],
    svg_bytes: bytes,
    png_bytes: bytes,
    etag_value: str,
    etag_body: str,
    *,
    bundle_ttl_s: int = 600,
    variant_max_age_s: int = 300,
) -> dict[str, Any]:
    """Initialize the standalone vault, Ed25519 keys, 4-bit ACLs, and initial signed bundle."""
    run_vault(vault_dir, "init")
    earth_keys = run_vault(vault_dir, "keygen")
    rogue_keys = run_vault(vault_dir, "keygen")

    for pub_id, key, origin in (
        ("pub-earth-seeded", earth_keys, "earth.test"),
        ("pub-rogue", rogue_keys, "other.test"),
    ):
        run_vault(vault_dir, "add-publisher", id=pub_id, pubkey=key["public_key_hex"], origins=origin)

    # Distinct reach / store / serve / forward ACL rules
    acl_rules = [
        ("earth.test", "/", AUDIENCE, True, True, True, True),
        ("earth.test", "/staged", AUDIENCE, True, True, False, True),  # store OK, serve DENIED
        ("global.test", "/", "*", True, False, False, True),  # reach+forward OK, store+serve DENIED
        ("earth-only.test", "/", "*", False, False, False, False),  # all DENIED
        ("mars.test", "/", "*", True, True, True, False),  # local only, no interplanetary forward
    ]
    for origin, prefix, aud, reach, store, serve_ok, fwd in acl_rules:
        run_vault(
            vault_dir,
            "acl-set",
            origin=origin,
            path_prefix=prefix,
            audience=aud,
            reach=str(reach).lower(),
            store=str(store).lower(),
            serve=str(serve_ok).lower(),
            forward=str(fwd).lower(),
        )

    now = int(time.time())
    bundle_issued_at = now - 60  # issued_at <= now - uncertainty for all valid reads
    bundle_expires_at = now + bundle_ttl_s
    payload = {
        "bundle_id": "earth-seeded-v1",
        "origin": "earth.test",
        "publisher_id": "pub-earth-seeded",
        "version": 1,
        "issued_at": bundle_issued_at,
        "expires_at": bundle_expires_at,
        "audience": AUDIENCE,
        "items": build_seeded_bundle_items(
            manifest, svg_bytes, png_bytes, etag_value, etag_body, variant_max_age_s=variant_max_age_s
        ),
    }
    signed_bundle_v1 = run_vault(vault_dir, "sign-bundle", key=earth_keys["pkcs8_hex"], stdin_json=payload)
    initial_ingest = run_vault(vault_dir, "ingest", now=str(now), uncertainty="5", stdin_json=signed_bundle_v1)
    return {
        "earth_keys": earth_keys,
        "rogue_keys": rogue_keys,
        "bundle_issued_at": bundle_issued_at,
        "bundle_expires_at": bundle_expires_at,
        "signed_bundle_v1": signed_bundle_v1,
        "initial_ingest": initial_ingest,
    }
