"""Checks 8-13: actions, privacy isolation, TLS validation, vault security, UI, live carriage."""

from __future__ import annotations

import contextlib
import json
from pathlib import Path
from typing import Any

from playwright.sync_api import BrowserContext, Error, Page

from _shared import require
from _shared.archive import vault_item
from _shared.tls import create_nss_profile

from .checks_core import wait_for_media
from .env import DemoEnv
from .vault_cli import AUDIENCE, run_vault


def query_earth(env: DemoEnv, path: str, **flags: str) -> dict[str, Any]:
    return run_vault(
        env.vault_dir, "query", origin="earth.test", path=path, audience=AUDIENCE, check=True, stdin_json=None, **flags
    )


def _check_actions(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 8. State-Changing Action: Drop-Ack -> Uncertain -> Reconcile without Duplicate + Conflict
    drop_res = page.evaluate(
        "() => window.nearnet.submitAction({ dropAck: true, expectedRevision: 0, customId: 'act-drop-1' })"
    )
    require(drop_res["status"] == "uncertain")
    require(env.earth_srv.total_commits == 1)  # Committed on Earth, ack dropped

    # Verify persistence across fresh vault CLI invocation (process restart)
    persisted = run_vault(env.vault_dir, "action-list")
    act_persisted = [a for a in persisted["actions"] if a["action_id"] == "act-drop-1"][0]
    require(act_persisted["status"] == "uncertain")

    # Reconcile pending actions via UI -> must confirm WITHOUT duplicating commit
    page.reload()
    rec_list = page.evaluate("() => window.nearnet.reconcilePending()")
    require(env.earth_srv.mutation_requests == 1)
    require(len(rec_list) == 1 and rec_list[0]["status"] == "confirmed")
    require(rec_list[0]["data"]["deduplicated"] is True)
    require(env.earth_srv.total_commits == 1)

    # Revisiting checkout after navigating away and clicking Back must render the
    # normalized revision ("Revision 1.") rather than "Revision ?.".
    page.evaluate("() => { window.nearnet.state.lastCheckoutOrderId = 'act-drop-1'; }")
    page.evaluate("() => window.nearnet.navigate('earth.test', '/checkout')")
    page.wait_for_function(
        "() => (document.getElementById('checkout-status')?.innerText || '').includes('Revision 1.')", timeout=5000
    )
    page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/index')")
    page.click("#btn-back")
    page.wait_for_function(
        "() => (document.getElementById('checkout-status')?.innerText || '').includes('Revision 1.')", timeout=5000
    )
    checkout_text = page.locator("#checkout-status").inner_text()
    require("Revision 1." in checkout_text and "Revision ?." not in checkout_text, checkout_text)

    # Explicit duplicate submission of same action_id -> still 1 total commit
    dup_res = page.evaluate(
        "() => window.nearnet.submitAction({ dropAck: false, expectedRevision: 0, customId: 'act-drop-1' })"
    )
    require(dup_res["status"] == "confirmed" and dup_res["response"]["deduplicated"] is True)
    require(env.earth_srv.total_commits == 1)

    mismatch = page.evaluate("() => window.nearnet.submitAction({expectedRevision: 99, customId: 'act-drop-1'})")
    require(mismatch["status"] == "conflict" and env.earth_srv.mutation_requests == 1)

    # Direct duplicate POSTs test the origin independently of the journal
    async_post = """async body => {
        const r = await fetch('https://earth.test/api/actions', {
            method:'POST', headers:{'Content-Type':'application/json'},
            body:JSON.stringify(body)
        });
        return {status:r.status, data:await r.json()};
    }"""
    duplicate = {"action_id": "act-drop-1", "payload": act_persisted["payload"], "expected_revision": 0}
    repeated = page.evaluate(async_post, duplicate)
    require(repeated["status"] == 200 and repeated["data"]["deduplicated"])
    changed = page.evaluate(async_post, {**duplicate, "payload": {"note": "changed"}})
    require(changed["status"] == 409 and changed["data"]["error"] == "idempotency_conflict")

    # Conflict: new action_id with stale expected_revision=0 when server revision is 1
    conf_res = page.evaluate(
        "() => window.nearnet.submitAction({ dropAck: false, expectedRevision: 0, customId: 'act-conflict-1' })"
    )
    require(conf_res["status"] == "conflict")
    require(env.earth_srv.total_commits == 1)

    # Non-OK / malformed action response must NEVER transition to confirmed
    env.earth_srv.fail_next_action = True
    bad_act = page.evaluate(
        "() => window.nearnet.submitAction({ dropAck: false, expectedRevision: 1, customId: 'act-503-unconfirmed' })"
    )
    require(bad_act["status"] == "uncertain" and env.earth_srv.total_commits == 1)

    env.earth_srv.wrong_receipt = True
    wrong = page.evaluate("() => window.nearnet.submitAction({expectedRevision: 1, customId: 'act-wrong'})")
    require(wrong["status"] == "uncertain" and wrong["response"]["action_id"] == "unrelated-action")
    mutations = env.earth_srv.mutation_requests
    wrong_status = page.evaluate("() => window.nearnet.reconcilePending()")
    require(len(wrong_status) == 2 and all(a["status"] == "uncertain" for a in wrong_status))
    env.earth_srv.wrong_receipt = False

    # A crash after dispatch can leave in_flight on disk; unknown status must not resend mutation
    run_vault(env.vault_dir, "action-create", origin="earth.test", id="act-interrupted")
    run_vault(env.vault_dir, "action-transition", id="act-interrupted", to="in_flight")
    page.reload()
    unknown = page.evaluate("() => window.nearnet.reconcilePending()")
    require(len(unknown) == 3 and all(a["status"] == "uncertain" and a["data"]["error"] == "unknown" for a in unknown))
    require(env.earth_srv.mutation_requests == mutations and env.earth_srv.total_commits == 1)
    inspect_confirm_text = page.locator("#inspect-confirmation").inner_text()
    require("uncertain" in inspect_confirm_text.lower())

    return {
        "pass": True,
        "drop_ack_status": drop_res["status"],
        "reconciled_status": rec_list[0]["status"],
        "reconciled_deduplicated": rec_list[0]["data"]["deduplicated"],
        "duplicate_submit_deduplicated": dup_res["response"]["deduplicated"],
        "conflict_status": conf_res["status"],
        "non_ok_503_status": bad_act["status"],
        "wrong_receipt_status": wrong["status"],
        "reconciliation_mutations": env.earth_srv.mutation_requests - mutations,
        "unknown_after_reload": len(unknown),
        "changed_intent_origin_http": changed["status"],
        "changed_revision_journal": mismatch["status"],
        "earth_total_commits": env.earth_srv.total_commits,
        "ui_confirmation_badge": inspect_confirm_text,
    }


def _attempt_private_ingest(env: DemoEnv, priv_content: str) -> dict[str, Any]:
    priv_bundle = run_vault(
        env.vault_dir,
        "sign-bundle",
        key=env.earth_keys["pkcs8_hex"],
        stdin_json={
            "bundle_id": "earth-priv-attempt",
            "origin": "earth.test",
            "publisher_id": "pub-earth-seeded",
            "version": 99,
            "issued_at": env.bundle_issued_at,
            "expires_at": env.bundle_expires_at,
            "audience": AUDIENCE,
            "items": [
                vault_item(
                    "/private-feed",
                    "text/html",
                    "Account",
                    body_utf8=priv_content,
                    cache_control="private, no-store",
                    private_principal="user-a",
                ),
                vault_item("/nonce", "text/html", "Nonce", body_utf8="nonce", cache_control="no-store"),
                vault_item(
                    "/online-only-telemetry",
                    "text/html",
                    "Online Only",
                    body_utf8="live-only",
                    cache_control="public, max-age=60",
                    online_only=True,
                ),
            ],
        },
    )
    return run_vault(env.vault_dir, "ingest", stdin_json=priv_bundle, check=False)


def _collect_shared_artifacts(env: DemoEnv, page: Page) -> bytes:
    shared_blobs = [(env.vault_dir / "vault.sqlite3").read_bytes()]
    shared_blobs.extend(fp.read_bytes() for fp in env.live_archive.state_files())
    for gname in ("mars", "relay", "earth"):
        for fname in ("routes", "bytes", "chunks"):
            fp = env.root / gname / fname
            if fp.exists():
                shared_blobs.append(fp.read_bytes())
    shared_blobs.append(page.locator("#event-log").inner_text().encode())
    return b"\n".join(shared_blobs)


def _verify_second_profile_offline_blocked(
    env: DemoEnv, browser_ctx: BrowserContext, stack: contextlib.ExitStack
) -> bool:
    profile2 = env.root / "profile2"
    profile2.mkdir()
    create_nss_profile(profile2, env.root / "ca.pem", nickname="Lab2")
    env.set_link(False)
    require(browser_ctx.browser is not None, "check failed: browser context has no browser")
    browser_obj: Any = browser_ctx.browser
    b2 = browser_obj.browser_type.launch_persistent_context(
        profile2,
        headless=True,
        proxy={"server": "http://" + env.mars_gate},
        firefox_user_prefs={"network.trr.mode": 5, "network.proxy.failover_direct": False},
    )
    stack.callback(b2.close)
    p2 = b2.new_page()
    p2_blocked = False
    try:
        p2.goto("https://earth.test/private-feed", timeout=4000)
    except Error:
        p2_blocked = True
    require(p2_blocked)
    env.set_link(True)
    return p2_blocked


def _check_private_marker_isolation(
    env: DemoEnv, page: Page, browser_ctx: BrowserContext, stack: contextlib.ExitStack
) -> tuple[dict[str, Any], tuple[str, str, str]]:
    # 9. Synthetic Private Isolation (content + credential + history marker) & Inert Generic Rendering
    priv_content = env.earth_srv.private_content
    priv_cred = env.earth_srv.private_cred
    priv_history = env.earth_srv.private_history

    priv_fetch = page.evaluate(
        """async ({hist, cred}) => {
            const r = await fetch(`https://earth.test/private-feed?h=${hist}`, {
                cache: 'no-store',
                headers: { 'Authorization': `Bearer ${cred}` }
            });
            return { ok: r.ok, cc: r.headers.get('Cache-Control'), text: await r.text() };
        }""",
        {"hist": priv_history, "cred": priv_cred},
    )
    require(priv_fetch["ok"] and priv_content in priv_fetch["text"])
    require("private" in (priv_fetch["cc"] or "").lower() and "no-store" in (priv_fetch["cc"] or "").lower())

    # Verify generic untrusted origin HTML stays completely inert in console UI
    inert_nav = page.evaluate("() => window.nearnet.navigate('earth.test', '/untrusted-probe')")
    inert_check = page.evaluate(
        "() => ({ broken: window.__inertBroken === undefined, text: document.getElementById('doc-viewport').innerText })"
    )
    require(inert_nav["ok"] and inert_check["broken"] and ("generic-inert-ok" in inert_check["text"]))

    # Attempt to ingest private content + no-store + online_only into vault -> all rejected
    priv_ingest = _attempt_private_ingest(env, priv_content)
    require(not priv_ingest.get("ok") and "no_items_stored" in priv_ingest.get("error", ""))

    combined_shared = _collect_shared_artifacts(env, page)
    secrets_tuple = (priv_content, priv_cred, priv_history)
    require(all(s.encode() not in combined_shared for s in secrets_tuple))
    priv_search = run_vault(env.vault_dir, "search", q=priv_content, audience=AUDIENCE)
    require(len(priv_search["hits"]) == 0)

    # Verify second isolated browser profile cannot observe private data offline
    p2_blocked = _verify_second_profile_offline_blocked(env, browser_ctx, stack)

    return (
        {
            "pass": True,
            "vault_ingest_rejected": priv_ingest.get("error"),
            "content_absent_from_shared_artifacts": priv_content.encode() not in combined_shared,
            "credential_absent_from_shared_artifacts": priv_cred.encode() not in combined_shared,
            "history_marker_absent_from_shared_artifacts": priv_history.encode() not in combined_shared,
            "archive_search_hits": len(priv_search["hits"]),
            "second_profile_offline_blocked": p2_blocked,
            "generic_origin_inert": inert_check["broken"],
        },
        secrets_tuple,
    )


def _check_https_identity_validation(page: Page) -> dict[str, Any]:
    # 10. HTTPS Identity Validation (wrong.test rejected with DOMAIN error)
    wrong_err = None
    try:
        page.goto("https://wrong.test/", timeout=5000)
    except Error as e:
        wrong_err = str(e).splitlines()[0]
    require(wrong_err is not None and "DOMAIN" in wrong_err)
    page.goto("https://console.mars.test/", timeout=10000)
    return {"pass": True, "wrong_host_error": wrong_err}


def _check_publisher_authority(env: DemoEnv) -> tuple[dict[str, Any], dict[str, Any]]:
    # 11a. Publisher authority: unauthorized publisher & tampered bundle
    rogue_bundle = run_vault(
        env.vault_dir,
        "sign-bundle",
        key=env.rogue_keys["pkcs8_hex"],
        stdin_json={
            "bundle_id": "rogue-b1",
            "origin": "earth.test",
            "publisher_id": "pub-rogue",
            "version": 50,
            "issued_at": env.bundle_issued_at,
            "expires_at": env.bundle_expires_at,
            "audience": AUDIENCE,
            "items": [],
        },
    )
    rogue_res = run_vault(env.vault_dir, "ingest", stdin_json=rogue_bundle, check=False)
    require("unauthorized_publisher_origin" in rogue_res.get("error", ""))

    tampered = json.loads(json.dumps(env.signed_bundle_v1))
    tampered["payload"]["version"] = 51
    tampered_res = run_vault(env.vault_dir, "ingest", stdin_json=tampered, check=False)
    require("invalid_signature" in tampered_res.get("error", ""))
    return rogue_res, tampered_res


def _check_serve_and_forward_acl(env: DemoEnv, page: Page) -> tuple[dict[str, Any], bool]:
    # 11b. Distinct serve ACL (/staged stored in v1, denied on serve)
    staged_q = query_earth(env, "/staged")
    require(staged_q["status"] == "acl_serve_denied")

    # 11c. Distinct forward ACL on relay (remove global.test:443 temporarily)
    relay_routes_file = env.root / "relay/routes"
    orig_relay = json.loads(relay_routes_file.read_text())
    try:
        relay_routes_file.write_text(json.dumps({k: v for k, v in orig_relay.items() if k != "global.test:443"}))
        run_vault(
            env.vault_dir, "acl-set", origin="global.test", reach="true", store="false", serve="false", forward="false"
        )
        fwd_check = run_vault(env.vault_dir, "acl-check", op="forward", origin="global.test")
        global_fwd_blocked = page.evaluate("() => window.nearnet.navigate('global.test', '/ephemeris')")
        earth_still_ok = page.evaluate("() => window.nearnet.navigate('earth.test', '/nonce')")
        require(not fwd_check["allowed"] and (not global_fwd_blocked["ok"]) and earth_still_ok["ok"])
    finally:
        relay_routes_file.write_text(json.dumps(orig_relay))
    return staged_q, not fwd_check["allowed"] and not global_fwd_blocked["ok"]


def _check_vary_semantics(
    env: DemoEnv, page: Page
) -> tuple[dict[str, Any], dict[str, Any], dict[str, Any], dict[str, Any]]:
    # 11d. Vary header matching (archive vault + live origin) & archive search never leaks Vary
    vary_ok = query_earth(env, "/variant", headers_json=json.dumps({"X-Theme": "dark"}))
    vary_miss = query_earth(env, "/variant", headers_json=json.dumps({"X-Theme": "light"}))
    require(vary_ok["allowed"] and vary_miss["status"] == "vary_mismatch")
    arch_vary_search = page.evaluate(
        "() => fetch('https://archive.mars.test/search?q=variant', {cache:'no-store'}).then(r=>r.json())"
    )
    require(len(arch_vary_search["hits"]) == 0)
    live_vary = page.evaluate(
        """async () => {
            const a = await fetch('https://earth.test/variant', { headers: {'X-Theme':'dark'}, cache:'no-store' });
            const b = await fetch('https://earth.test/variant', { headers: {'X-Theme':'light'}, cache:'no-store' });
            return { vary: a.headers.get('Vary'), dark: await a.text(), light: await b.text() };
        }"""
    )
    require(
        live_vary["vary"] == "X-Theme"
        and live_vary["dark"] == "variant-theme:dark"
        and (live_vary["light"] == "variant-theme:light")
    )
    return vary_ok, vary_miss, arch_vary_search, live_vary


def _check_clock_and_expiry(env: DemoEnv) -> tuple[dict[str, Any], dict[str, Any]]:
    # 11e. Uncertain clock & expiry during isolation
    doc_effective_exp = min(env.bundle_expires_at, env.bundle_issued_at + 300)
    q_uncertain = query_earth(env, "/docs/index", now=str(doc_effective_exp - 8), uncertainty="15")
    require(q_uncertain["status"] == "uncertain_clock", q_uncertain)
    q_expired = query_earth(env, "/docs/index", now=str(doc_effective_exp + 10), uncertainty="5")
    require(q_expired["status"] == "expired", q_expired)
    return q_uncertain, q_expired


def _check_etag_304_revalidation(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 11f. Live ETag 304 revalidation within signed grant ONLY
    conditional_get = """async () => {
            const r1 = await fetch('https://earth.test/etag-doc', { cache: 'no-store' });
            const etag = r1.headers.get('ETag');
            const body1 = await r1.text();
            const r2 = await fetch('https://earth.test/etag-doc', { cache: 'no-store', headers: { 'If-None-Match': etag } });
            return { status1: r1.status, etag: r2.headers.get('ETag'), body1, status2: r2.status,
                cc: r2.headers.get('Cache-Control') || '', vary: r2.headers.get('Vary') || '' };
        }"""
    reval_304 = page.evaluate(conditional_get)
    require(reval_304["status1"] == 200 and reval_304["status2"] == 304)
    reval_now = env.bundle_issued_at + 120
    run_vault(
        env.vault_dir,
        "revalidate",
        origin="earth.test",
        path="/etag-doc",
        code="304",
        etag=reval_304["etag"],
        cache_control=reval_304["cc"],
        vary=reval_304["vary"],
        expires_at=str(env.bundle_expires_at),
        now=str(reval_now),
    )
    q_after_reval = query_earth(env, "/etag-doc", now=str(reval_now + 10), uncertainty="5")
    require(q_after_reval["allowed"] and q_after_reval["age_s"] == 10)
    q_reval_after_signed_expiry = query_earth(env, "/etag-doc", now=str(env.bundle_expires_at + 10), uncertainty="5")
    require(q_reval_after_signed_expiry["status"] == "expired")

    env.earth_srv.etag_cache_control = "public, max-age=0, must-revalidate"
    changed_304 = page.evaluate(conditional_get)
    require(changed_304["status2"] == 304 and changed_304["cc"] == env.earth_srv.etag_cache_control)
    target = ["--origin", "earth.test", "--path", "/etag-doc", "--now", str(reval_now + 12)]
    refused = run_vault(
        env.vault_dir,
        "revalidate",
        *target,
        "--code",
        "304",
        "--etag",
        changed_304["etag"],
        "--cache-control",
        changed_304["cc"],
        "--vary",
        changed_304["vary"],
        "--expires-at",
        str(env.bundle_expires_at),
        check=False,
    )
    require("revalidation_policy_changed" in refused["error"])
    after_change = run_vault(env.vault_dir, "query", *target, "--audience", AUDIENCE)
    require(not after_change["allowed"] and after_change["status"] == "miss")
    return {
        "revalidation_304_status": reval_304["status2"],
        "changed_304_cache_policy": after_change["status"],
        "revalidated_within_grant_allowed": q_after_reval["allowed"],
        "revalidated_after_signed_expiry_status": q_reval_after_signed_expiry["status"],
    }


def _check_revocation_before_expiry(env: DemoEnv, page: Page) -> tuple[dict[str, Any], int, dict[str, Any]]:
    # 11g. Revocation before expiry
    rev_signed = run_vault(
        env.vault_dir,
        "sign-revocation",
        key=env.earth_keys["pkcs8_hex"],
        stdin_json={
            "revocation_id": "rev-seeded-v1",
            "origin": "earth.test",
            "publisher_id": "pub-earth-seeded",
            "seq": 1,
            "issued_at": env.bundle_issued_at + 5,
            "revoke_bundle_id": "earth-seeded-v1",
            "revoke_path": None,
            "revoke_before_version": None,
            "reason": "errata_recall_before_expiry",
        },
    )
    run_vault(env.vault_dir, "revoke", stdin_json=rev_signed)
    q_revoked = query_earth(env, "/docs/index", now=str(env.bundle_issued_at + 70), uncertainty="5")
    require(q_revoked["status"] == "revoked")
    arch_rev_http = page.evaluate(
        "() => fetch('https://archive.mars.test/snapshot/earth.test/docs/index', {cache:'no-store'}).then(r => r.status)"
    )
    require(arch_rev_http == 410)
    return q_revoked, arch_rev_http, rev_signed


def _check_replay_after_upgrade(env: DemoEnv, rev_signed: dict[str, Any]) -> tuple[dict[str, Any], dict[str, Any]]:
    # 11h. Upgrade to v2 then reject older replay across fresh vault CLI processes
    b2_payload = json.loads(json.dumps(env.signed_bundle_v1["payload"]))
    b2_payload["bundle_id"] = "earth-seeded-v2"
    b2_payload["version"] = 2
    b2_payload["expires_at"] = env.bundle_expires_at + 600
    signed_v2 = run_vault(env.vault_dir, "sign-bundle", key=env.earth_keys["pkcs8_hex"], stdin_json=b2_payload)
    run_vault(env.vault_dir, "ingest", stdin_json=signed_v2)

    replay_v1 = run_vault(env.vault_dir, "ingest", stdin_json=env.signed_bundle_v1, check=False)
    replay_rev = run_vault(env.vault_dir, "revoke", stdin_json=rev_signed, check=False)
    require("replay_rejected" in replay_v1.get("error", ""))
    require("replay_rejected" in replay_rev.get("error", ""))
    return replay_v1, replay_rev


def _check_vault_security_and_cache_semantics(env: DemoEnv, page: Page) -> dict[str, Any]:
    rogue_res, tampered_res = _check_publisher_authority(env)
    staged_q, forward_denied = _check_serve_and_forward_acl(env, page)
    vary_ok, vary_miss, arch_vary_search, live_vary = _check_vary_semantics(env, page)
    q_uncertain, q_expired = _check_clock_and_expiry(env)
    revalidation = _check_etag_304_revalidation(env, page)
    q_revoked, arch_rev_http, rev_signed = _check_revocation_before_expiry(env, page)
    replay_v1, replay_rev = _check_replay_after_upgrade(env, rev_signed)

    return {
        "pass": True,
        "unauthorized_publisher_error": rogue_res.get("error"),
        "tampered_signature_error": tampered_res.get("error"),
        "distinct_acl_serve_denied": staged_q["status"],
        "distinct_acl_forward_denied": forward_denied,
        "vary_match_allowed": vary_ok["allowed"],
        "vary_mismatch_status": vary_miss["status"],
        "archive_search_vary_leaked": len(arch_vary_search["hits"]),
        "live_vary": live_vary,
        "uncertain_clock_status": q_uncertain["status"],
        "expired_status": q_expired["status"],
        "revalidation_304_status": revalidation["revalidation_304_status"],
        "changed_304_cache_policy": revalidation["changed_304_cache_policy"],
        "revalidated_within_grant_allowed": revalidation["revalidated_within_grant_allowed"],
        "revalidated_after_signed_expiry_status": revalidation["revalidated_after_signed_expiry_status"],
        "revoked_before_expiry_status": q_revoked["status"],
        "archive_http_revoked_code": arch_rev_http,
        "older_bundle_replay_error": replay_v1.get("error"),
        "older_revocation_replay_error": replay_rev.get("error"),
    }


def _check_interactive_ui_controls(env: DemoEnv, page: Page, screenshot_dir: Path | None) -> dict[str, Any]:
    # 12. Interactive UI Controls, Drawers, Keyboard Escape & Responsive Mobile Verification
    page.click("#mode-archive")
    page.click("#btn-nav-toggle")
    page.click('button.nav-btn[data-path="/docs/index"]')
    page.wait_for_selector("#archive-banner.visible", timeout=5000)
    require("Preloaded archive" in page.locator("#archive-banner").inner_text())

    page.click("#btn-nav-toggle")
    page.fill("#search-input", "idempotency")
    page.click("#btn-search")
    page.wait_for_function(
        "() => document.getElementById('doc-viewport').innerText.includes('How Orders & Permissions Work')",
        timeout=5000,
    )

    page.click("#btn-dashboard")
    require(
        "make dashboard" in page.inner_text("#dashboard-guide")
        and page.locator("#dashboard-guide [data-view]:visible").count() == 2,
        "Dashboard launch instructions or links missing",
    )
    for view in ("orbit", "architecture"):
        page.click(f'#dashboard-guide [data-view="{view}"]')
        page.wait_for_selector("#dashboard-status")
    page.keyboard.press("Escape")
    page.wait_for_selector("#dashboard-guide", state="hidden")
    page.focus("#btn-tools")
    page.keyboard.press("ArrowDown")
    require(page.locator("#btn-drawer-actions:focus").count() == 1, "Tools did not focus its first item")
    page.keyboard.press("Enter")
    require(page.locator("#context-drawer.open").count() == 1)
    require(page.locator("#panel-actions.active").count() == 1)
    page.keyboard.press("ArrowRight")
    require(page.locator("#tab-replica:focus").count() == 1, "Drawer tab focus did not move")
    page.keyboard.press("ArrowRight")
    require(page.locator("#panel-inspector.active").count() == 1)
    page.click("#tab-log")
    require(page.locator("#panel-log.active").count() == 1)
    page.keyboard.press("Escape")
    require(page.locator("#context-drawer.open").count() == 0)

    page.click("#btn-link-toggle")
    page.wait_for_function("document.querySelector('#link-label').textContent.includes('Offline')")
    require((env.root / "relay/down").exists() and "Offline" in page.locator("#link-label").inner_text())
    page.click("#btn-link-toggle")
    page.wait_for_function("document.querySelector('#link-label').textContent.includes('Online')")
    require(not (env.root / "relay/down").exists() and "Online" in page.locator("#link-label").inner_text())

    page.click("#btn-nav-toggle")
    page.click('button.nav-btn[data-path="/docs/index"]')
    wait_for_media(page)
    desktop_overflow = page.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
    require(not desktop_overflow)

    page.set_viewport_size({"width": 390, "height": 844})
    page.wait_for_timeout(150)
    mobile_overflow = page.evaluate("() => document.documentElement.scrollWidth > window.innerWidth")
    require(not mobile_overflow)
    if screenshot_dir is not None:
        page.screenshot(path=str(screenshot_dir / "browser-mobile.png"), full_page=False)

    page.click("#btn-nav-toggle")
    require(page.locator("#nav-rail.open").count() == 1)
    page.keyboard.press("Escape")
    require(page.locator("#nav-rail.open").count() == 0)

    return {
        "pass": True,
        "archive_nav_click_ok": True,
        "ui_search_submit_ok": True,
        "contextual_drawers_and_escape_ok": True,
        "link_toggle_button_ok": True,
        "desktop_horizontal_overflow": desktop_overflow,
        "mobile_horizontal_overflow": mobile_overflow,
        "mobile_nav_drawer_ok": True,
    }


def _verify_initial_live_carriage_state(env: DemoEnv, page: Page) -> tuple[dict[str, Any], dict[str, Any], str]:
    # 13a. Store separation & initially empty Mars carriage store
    require(env.live_archive.root.resolve() != env.vault_dir.resolve())
    standalone_orbital = query_earth(env, "/docs/orbital-relay")
    require(standalone_orbital["status"] == "miss" and (not standalone_orbital["allowed"]))

    init_st = env.live_archive.status()
    require(init_st["nodes"]["mars"]["vault_items_count"] == 0 and init_st["mars_max_version"] == 0)
    require(init_st["earth_to_relay_bytes"] == 0 and init_st["relay_to_mars_bytes"] == 0)
    require(init_st["mars_doc_status"]["status"] == "miss" and (not init_st["mars_doc_status"]["allowed"]))

    page.click("#mode-archive")
    seeded_check = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/index')")
    seeded_banner = page.locator("#archive-banner").inner_text()
    require(seeded_check["ok"] and "Preloaded archive" in seeded_banner)

    before_nav = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/orbital-relay')")
    require(not before_nav["ok"] and before_nav["statusCode"] == 404)
    require(before_nav["source"] == "live-carriage-empty (404)" and before_nav["deltaBytes"] == 0)
    return init_st, before_nav, seeded_banner


def _deliver_live_bundle_via_ui(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 13b. Deliver real signed bundle Earth -> Relay -> Mars over pinned mTLS via UI control
    page.click("#btn-tools")
    page.click("#btn-drawer-replica")
    require(page.locator("#context-drawer.open").count() == 1)
    require(page.locator("#panel-replica.active").count() == 1)
    page.click("#btn-carriage-deliver")
    page.wait_for_function(
        "() => document.getElementById('carriage-mars-state').innerText.includes('Available')", timeout=10000
    )
    delivered_st = env.live_archive.status()
    require(delivered_st["earth_max_version"] == 1)
    require(delivered_st["relay_max_version"] == 1)
    require(delivered_st["mars_max_version"] == 1)
    require(delivered_st["nodes"]["mars"]["vault_items_count"] == 1)
    require(delivered_st["earth_to_relay_bytes"] > 0)
    require(delivered_st["relay_to_mars_bytes"] == delivered_st["earth_to_relay_bytes"])
    require(delivered_st["relay_queue_for_mars"]["items"] == 0)
    require(delivered_st["nodes"]["earth"]["fed_metrics"]["delivered_out"] >= 1)
    require(delivered_st["nodes"]["relay"]["fed_metrics"]["accepted_in"] >= 1)
    require(delivered_st["nodes"]["relay"]["fed_metrics"]["delivered_out"] >= 1)
    require(delivered_st["nodes"]["mars"]["fed_metrics"]["accepted_in"] >= 1)
    require(delivered_st["nodes"]["mars"]["carriage_metrics"]["bundles_ingested_remote"] >= 1)
    return delivered_st


def _verify_offline_replica(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 13c. Disconnect Relay via UI toggle -> verify live replica serves offline with 0 browser proxy bytes
    page.keyboard.press("Escape")
    page.click("#btn-link-toggle")
    page.wait_for_function("document.querySelector('#link-label').textContent.includes('Offline')")
    require((env.root / "relay/down").exists())

    page.click("#mode-gateway")
    live_offline_probe = page.evaluate("() => window.nearnet.navigate('earth.test', '/nonce')")
    require(not live_offline_probe["ok"])

    page.click("#mode-archive")
    offline_live_hit = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/orbital-relay')")
    offline_live_banner = page.locator("#archive-banner").inner_text()
    offline_live_text = page.locator("#doc-viewport").inner_text()
    require(offline_live_hit["ok"] and offline_live_hit["statusCode"] == 200)
    require(offline_live_hit["deltaBytes"] == 0)
    require(offline_live_hit["source"] == "live-carriage-replica (mTLS)")
    require("Signed copy from Earth" in offline_live_banner and "pub-earth-live" in offline_live_banner)
    require("News: Solar Storm Advisory" in offline_live_text)

    offline_live_search = page.evaluate("() => window.nearnet.runSearch('conjunction')")
    require(offline_live_search["ok"] and offline_live_search["deltaBytes"] == 0)
    require(
        any(
            h["path"] == "/docs/orbital-relay" and h.get("archive_kind") == "live_carriage"
            for h in offline_live_search["hits"]
        )
    )
    return offline_live_hit


def _revoke_during_disconnection(
    env: DemoEnv, page: Page, delivered_st: dict[str, Any]
) -> tuple[dict[str, Any], dict[str, Any]]:
    # 13d. Issuer revokes on Earth WHILE DISCONNECTED -> queued on Relay, Mars still serves offline
    page.click("#btn-tools")
    page.click("#btn-drawer-replica")
    page.click("#btn-carriage-revoke")
    page.wait_for_function(
        "() => document.getElementById('carriage-relay-queue').innerText.includes('1 item')", timeout=10000
    )
    part_rev_st = env.live_archive.status()
    require(part_rev_st["earth_max_rev_seq"] == 1)
    require(part_rev_st["relay_max_rev_seq"] == 1)
    require(part_rev_st["mars_max_rev_seq"] == 0)
    require(part_rev_st["relay_queue_for_mars"]["items"] == 1)
    require(part_rev_st["relay_queue_for_mars"]["bytes"] > 0)
    require(part_rev_st["earth_to_relay_bytes"] > delivered_st["earth_to_relay_bytes"])
    still_served_offline = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/orbital-relay')")
    require(still_served_offline["ok"] and still_served_offline["statusCode"] == 200)
    return part_rev_st, still_served_offline


def _reconnect_and_verify_revocation(env: DemoEnv, page: Page) -> tuple[dict[str, Any], dict[str, Any], dict[str, Any]]:
    # 13e. Reconnect Relay via UI toggle -> queued signed revocation arrives on Mars -> HTTP 410 Revoked
    page.keyboard.press("Escape")
    page.click("#btn-link-toggle")
    page.wait_for_function("document.querySelector('#link-label').textContent.includes('Online')")
    require(not (env.root / "relay/down").exists())

    reconn_st = env.live_archive.status()
    require(reconn_st["mars_max_rev_seq"] == 1)
    require(reconn_st["relay_queue_for_mars"]["items"] == 0)
    require(reconn_st["relay_to_mars_bytes"] == reconn_st["earth_to_relay_bytes"])
    require(reconn_st["nodes"]["mars"]["carriage_metrics"]["revocations_applied_remote"] >= 1)

    after_rev_nav = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/orbital-relay')")
    after_rev_banner = page.locator("#archive-banner").inner_text()
    after_rev_viewport = page.locator("#doc-viewport").inner_text()
    require(not after_rev_nav["ok"] and after_rev_nav["statusCode"] == 410)
    require(after_rev_nav["source"] == "live-carriage-revoked (410)")
    require("Revoked" in after_rev_banner)
    require("errata_withdrawal_while_disconnected" in after_rev_viewport)

    after_rev_search = page.evaluate("() => window.nearnet.runSearch('conjunction')")
    require(after_rev_search["ok"])
    require(all(h["path"] != "/docs/orbital-relay" for h in after_rev_search["hits"]))

    unauth_mars_q = env.live_archive.query("earth.test", "/docs/orbital-relay", audience="unlisted-region")
    require(not unauth_mars_q["allowed"] and unauth_mars_q["status"] == "acl_serve_denied")
    return reconn_st, after_rev_nav, unauth_mars_q


def _verify_live_secret_isolation(env: DemoEnv, secrets_tuple: tuple[str, str, str]) -> None:
    live_state_bytes = b"\n".join(fp.read_bytes() for fp in env.live_archive.state_files())
    require(all(s.encode() not in live_state_bytes for s in secrets_tuple))


def _verify_expiry_and_tour_reissue(env: DemoEnv, page: Page) -> dict[str, Any]:
    # 1) After v1 was revoked, reset tour and verify reissuing v2 in the same session restores access.
    page.click("#btn-tour")
    page.wait_for_selector("#tour-panel:not(.hidden)", timeout=5000)
    page.click("#btn-tour-reset")
    toast_text = page.locator("#toast").inner_text()
    require("new signed version" in toast_text.lower(), f"Tour reset toast did not explain reissue: {toast_text!r}")
    require("restart make demo" not in toast_text.lower(), "Tour reset toast still tells user to restart demo")
    require(
        "done" not in (page.locator('.tour-step[data-tour-step="5"]').get_attribute("class") or ""),
        "Tour step 5 should be resettable for reissue",
    )
    require(
        "done" not in (page.locator('.tour-step[data-tour-step="6"]').get_attribute("class") or ""),
        "Tour step 6 should be resettable after withdrawal",
    )

    page.click('.tour-action[data-tour-action="5"]')
    page.wait_for_function(
        "() => document.getElementById('archive-banner')?.innerText.includes('live-orbital-v2')", timeout=10000
    )
    v2_st = env.live_archive.status()
    require(v2_st["mars_max_version"] == 2 and v2_st["mars_doc_status"]["allowed"], "v2 reissue did not restore access")

    # 2) Advance the fixture clock past v2's 300 s expiry WITHOUT revoking -> must report Expired, NOT Revoked or Empty.
    expires = env.live_archive.mars.query("earth.test", "/docs/orbital-relay")["expires_at"]
    try:
        env.archive_srv.clock_override = expires - 2
        uncertain_nav = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/orbital-relay')")
        uncertain_banner = page.locator("#archive-banner").inner_text()
        require(
            not uncertain_nav["ok"]
            and uncertain_nav["statusCode"] == 410
            and uncertain_nav["source"] == "live-carriage-uncertain-clock (410)",
            f"Expected uncertain-clock 410, got {uncertain_nav}",
        )
        require("Clock uncertainty" in uncertain_banner and "Revoked" not in uncertain_banner, uncertain_banner)

        env.archive_srv.clock_override = expires + 10
        expired_nav = page.evaluate("() => window.nearnet.navigate('earth.test', '/docs/orbital-relay')")
        expired_banner = page.locator("#archive-banner").inner_text()
        require(
            not expired_nav["ok"]
            and expired_nav["statusCode"] == 410
            and expired_nav["source"] == "live-carriage-expired (410)",
            f"Expected expired 410, got {expired_nav}",
        )
        require(
            "Expired" in expired_banner
            and "Revoked" not in expired_banner
            and "retraction" not in expired_banner.lower(),
            f"Expired banner mislabeled as revocation: {expired_banner!r}",
        )
        page.click("#btn-tools")
        page.click("#btn-drawer-replica")
        page.wait_for_function(
            "() => document.getElementById('carriage-mars-state')?.innerText.includes('Expired')", timeout=5000
        )
        mars_state_text = page.locator("#carriage-mars-state").inner_text()
        require("Expired" in mars_state_text and "Empty" not in mars_state_text, mars_state_text)
        page.keyboard.press("Escape")
        require(
            "done" not in (page.locator('.tour-step[data-tour-step="6"]').get_attribute("class") or ""),
            "Expired 410 must not mark revocation tour step 6 as done",
        )

        # Disconnected delivery from an error view must queue at Relay and preserve the toast
        # notification instead of navigating away and hiding it.
        env.set_link(False)
        page.click(".error-actions button.btn.primary")
        page.wait_for_function(
            "() => document.getElementById('toast')?.classList.contains('visible') "
            "&& (document.getElementById('toast')?.innerText || '').includes('queued at the Relay')",
            timeout=10000,
        )
        toast_text = page.locator("#toast").inner_text()
        require("queued at the Relay" in toast_text, f"Expected queued delivery toast, got {toast_text!r}")
    finally:
        env.set_link(True)
        env.archive_srv.clock_override = None

    return {
        "reissued_version": v2_st["mars_max_version"],
        "expired_410_source": expired_nav["source"],
        "uncertain_clock_410_source": uncertain_nav["source"],
        "expired_status_panel_distinct": True,
    }


def _check_live_signed_carriage(env: DemoEnv, page: Page, secrets_tuple: tuple[str, str, str]) -> dict[str, Any]:
    # 13. Live 3-Process Rust Carriage Delivery & Disconnected Revocation in Firefox
    page.set_viewport_size({"width": 1280, "height": 840})
    page.wait_for_timeout(100)

    init_st, before_nav, seeded_banner = _verify_initial_live_carriage_state(env, page)
    page.evaluate("""() => {
      window.signedHops = [];
      window.signedObserver = new MutationObserver(records => {
        for (const record of records) for (const packet of record.addedNodes) {
          if (packet.dataset?.transport !== 'signed') continue;
          const timing = packet.getAnimations()[0]?.effect.getTiming();
          if (timing?.direction === 'reverse') {
            window.signedHops.push([packet.closest('.path-link').id, timing.duration]);
          }
        }
      });
      window.signedObserver.observe(document.querySelector('#path-strip'), {subtree:true, childList:true});
    }""")

    def check_hops(expected: set[str]) -> None:
        hops = page.evaluate("window.signedHops.splice(0)")
        if page.evaluate("matchMedia('(prefers-reduced-motion: reduce)').matches"):
            require(not hops, "signed motion ignored reduced motion")
        elif env.delay_us >= 100_000:
            require({hop for hop, _ in hops} == expected, f"incorrect signed traffic: {hops}")
            require(
                all(env.delay_us // 2 <= round(ms * 1000) <= env.delay_us // 2 + 2622 for _, ms in hops),
                "signed hop duration outside configured delay and serialization range",
            )

    delivered_st = _deliver_live_bundle_via_ui(env, page)
    check_hops({"path-link-re", "path-link-mr"})
    offline_live_hit = _verify_offline_replica(env, page)
    part_rev_st, still_served_offline = _revoke_during_disconnection(env, page, delivered_st)
    check_hops({"path-link-re"})
    require(page.locator("#replica-path-relay-queue").inner_text() == "1 queued", "missing relay queue")
    reconn_st, after_rev_nav, unauth_mars_q = _reconnect_and_verify_revocation(env, page)
    check_hops({"path-link-mr"})
    page.evaluate("window.signedObserver.disconnect()")
    require(not page.locator("#path-relay-queue").is_visible(), "queue still visible after drain")
    expiry_and_reissue = _verify_expiry_and_tour_reissue(env, page)
    _verify_live_secret_isolation(env, secrets_tuple)

    return {
        "pass": True,
        "separate_live_store_from_cli": True,
        "seeded_fixture_explicitly_labeled": "Preloaded archive" in seeded_banner,
        "initial_mars_items": init_st["nodes"]["mars"]["vault_items_count"],
        "initial_mars_http_status": before_nav["statusCode"],
        "delivered_version": delivered_st["mars_max_version"],
        "delivered_earth_to_relay_bytes": delivered_st["earth_to_relay_bytes"],
        "delivered_relay_to_mars_bytes": delivered_st["relay_to_mars_bytes"],
        "offline_hit_status": offline_live_hit["statusCode"],
        "offline_hit_browser_bytes": offline_live_hit["deltaBytes"],
        "offline_hit_source": offline_live_hit["source"],
        "offline_search_found_live_doc": True,
        "revoked_while_disconnected_relay_queued_items": part_rev_st["relay_queue_for_mars"]["items"],
        "revoked_while_disconnected_relay_queued_bytes": part_rev_st["relay_queue_for_mars"]["bytes"],
        "revoked_while_disconnected_mars_still_served": still_served_offline["ok"],
        "reconnected_mars_rev_seq": reconn_st["mars_max_rev_seq"],
        "reconnected_relay_queued_items": reconn_st["relay_queue_for_mars"]["items"],
        "reconnected_total_carriage_bytes": reconn_st["total_carriage_bytes"],
        "after_reconnect_http_status": after_rev_nav["statusCode"],
        "after_reconnect_source": after_rev_nav["source"],
        "unlisted_audience_mars_status": unauth_mars_q["status"],
        "private_markers_absent_from_live_carriage": True,
        **expiry_and_reissue,
    }


def run_security_checks(
    env: DemoEnv,
    page: Page,
    browser_ctx: BrowserContext,
    stack: contextlib.ExitStack,
    screenshot_dir: Path | None = None,
) -> tuple[dict[str, dict[str, Any]], tuple[str, str, str]]:
    """Execute Checks 8-13 and return `(results_dict, private_secrets_tuple)`."""
    actions_res = _check_actions(env, page)
    priv_res, secrets_tuple = _check_private_marker_isolation(env, page, browser_ctx, stack)
    return (
        {
            "action_drop_ack_reconcile_duplicate_conflict": actions_res,
            "synthetic_private_marker_isolation": priv_res,
            "https_identity_validation": _check_https_identity_validation(page),
            "vault_security_and_cache_semantics": _check_vault_security_and_cache_semantics(env, page),
            "interactive_ui_controls": _check_interactive_ui_controls(env, page, screenshot_dir),
            "live_signed_carriage_delivery_and_revocation": _check_live_signed_carriage(env, page, secrets_tuple),
        },
        secrets_tuple,
    )
