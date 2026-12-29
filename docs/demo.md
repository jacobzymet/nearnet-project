# Browse from Mars in Firefox

[Explore the interactive system maps](architecture-explorer.md) in the local dashboard.

[Try the offline and signed delivery walkthroughs](follow-a-request.md).

Run `make demo` after [setup](../README.md#setup-and-command-reference). Firefox opens a simulated **Mars Field Browser** at `https://console.mars.test/`. Open a page, cut the Earth link, and try opening it again. What you can still read depends on how the page reached Mars.

Choose **Dashboard** in the Firefox toolbar to open the orbital simulator or architecture explorer in your regular browser. Start `make dashboard` in a second terminal first. The buttons use the default port, 8765. The orbital simulation runs independently of the Firefox session.

Everything runs on `127.0.0.1` with synthetic sites, certificates and data. The demo leaves your system trust store, hosts file and personal profiles alone.

## 1. Topology & Delivery Modes

```text
Firefox (Playwright, disposable NSS CA profile, default TLS hostname validation)
   │
   ▼  HTTP CONNECT proxy
[mars gate]  ──(chain=false, 0 B metered)──▶  mars.test           (Mars Local Service)
   │                                          archive.mars.test   (Authorized Archive → live carriage Mars + separate seeded vault CLI)
   │                                          console.mars.test   (Mars Field Browser)
   │
   │  chain=true, hop_delay = delay_us/2 (metered in mars/bytes & mars/chunks)
   ▼
[relay gate] ──(forward ACL + relay/down outage switch, hop_delay = delay_us/2)
   │
   ▼
[earth gate] ──(chain=false)──▶  earth.test        (Linked docs, search, SVG/PNG media, /nonce, /private-feed, /variant, /etag-doc, /api/actions, /checkout)
                                 global.test       (Online-Only Origin: reach=true, store=false)
                                 earth-only.test   (Earth-Only Origin: reach=false, omitted from mars & relay routes → 403)
                                 wrong.test        (Routed to earth.test cert → SSL_ERROR_BAD_CERT_DOMAIN)

Separate 3-process Rust signed replica carriage (pinned TLS 1.3 mTLS, separate vault dirs):
[earth carriage] ──(mTLS)──▶ [relay carriage] ──(mTLS, partitioned when Relay Offline)──▶ [mars carriage (starts empty)]
```

### The browser interface

With **Tools** focused, use the up and down arrows to choose a tool. Press Enter to open it. Left and right arrows switch tabs, Home and End jump to the first and last tabs, and Escape returns to the browser.

The browser shows the simulated network around each page.

- **Browser bar**: editable address field (`https://earth.test/docs/index`, `mars://home`), back/forward history, reload, and loading indicator; the simulation strip below holds the active delivery switch (**Live** / **Cache** / **Archive**) and Earth link controls. Press `R` to reload, `Alt+Left`/`Alt+Right` for history.
- **Network path**: Arrows point toward the receiving end of each link. One arrow groups simultaneous chunks moving in the same direction. Orange indicates browser traffic and blue indicates signed archive traffic. Both include connection setup and replies. The relay holds queued items during outages. Replica shows verified delivery on Mars. Reduced motion disables the arrows. Chunks that finish before the browser can draw them are skipped.
- **Byte meters** show the last document or search (`Page`), cumulative speculative requests since the console loaded (`Prefetch`) and cumulative proxy traffic including images and actions (`Session`). Signed transfers have separate counters in Replica and Inspector.
- **Guided tour**: a stateful 6-step checklist in the page with `Show me` actions. It advances as real events happen (live fetch, cache hit, link cut, offline read, signed delivery, revocation), persists across reloads, and can be restarted. Use **Run step** to advance without opening the checklist, **Steps** to see all six actions, and **Guided tour** to show or hide the guide. Select the Nearnet logo to return home and resume later.
- **Scenario cards** on the landing page jump straight into offline reading, prefetch survival, signed delivery, or the lost-order checkout flow.
- **Availability badges** beside each destination update with the current mode and link status (`Saved`, `Prefetched`, `Cached`, `Needs Earth`, `Blocked`, `Local`, `Revoked`, `Expired`, `Clock?`, `Empty`, `Live v1`, `Live only`, `Queued`, `Online only`, `Offline`).
- **Error and fallback pages** explain what happened and list pages that still work locally. A 404 live-replica page has a direct **Send Signed Copy to Mars** button; an outage page lists cached and local destinations.
- Drawers are keyboard-accessible dialogs: `Escape` closes them, focus returns to the trigger, and `Tab` stays inside the open drawer. `T` toggles the guided tour; `L` cuts/restores the Earth link.

The network path shows whether Earth is online or offline. Choose **Disconnect** to simulate an outage or **Reconnect** to restore the link. The link delay defaults to 150 ms one-way (scaled down from the real 6–22 minutes) so transfers are visible; `--delay-us` changes it.

### Delivery modes

Switching mode **replays the current page** in the new mode after a brief moment, so you can watch the same request become a live fetch, a 0 B cache hit, or a local archive read. The `what happened` strip and archive banner explain each result in plain language; technical details stay in **Inspector**.

1. **Live (`gateway`)**: live requests to Earth origins through `mars -> relay -> earth` with `cache: "no-store"`. No speculative prefetch and no archive fallback.
2. **Cache (`predict`)** uses Firefox's HTTP cache (`cache: "default"`). Turn on **Prefetch** (`#opt-predict`) to fetch public links marked `a[data-prefetch="safe"]` under `/docs/`. Prefetched links get a `saved` badge in the page and the bytes are counted separately. Private pages, `no-store` responses and `/nonce` are excluded. Each profile keeps its own history.
3. **Archive (`archive`)** serves pages, media and search results from `https://archive.mars.test/`. The banner tells you which store answered.
   - **Signed copy from Earth** comes from the Mars `carriage` process. Its store starts empty. Earth signs `/docs/orbital-relay` as `pub-earth-live` and sends it through the relay over pinned mTLS. Reading the copy costs zero browser proxy bytes. **Replica** and **Inspector** show what it cost to deliver the copy on each link and how many items are waiting at the relay.
   - **Preloaded archive** comes from a separate `vault` (`pub-earth-seeded`). It starts with `/docs/index`, `/docs/caching-semantics`, `/docs/authority-model`, media and policy examples.

---

## Walk through the experiment

Quitting clears the test sites and archives. The **Guided tour** above the page walks through the same story interactively; the manual steps are:

1. **Reload a cached page.** In **Cache**, turn Prefetch off and open **Mars Encyclopedia** (`/docs/index`) twice. Compare the two requests in **Inspector**. The second should use zero gateway bytes.
2. **Try prefetching.** Turn Prefetch on, browse a few linked pages and cut the Earth link. Prefetched pages still open. **Live Earth Ticker** (`/nonce`) needs a round trip. Reconnect and try it in **Live**.
3. **Check the empty archive.** In **Archive**, open **News: Solar Storm** (`/docs/orbital-relay`). Expect `No copy on Mars (404)`. The three encyclopedia pages in the **Preloaded archive** were already on Mars when you started.
4. **Send a page from Earth.** Use **Send Signed Copy to Mars** on the 404 page or **Replica** > **Send Signed Copy to Mars**. Earth signs the news bulletin with Ed25519. Check the bytes sent over each link in **Replica** and **Inspector**.
5. **Read offline.** Cut the Earth link. Find the story in Archive search and open it. Look for **Signed copy from Earth** and `0 B` of browser proxy traffic. **Live Earth Ticker** should still fail.
6. **Revoke the page.** While offline, choose **Replica** > **Revoke on Earth**. The signed retraction waits at the relay; the queue badge appears on the Relay in the live path strip. Mars can still serve the story until the grant expires or the withdrawal arrives.
7. **Reconnect.** Reconnect the Earth link. Mars checks the signature and removes the content. Reload the page to see `410 Revoked`. Issuing a new signed version with **Send Signed Copy to Mars** restores access in the same session.
8. **Compare access rules.** Try **Mars Local Board** (`mars.test`), **Earth Internal Portal** (`earth-only.test`) and **View-Only Stream** (`global.test`) online and offline. A local service can keep running in isolation. Permission to reach a site (`reach`) doesn't grant permission to keep a copy (`store`). The sidebar availability badges show the expected outcome before you click.
9. **Lose a reply.** Reconnect and open **Solar Panel Checkout** (or **Actions**). Simulate a lost confirmation and submit one order. When its status reads `uncertain`, reconcile the existing ID before trying a conflicting edit. The checkout page lives on `earth.test/checkout` and uses the same idempotent action journal.

Run `.venv/bin/python lab/demo.py --test --out tmp/livecheck.json` (add `--screenshots tmp` to capture screenshots during `--test`) for the scripted 13-check sequence including live 3-process Rust carriage delivery and disconnected revocation, a second isolated profile, wrong TLS identity, privacy markers, expiry, revocation, changed 304 policy, action binding and mobile layout checks. See [authority](authority.md) for the policy rules and [specification](spec.md) for persistent formats. These controls operate on disposable synthetic fixtures. The console is unsuitable for arbitrary third-party pages.

### Lost acknowledgments

The Earth fixture records the action ID, intent and revision in a temporary SQLite database before it can drop the reply. The local journal persists separately. After a reload, **Reconcile Pending** asks Earth about each dispatched ID. Missing records, HTTP 503 and receipts for a different ID leave the outcome uncertain. The browser sends a mutation only for a queued intent that it has marked in flight. If the browser exits between marking and sending, the record may remain unresolved indefinitely. Check with the authority before creating another action. The fixture assumes a trusted console and deletes both stores when the demo exits.
