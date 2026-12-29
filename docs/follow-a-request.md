# Why can one page take a millisecond or an hour?

Imagine opening a solar storm bulletin on Mars. If a usable copy is already there, you can read it immediately. Otherwise you have to reach Earth and get a reply. A relay may have to hold your message until it can see the next station.

**Try [browsing offline](#1-where-is-the-page) in Firefox or [compare four routes](#3-where-did-the-time-go) in the dashboard.** Both run locally after [setup](../README.md#setup-and-command-reference). They answer related questions with separate experiments. An action in Firefox won't appear in the orbital simulation.

## 1. Where is the page?

Run `make demo`. Open **Mars Encyclopedia** in **Live** mode. Open **Tools → Inspector** to see who answered and how many bytes crossed the link. Close the drawer with Escape.

| Try this | What to look for | Why |
|---|---|---|
| Select **Cache**, turn off **Prefetch** and open the encyclopedia twice using the site list. | The second visit should show Browser Cache and 0 B for navigation. | Firefox reused a saved response. Refresh deliberately bypasses the cache. |
| Choose **Disconnect**, then **Live**. | The Earth page fails. Try the Mars Local Board. | A site hosted on Mars can answer even when the link to Earth is down. |
| Select **Archive** and open the encyclopedia. | Inspector identifies the preloaded archive. | The demo installed a publisher-signed copy before the first visit. |

**What does 0 B mean?** No browser proxy bytes crossed the measured link for that navigation. A previous visit or prefetch may have used the link. Images and signed deliveries have separate accounting.

<details>
<summary>Trace a browser request in the code</summary>

1. [The browser client](../lab/fixtures/console.js) chooses a URL and cache mode. Search for `classifyResponse` to see how response headers and changes in proxy counters determine the label.
2. [The demo environment](../lab/demo_suite/env.py) wires up the allowed routes. The Mars gateway sends Earth traffic to Relay and serves local destinations directly.
3. [The proxy](../src/gate/proxy.rs) uses [arrival_us](../src/lib.rs) to calculate a chunk's delay from its size, the link rate and light travel time. The demo splits the default 150 ms one-way delay across two hops.
4. [The browser tests](../lab/demo_suite/checks_core.py) compare a first load with a repeat visit and check the directions of live transmissions.

</details>

## 2. What happens when Earth withdraws a copy?

Start a fresh demo with the link online. Use **Tools → Replica** to deliver the signed bulletin. Wait for Mars to report it available. Disconnect, open Replica again and choose **Revoke on Earth**.

```text
Earth                    Relay                   Mars
signs bulletin  ───────► forwards ─────────────► verifies and stores
signs withdrawal ──────► queues it      ×        still has the bulletin
                         reconnects ───────────► applies withdrawal
```

While offline, Mars can still serve the valid copy because the withdrawal hasn't arrived. Reconnect and open the bulletin in Archive again. **410** means Mars learned that the publisher withdrew it. **404** before delivery means Mars never received that copy.

Blue arrows include encrypted connection setup and acknowledgments. An arrow alone cannot prove delivery. Check the relay queue and the verified state on Mars separately.

<details>
<summary>Trace a signed delivery in the code</summary>

- [LiveCarriageArchive](../lab/demo_suite/live_archive.py) starts three carriage processes. Follow `deliver`, `revoke` and `set_link` for the actions above.
- [CarriageLink](../lab/demo_suite/carriage_link.py) delays encrypted chunks and reports their timing without decrypting them. [HopStream](../lab/demo_suite/origins.py) distributes timing events to the browser.
- [The federation session](../src/fed/node/session.rs) exchanges frames and acknowledgments. [Vault queries](../src/vault/query.rs) check whether a stored copy can be served.
- [The signed delivery test](../lab/demo_suite/checks_security.py) checks the offline read, queued withdrawal, reconnect and final rejection. See [carriage](carriage.md) for protocol details.

</details>

## 3. Where did the time go?

Run `make dashboard` and open [the local dashboard](http://127.0.0.1:8765). In the [Earth–Mars scenario](../scenarios/orbit_earth_mars.json), choose **Cache + Contact Routing**. Open **Request timelines**, filter to **Cache Hits** and select a read. Choose **Direct Live** in the comparison. The request number stays the same. The filter returns to **All** if the outcome no longer matches.

In the default run, request **#20** produced these results. This is one simulated read, not an average or a Firefox measurement.

| Policy | Completion time | What the policy does |
|---|---:|---|
| Cache + Contact Routing | 1.0 ms | Uses a local copy if possible. |
| Direct Live | 52.2 min | Uses a route available now. |
| Contact Routing | 52.2 min | Looks ahead through scheduled contacts for an early arrival. |
| Static DTN | 10.58 h | Uses a fixed next hop and can wait for it. |

Select **Direct Live**. The two long outward legs take about 17.7 and 8.4 minutes. The reply travels those distances again. Even with zero queue wait, the round trip takes about 52 minutes. Select **Static DTN** and look for the longest wait.

Each row covers one hop. **Wait** is time before transmission starts. **Transmit** is time spent putting bytes onto the link. **Travel** is the signal's flight time. A short hop can be too small to see on an hours-long chart, so read the numbers below the bar.

<details>
<summary>Trace an orbital request in the code</summary>

1. [Workload generation](../src/orbit/sim/workload.rs) supplies the requests. [Contacts](../src/orbit/contacts.rs) describe when links can carry traffic.
2. [The event engine](../src/orbit/sim/engine.rs) handles creation, arrival and completion. Follow `choose_next_hop` into [the router](../src/orbit/sim/router.rs) and `commit_scheduled_hop` back to the recorded timings.
3. [The timeline](../dashboard/src/workbenchRequests.ts) matches the same request ID across policies. [Dashboard smoke tests](../dashboard/smoke_test.py) check that switching policies keeps the selected request.
4. Run `make dashboard-test` after changing the view. See [the orbital model](orbit.md) for equations, verification and limitations.

</details>

For the broader picture, see the [architecture](architecture.md), [glossary](glossary.md) and [recorded experiments](../results/README.md). The dashboard's saved results come from earlier runs. Editing an orbit does not regenerate them.
