"""Checks 1-7: cold/warm/media, optional prediction, archive/search, Mars local, outage, ACLs."""

from __future__ import annotations

import secrets
import time
from pathlib import Path
from typing import Any

from playwright.sync_api import Page

from _shared import require
from _shared.archive import vault_item
from _shared.browser import count

from .env import DemoEnv
from .vault_cli import AUDIENCE, run_vault

_MEDIA_READY_JS = (
    "() => { const a = document.getElementById('orbital-svg'), "
    "b = document.getElementById('telemetry-png'); "
    "return a && a.complete && a.naturalWidth > 0 && b && b.complete && b.naturalWidth > 0; }"
)


def wait_for_media(page: Page, timeout: int = 10000) -> dict[str, Any]:
    """Wait for both embedded Reference Index figures to finish loading and return widths."""
    page.wait_for_function(_MEDIA_READY_JS, timeout=timeout)
    return page.evaluate(
        "() => ({ svg: document.getElementById('orbital-svg').naturalWidth, "
        "png: document.getElementById('telemetry-png').naturalWidth })"
    )


def _check_cold_warm_media_and_prediction(
    env: DemoEnv, page: Page, delay_us: int, screenshot_dir: Path | None
) -> tuple[dict[str, Any], dict[str, Any]]:
    # 1. Cold & Warm + Linked Docs + Media
    page.click("#mode-gateway")
    cold = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/index')")
    media_dims = wait_for_media(page)
    require(cold["ok"] and cold["deltaBytes"] > 0 and (cold["source"] == "live-origin (via relay)"))
    require(media_dims["svg"] > 0 and media_dims["png"] > 0)
    causal_min_ms = (2 * delay_us) / 1000.0
    require(cold["elapsedMs"] >= causal_min_ms - 5.0)

    # Switch to Predict + Cache with Optional Prediction OFF to verify warm browser cache & zero prefetch
    page.click("#mode-predict")
    page.uncheck("#opt-predict")
    _seed_cache = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/index')")
    warm = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/index')")
    require(warm["ok"] and warm["deltaBytes"] == 0 and (warm["source"] == "browser-http-cache"))

    require(page.locator("#path-strip .path-packet").count() == 0, "unexpected traffic after cache hit")

    require("Firefox reused" in (page.locator("#inspect-explanation").text_content() or ""), "Stale cache explanation")

    # 2. Optional Prediction OFF vs ON
    prefetch_count_off = page.evaluate("() => window.nearnet.state.prefetchedUrls.size")
    require(prefetch_count_off == 0)
    env.set_link(False)
    unprefetched_offline = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/authority-model')")
    require(not unprefetched_offline["ok"])
    env.set_link(True)

    # Turn Optional Prediction ON -> visits index -> prefetches safe public linked docs only
    page.check("#opt-predict")
    with_predict = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/index')")
    prefetched_urls = page.evaluate("() => Array.from(window.nearnet.state.prefetchedUrls)")
    require(len(prefetched_urls) >= 3)
    require(all("/nonce" not in u and "/private-feed" not in u for u in prefetched_urls))
    require(with_predict["prefetchDeltaBytes"] > 0 and with_predict["prefetchBytesTotal"] > 0)
    ribbon_pf_text = page.locator("#ribbon-prefetch-bytes").inner_text()
    require(ribbon_pf_text != "0 B")

    # Capture clean desktop screenshot on the rendered Reference Index with media & real byte provenance
    if screenshot_dir is not None:
        screenshot_dir.mkdir(parents=True, exist_ok=True)
        wait_for_media(page)
        page.screenshot(path=str(screenshot_dir / "browser-redesign.png"), full_page=False)

    # Outage: prefetched linked doc serves from browser cache with 0 link bytes
    env.set_link(False)
    pred_hit = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/authority-model')")
    require(pred_hit["ok"] and pred_hit["deltaBytes"] == 0 and (pred_hit["source"] == "endpoint-prediction-cache"))

    cold_warm = {
        "pass": True,
        "cold_ms": cold["elapsedMs"],
        "cold_bytes": cold["deltaBytes"],
        "warm_ms": warm["elapsedMs"],
        "warm_bytes": warm["deltaBytes"],
        "media_natural_widths": media_dims,
    }
    optional_pred = {
        "pass": True,
        "off_prefetch_count": prefetch_count_off,
        "off_unvisited_offline_ok": unprefetched_offline["ok"],
        "on_prefetched_urls": sorted(prefetched_urls),
        "on_prefetch_bytes": with_predict["prefetchDeltaBytes"],
        "on_prefetch_display": ribbon_pf_text,
        "on_offline_hit_source": pred_hit["source"],
        "on_offline_hit_bytes": pred_hit["deltaBytes"],
    }
    return cold_warm, optional_pred


def _check_authorized_archive_and_search(page: Page) -> dict[str, Any]:
    # 3. Explicit Authorized Labeled Archive Mode (still offline!) + Linked Docs + Media + Search
    page.click("#mode-archive")
    arch_idx = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/index')")
    wait_for_media(page)
    arch_banner = page.locator("#archive-banner").inner_text()
    require(arch_idx["ok"] and arch_idx["deltaBytes"] == 0)
    require(arch_idx["source"] == "authorized-labeled-archive (vault)")
    require("Preloaded archive" in arch_banner and "pub-earth-seeded" in arch_banner)

    arch_search = page.evaluate("() => window.nearnet.runSearch('revalidation')")
    require(arch_search["ok"] and arch_search["deltaBytes"] == 0)
    require(any(h["path"] == "/docs/caching-semantics" for h in arch_search["hits"]))

    return {
        "pass": True,
        "offline_doc_bytes": arch_idx["deltaBytes"],
        "banner": arch_banner,
        "search_hits": [h["path"] for h in arch_search["hits"]],
        "search_bytes": arch_search["deltaBytes"],
    }


def _check_mars_local_service(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 4. Mars-only Local Service (still offline!) — read & local write unaffected by outage
    mars_read = page.evaluate("() => window.nearnet.navigate('mars.test', '/status')")
    require(mars_read["ok"] and mars_read["deltaBytes"] == 0 and (mars_read["source"] == "mars-local-service"))
    mars_before = count(env.root / "mars/bytes")
    mars_write = page.evaluate(
        "() => fetch('https://mars.test/local-log', {method:'POST', body:'{\"op\":\"local_health_write\"}'}).then(r=>r.json())"
    )
    require(mars_write["ok"] and mars_write["local_writes"] == 1)
    require(count(env.root / "mars/bytes") - mars_before == 0)
    return {
        "pass": True,
        "offline_read_bytes": mars_read["deltaBytes"],
        "offline_local_write_count": mars_write["local_writes"],
    }


def _check_outage_nonce_and_reconnect(env: DemoEnv, page: Page, delay_us: int) -> dict[str, Any]:
    # 5. Outage Nonce Blocked & Reconnect
    nonce_offline = page.evaluate("() => window.nearnet.navigate('earth.test', '/nonce')")
    require(not nonce_offline["ok"])

    require(page.locator("#path-link-mr.down").count() == 1, "outage must break Mars to Relay")
    require(page.locator("#path-link-re.down").count() == 0, "outage must leave Relay to Earth intact")

    new_nonce = f"nonce-after-reconnect-{secrets.token_hex(6)}"
    env.earth_srv.secret = new_nonce
    env.set_link(True)
    page.click("#mode-gateway")
    t_rec = time.monotonic()
    # Record actual effects as chunks start, before the navigation resolves.
    nonce_online, route = page.evaluate(
        """async () => {
          const legs = [];
          const observer = new MutationObserver(records => {
            for (const record of records) for (const packet of record.addedNodes) {
              const motion = packet.getAnimations()[0];
              if (!motion) continue;
              const {direction, duration} = motion.effect.getTiming();
              legs.push([packet.closest('.path-link').id, direction, duration]);
            }
          });
          observer.observe(document.querySelector('#path-strip'), {subtree: true, childList: true});
          const result = await window.nearnet.navigate('earth.test', '/nonce');
          observer.disconnect();
          return [result, legs];
        }"""
    )
    rec_s = time.monotonic() - t_rec
    require(page.locator(".path-link.down").count() == 0, "stale outage after reconnect")
    if page.evaluate("matchMedia('(prefers-reduced-motion: reduce)').matches"):
        require(not route, "reduced motion must disable live dots")
    elif delay_us >= 100_000:
        for hop in ("path-link-mr", "path-link-re"):
            for direction in ("normal", "reverse"):
                require(any(leg[:2] == [hop, direction] for leg in route), f"missing {hop} {direction}: {route}")
        require(
            all(delay_us // 2 <= round(ms * 1000) <= delay_us // 2 + 2622 for _, _, ms in route),
            "animation duration outside gateway delay plus 32 KiB serialization",
        )
    require(nonce_online["ok"] and new_nonce in page.locator("#doc-viewport").inner_text())
    require(rec_s >= 2 * delay_us / 1000000.0 - 0.005)

    return {
        "pass": True,
        "offline_blocked": not nonce_offline["ok"],
        "reconnect_s": round(rec_s, 4),
        "causal_rtt_min_s": round((2 * delay_us) / 1e6, 4),
        "fresh_nonce_observed": True,
    }


def _check_denied_earth_only(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 6. Denied Earth-Only (negative ACL probe)
    denied_probe = page.evaluate("() => window.nearnet.navigate('earth-only.test', '/ops')")
    acl_earth_only = run_vault(env.vault_dir, "acl-check", op="reach", origin="earth-only.test", audience=AUDIENCE)
    require(not denied_probe["ok"] and (not acl_earth_only["allowed"]))
    return {"pass": True, "browser_blocked": not denied_probe["ok"], "vault_reach_allowed": acl_earth_only["allowed"]}


def _check_global_no_mirror(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 7. Global No-Mirror (online reachable, store ACL denied, offline unavailable)
    global_online = page.evaluate("() => window.nearnet.navigate('global.test', '/ephemeris')")
    require(global_online["ok"] and env.global_srv.beacon_token in page.locator("#doc-viewport").inner_text())

    run_vault(
        env.vault_dir, "add-publisher", id="pub-global", pubkey=env.earth_keys["public_key_hex"], origins="global.test"
    )
    global_bundle = run_vault(
        env.vault_dir,
        "sign-bundle",
        key=env.earth_keys["pkcs8_hex"],
        stdin_json={
            "bundle_id": "global-b1",
            "origin": "global.test",
            "publisher_id": "pub-global",
            "version": 1,
            "issued_at": env.bundle_issued_at,
            "expires_at": env.bundle_expires_at,
            "audience": AUDIENCE,
            "items": [vault_item("/ephemeris", "text/html", "Global", body_utf8="attempt-mirror")],
        },
    )
    global_ingest = run_vault(env.vault_dir, "ingest", stdin_json=global_bundle, check=False)
    require(not global_ingest.get("ok") and "acl_store_denied" in global_ingest.get("error", ""))

    env.set_link(False)
    global_offline = page.evaluate("() => window.nearnet.navigate('global.test', '/ephemeris')")
    require(not global_offline["ok"])
    env.set_link(True)

    return {
        "pass": True,
        "online_reachable": global_online["ok"],
        "vault_store_error": global_ingest.get("error"),
        "offline_unavailable": not global_offline["ok"],
    }


def run_core_checks(env: DemoEnv, page: Page, delay_us: int, screenshot_dir: Path | None = None) -> dict[str, Any]:
    """Execute Checks 1-7 and return their schema-preserving result dictionary."""
    cold_warm, optional_pred = _check_cold_warm_media_and_prediction(env, page, delay_us, screenshot_dir)
    return {
        "cold_warm_and_media": cold_warm,
        "optional_prediction": optional_pred,
        "authorized_archive_and_search": _check_authorized_archive_and_search(page),
        "mars_local_service": _check_mars_local_service(env, page),
        "outage_nonce_and_reconnect": _check_outage_nonce_and_reconnect(env, page, delay_us),
        "denied_earth_only": _check_denied_earth_only(env, page),
        "global_no_mirror": _check_global_no_mirror(env, page),
    }
