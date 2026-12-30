// Educational relationships, not measured network traces.
export const nodes = {
    browser: {
        name: "Mars browser", role: "endpoint", domain: "Mars",
        plain: "Opens pages and shows where each copy came from.",
        technical: "Firefox uses ordinary HTTP caching and optional safe-link prefetching; signed archive mode is kept separate.",
        failure: "Requests that need Earth time out when the link is down or too slow.",
        source: "lab/fixtures/console.js", symbol: "navigate",
        doc: "docs/demo.md", test: "lab/demo_suite/checks_core.py",
    },
    cache: {
        name: "HTTP cache", role: "store", domain: "Mars",
        plain: "Reuses fresh pages already downloaded by this browser.",
        technical: "Governed strictly by RFC 9111 directives and isolated to a single browser profile.",
        failure: "Stale or uncacheable pages still require a trip to Earth.",
        source: "lab/fixtures/console.js", symbol: "classifyResponse",
        doc: "docs/demo.md", test: "lab/demo_suite/checks_core.py",
    },
    gate: {
        name: "Mars gateway", role: "transit", domain: "Mars",
        plain: "Forwards encrypted browser tunnels toward Earth or local Mars sites.",
        technical: "Enforces an allowlist, paces chunks to model delay and bandwidth, and never decrypts TLS.",
        failure: "Blocked destinations or cut links fail closed without silent rerouting.",
        source: "src/gate/proxy.rs", symbol: "serve",
        doc: "docs/architecture.md", test: "lab/failover.py",
    },
    earth: {
        name: "Earth origin", role: "endpoint", domain: "Earth",
        plain: "Serves live websites and sets caching rules.",
        technical: "Authoritative HTTPS origin; responses are distinct from publisher-signed archives.",
        failure: "Unreachable during outages or across links slower than browser patience.",
        source: "lab/demo_suite/origins.py", symbol: "EarthOrigin",
        doc: "docs/demo.md", test: "lab/demo_suite/checks_core.py",
    },
    publisher: {
        name: "Publisher", role: "endpoint", domain: "Earth",
        plain: "Signs public snapshots and withdrawals for off-world copies.",
        technical: "Ed25519 signatures bind each bundle and revocation to a registered publisher key and origin scope.",
        failure: "Keys outside their origin scope or altered signatures are rejected.",
        source: "lab/demo_suite/live_archive.py", symbol: "deliver",
        doc: "docs/carriage.md", test: "lab/carriage.py",
    },
    carriage: {
        name: "Carriage", role: "transit", domain: "Earth",
        plain: "Verifies signatures and sharing rules before a snapshot leaves Earth.",
        technical: "Enforces public-only filtering, Ed25519 verification, and reach/store/forward ACLs at every hop.",
        failure: "Private, unsigned, or disallowed items are dropped before queueing.",
        source: "src/carriage/control.rs", symbol: "ctl_publish",
        doc: "docs/carriage.md", test: "lab/carriage.py",
    },
    peer: {
        name: "Peer queue", role: "store", domain: "Earth",
        plain: "Holds outgoing signed records on disk until the next hop connects.",
        technical: "Embedded peer layer inside carriage; authenticates neighbors via pinned TLS 1.3 leaf certificates.",
        failure: "Full queues, expiry, or revoked peer pins block delivery.",
        source: "src/fed/node/session.rs", symbol: "deliver_to_peer",
        doc: "docs/federation.md", test: "lab/federation.py",
    },
    relay: {
        name: "Relay", role: "transit", domain: "Relay",
        plain: "Holds authorized archives in transit and forwards them when Mars reconnects.",
        technical: "Combines pinned mTLS transport with vault signature and forwarding checks.",
        failure: "Records wait at Relay during outages until space runs out or grants expire.",
        source: "src/carriage/journal.rs", symbol: "process_inbound_items",
        doc: "docs/carriage.md", test: "lab/carriage.py",
    },
    vault: {
        name: "Mars vault", role: "store", domain: "Mars",
        plain: "Stores verified snapshots on Mars and checks permission on every read.",
        technical: "SQLite store enforcing serve ACLs, audience tags, expiry, clock uncertainty, and HTTP 410 revocations.",
        failure: "Expired, revoked, or unauthorized items are refused locally.",
        source: "src/vault/query.rs", symbol: "validate_query_item",
        doc: "docs/carriage.md", test: "lab/carriage.py",
    },
    inputs: {
        name: "Scenarios & data", role: "artifact", domain: "Inputs",
        plain: "Define orbits, links, workloads, and popularity weights.",
        technical: "JSON scenarios, Wikimedia rank weights, and wire interoperability vectors.",
        failure: "Misconfigured inputs fail validation before a run starts.",
        source: "scenarios/orbit_earth_mars.json",
        doc: "docs/orbit.md", test: "src/orbit/sim/tests/contacts.rs",
    },
    orbit: {
        name: "Route planner", role: "engine", domain: "Routing",
        plain: "Finds the earliest-arrival path across scheduled contact windows.",
        technical: "Contact Graph Routing searches time-varying contacts; policies differ on caching and waiting.",
        failure: "Messages drop when no contact sequence finishes before the deadline.",
        source: "src/orbit/sim/router.rs", symbol: "cgr_earliest_arrival",
        doc: "docs/orbit.md", test: "src/orbit/sim/tests/delivery.rs",
    },
    dashboard: {
        name: "Dashboard", role: "endpoint", domain: "Outputs",
        plain: "Visualizes live orbital simulations alongside saved experiment tables.",
        technical: "Local Python server calls the orbit binary live and reads checked-in study and trunk results.",
        failure: "Missing binaries or result files surface explicit status errors.",
        source: "dashboard/server.py", symbol: "run_orbit_simulate",
        doc: "docs/orbit.md", test: "dashboard/test_server.py",
    },
    lab: {
        name: "Python harness", role: "engine", domain: "Execution",
        plain: "Runs the Rust simulators and Firefox checks and records provenance.",
        technical: "Captures commands, input SHA-256 hashes, timings, and pass/fail checks into results/.",
        failure: "Stale inputs or failing assertions halt verification.",
        source: "lab/batch.py", symbol: "run_batch",
        doc: "docs/verification.md", test: "lab/demo_suite/checks_core.py",
    },
    study: {
        name: "Study", role: "engine", domain: "Execution",
        plain: "Compares 12 caching and replication policies across 13 synthetic scenarios.",
        technical: "Deterministic microsecond discrete-event simulator with flow, packet, and aggregate fidelities.",
        failure: "Outcomes reflect synthetic scheduled workloads, not human browsing traces.",
        source: "src/study/sim.rs", symbol: "handle_event",
        doc: "docs/analysis.md", test: "src/study/tests.rs",
    },
    trunk: {
        name: "Trunk", role: "engine", domain: "Execution",
        plain: "Measures interference when regions share one finite-rate link.",
        technical: "Compares a shared FIFO trunk against matched independent links up to 2B represented users.",
        failure: "A burst in one region can starve a quiet neighbor on the shared link.",
        source: "src/trunk/engine.rs", symbol: "process_event",
        doc: "docs/trunk.md", test: "lab/trunk.py",
    },
    replay: {
        name: "Replay", role: "engine", domain: "Execution",
        plain: "Checks whether the virtual peer model matches live mTLS peer processes.",
        technical: "Compares queue depth, item state, and rejections across six barriers.",
        failure: "Agreement at six barriers checks state parity, not RF link physics.",
        source: "src/replay/mod.rs", symbol: "cli_main",
        doc: "docs/verification.md", test: "lab/replay.py",
    },
    results: {
        name: "Recorded results", role: "store", domain: "Evidence",
        plain: "Stores checked-in JSON manifests and CSVs with input hashes.",
        technical: "Provides reproducible evidence inputs checked by lab/analyze.py --check.",
        failure: "Editing source code without re-running experiments invalidates provenance.",
        source: "results/README.md",
        doc: "docs/provenance.md", test: "lab/analyze.py",
    },
    paper: {
        name: "Technical report", role: "artifact", domain: "Outputs",
        plain: "Compiles the generated tables, figures, and caveats into a PDF.",
        technical: "LaTeX source pulls macros and PDF figures generated directly from results/.",
        failure: "Stale generated inputs cause paper/build.sh to abort before compiling.",
        source: "paper/main.tex",
        doc: "docs/verification.md", test: "lab/analyze.py",
    },
    local: {
        name: "Local site", role: "endpoint", domain: "Mars",
        plain: "Runs on Mars itself, so it stays reachable when Earth is offline.",
        technical: "Mars gateway routes mars.test directly without charging Earth-link bytes.",
        failure: "Only local outages affect Mars-hosted services.",
        source: "lab/demo_suite/origins.py", symbol: "MarsLocalOrigin",
        doc: "docs/demo.md", test: "lab/demo_suite/checks_core.py",
    },
    transit: {
        name: "Relay gateway", role: "transit", domain: "Relay",
        plain: "Relays opaque encrypted browser tunnels between Mars and Earth.",
        technical: "Validates destination allowlists and forwards CONNECT traffic without seeing plaintext.",
        failure: "When the Earth or Mars leg drops, active tunnels close without replay.",
        source: "lab/demo_suite/env.py", symbol: "_start_gateways",
        doc: "docs/demo.md", test: "lab/demo_suite/checks_core.py",
    },
    actions: {
        name: "Action log", role: "store", domain: "Mars",
        plain: "Records each intended write with a stable ID before it leaves Mars.",
        technical: "Persists Queued, InFlight, Confirmed, Uncertain, Conflict, and Rejected states in SQLite.",
        failure: "A lost reply leaves status Uncertain until Earth confirms the original ID.",
        source: "src/vault/actions.rs", symbol: "action_transition",
        doc: "docs/storage.md", test: "lab/demo_suite/checks_security.py",
    },
    orders: {
        name: "Order service", role: "endpoint", domain: "Earth",
        plain: "Commits an order once on Earth and answers read-only status lookups.",
        technical: "Binds each action ID to its payload hash in SQLite so retries never double-commit.",
        failure: "Reusing an ID with a different payload returns HTTP 409 Conflict.",
        source: "lab/demo_suite/origins.py", symbol: "_process_action_request",
        doc: "docs/demo.md", test: "lab/demo_suite/checks_security.py",
    },
    contacts: {
        name: "Contact plan", role: "store", domain: "Orbit",
        plain: "Computes when pairs of stations have clear line of sight.",
        technical: "Propagates Keplerian orbits, checks planetary occultation and elevation masks, and subtracts outages.",
        failure: "Occultation or scheduled maintenance closes the window until the next pass.",
        source: "src/orbit/contacts.rs", symbol: "build_contact_plan",
        doc: "docs/orbit.md", test: "src/orbit/sim/tests/contacts.rs",
    },
    engine: {
        name: "Event engine", role: "engine", domain: "Routing",
        plain: "Steps requests through queues, serialization, and light-time travel.",
        technical: "Runs all four policies on identical traffic and logs hop-by-hop wait, transmit, and propagation times.",
        failure: "Expired deadlines or hop limits drop undelivered messages.",
        source: "src/orbit/sim/engine.rs", symbol: "choose_next_hop",
        doc: "docs/orbit.md", test: "src/orbit/sim/tests/delivery.rs",
    },
    analysis: {
        name: "Analysis", role: "engine", domain: "Outputs",
        plain: "Computes statistics, figures, and LaTeX tables from recorded runs.",
        technical: "Verifies input hashes and renders deterministic CSVs, PDFs, and paper/generated/*.tex.",
        failure: "Any byte mismatch against summary.json fails --check.",
        source: "lab/analysis/runner.py", symbol: "render_all",
        doc: "docs/analysis.md", test: "lab/test_evidence.py",
    },
};

export const symbols = Object.fromEntries(
    Object.entries(nodes).filter(([, node]) => node.symbol).map(([id, node]) => [id, node.symbol]),
);

// Rows specify component placement. Edges carry stable names so adding a
// connection never changes the meaning of a saved walkthrough.
export const views = {
    Browsing: {
        note: "Firefox demo · Mars ↔ Relay ↔ Earth",
        rows: ["cache . . .", "browser gate transit earth", ". local . ."],
        narrow: ["cache browser", "local gate", ". transit", ". earth"],
        zones: [
            { label: "Mars", cols: [1, 2], tone: "mars" },
            { label: "Relay", cols: [3, 3], tone: "relay" },
            { label: "Earth", cols: [4, 4], tone: "earth" },
        ],
        edges: {
            lookup: ["browser", "cache", "Check saved pages"],
            hit: ["cache", "browser", "Saved response"],
            request: ["browser", "gate", "Earth request"],
            tunnel: ["gate", "transit", "Encrypted traffic"],
            forward: ["transit", "earth", "Via Earth gateway"],
            reply: ["earth", "transit", "Website response"],
            return: ["transit", "gate", "Return traffic"],
            display: ["gate", "browser", "Page contents"],
            near: ["gate", "local", "Local request"],
            board: ["local", "gate", "Local response"],
        },
    },
    Archives: {
        note: "Signed delivery · Earth → Relay → Mars",
        rows: ["vault relay peer .", "browser . carriage publisher"],
        narrow: ["publisher carriage", "relay peer", "vault browser"],
        zones: [
            { label: "Mars", cols: [1, 1], tone: "mars" },
            { label: "Relay", cols: [2, 2], tone: "relay" },
            { label: "Earth", cols: [3, 4], tone: "earth" },
        ],
        edges: {
            sign: ["publisher", "carriage", "Signed record"],
            enqueue: ["carriage", "peer", "Authorized export"],
            receive: ["peer", "relay", "Authenticated transfer"],
            store: ["relay", "vault", "Via Mars carriage"],
            read: ["vault", "browser", "Local response"],
        },
    },
    Checkout: {
        note: "Idempotent writes · Mars ↔ Earth",
        rows: ["actions browser gate orders"],
        narrow: ["actions browser", "orders gate"],
        zones: [
            { label: "Mars", cols: [1, 3], tone: "mars" },
            { label: "Earth", cols: [4, 4], tone: "earth" },
        ],
        edges: {
            record: ["browser", "actions", "Save intent"],
            send: ["browser", "gate", "Order and ID"],
            commit: ["gate", "orders", "Submit order"],
            ack: ["orders", "gate", "Receipt"],
            lookup: ["actions", "browser", "Original ID"],
            check: ["browser", "gate", "Status request"],
            query: ["gate", "orders", "Look up ID"],
            receipt: ["gate", "browser", "Order response"],
            save: ["browser", "actions", "Record confirmation"],
        },
    },
    Routing: {
        note: "Time-varying orbital simulation",
        rows: ["inputs contacts orbit", ". dashboard engine"],
        narrow: ["inputs contacts", "engine orbit", "dashboard ."],
        zones: [
            { label: "Scenario", cols: [1, 1], tone: "stage" },
            { label: "Contact plan & UI", cols: [2, 2], tone: "orbit" },
            { label: "Routing & engine", cols: [3, 3], tone: "stage" },
        ],
        edges: {
            plan: ["inputs", "contacts", "Geometry and links"],
            route: ["contacts", "orbit", "Available windows"],
            schedule: ["orbit", "engine", "Next hop"],
            trace: ["engine", "dashboard", "Request trace"],
        },
    },
    Research: {
        note: "Reproducible experiment pipeline",
        rows: [
            ". . study . analysis paper",
            "inputs lab trunk results dashboard .",
            ". . replay . . .",
        ],
        narrow: [
            "inputs lab .",
            "study trunk replay",
            ". results .",
            "dashboard analysis paper",
        ],
        zones: [
            { label: "1 · Inputs", cols: [1, 2], tone: "stage" },
            { label: "2 · Execution", cols: [3, 3], tone: "pipe" },
            { label: "3 · Recorded", cols: [4, 4], tone: "stage" },
            { label: "4 · Outputs", cols: [5, 6], tone: "pipe" },
        ],
        edges: {
            configure: ["inputs", "lab", "Workload"],
            place: ["lab", "study", "Placement runs"],
            share: ["lab", "trunk", "Link budgets"],
            validate: ["lab", "replay", "Peer checks"],
            metrics: ["study", "results", "Delivery metrics"],
            capacity: ["trunk", "results", "Shared link metrics"],
            checks: ["replay", "results", "Checkpoints"],
            summarize: ["results", "analysis", "Recorded samples"],
            publish: ["analysis", "paper", "Figures and tables"],
            tables: ["results", "dashboard", "Saved tables"],
        },
    },
};
const step = (edge, text, state = {}, blocked = false) => ({
    edge,
    text,
    state,
    blocked,
});
const tour = (view, title, ...steps) => ({ view, title, steps });
export const scenarios = [
    tour(
        "Browsing",
        "How does a page reach Mars?",
        step(
            "lookup",
            "You open a page for the first time in Cache mode. Firefox checks for a saved copy.",
            { Cache: "Miss" },
        ),
        step(
            "request",
            "With no copy available, Firefox asks the Mars gateway to open a connection to Earth.",
        ),
        step(
            "tunnel",
            "The gateway forwards encrypted traffic across the delayed link.",
            { Link: "Online" },
        ),
        step(
            "forward",
            "Relay passes the request through the Earth gateway to the website.",
        ),
        step(
            "reply",
            "The website sends the page back. Its caching rules determine whether Firefox can reuse it.",
        ),
        step("return", "The reply crosses the link back to Mars."),
        step(
            "display",
            "Firefox displays the page. In this example the website allows a local copy.",
            { Cache: "Saved", Page: "Open" },
        ),
    ),
    tour(
        "Browsing",
        "Why is the second visit faster?",
        step(
            "lookup",
            "Firefox checks the saved response and finds it is still fresh.",
            { Cache: "Fresh" },
        ),
        step(
            "hit",
            "Firefox opens the page without contacting Earth. Images may need their own requests.",
            { Page: "Local copy" },
        ),
    ),
    tour(
        "Browsing",
        "What does prefetching do?",
        step(
            "request",
            "The demo asks Firefox to load a safe public link before you click it.",
            { Trigger: "Prefetch" },
        ),
        step("tunnel", "Fetching early still costs bandwidth."),
        step("forward", "The request reaches the linked site."),
        step("reply", "The site allows the page to be cached."),
        step("return", "The page crosses the link before your click."),
        step("display", "Firefox stores the response.", { Cache: "Saved" }),
        step("lookup", "You click the link while the saved copy is fresh.", {
            Trigger: "Click",
        }),
        step(
            "hit",
            "The waiting happened earlier. Firefox can open this copy locally.",
        ),
    ),
    tour(
        "Browsing",
        "What still works during an outage?",
        step("lookup", "You try an Earth page with no usable local copy.", {
            Link: "Offline",
            Cache: "Miss",
        }),
        step("request", "The browser asks for a remote connection."),
        step(
            "tunnel",
            "The link is down. The Earth request stops here.",
            { Page: "Unavailable" },
            true,
        ),
        step(
            "near",
            "You switch to the Mars Local Board. Its server is on Mars.",
        ),
        step(
            "board",
            "The local server answers without using the broken link.",
        ),
        step(
            "display",
            "Firefox displays the board while Earth is still offline.",
            { Page: "Local board" },
        ),
    ),
    tour(
        "Archives",
        "How does a signed copy arrive?",
        step(
            "sign",
            "A publisher signs the bulletin so recipients can check its origin.",
        ),
        step(
            "enqueue",
            "Earth checks sharing permissions and queues the signed record.",
            { Queue: "Pending" },
        ),
        step(
            "receive",
            "Relay authenticates the sender and checks the record before forwarding.",
            { Queue: "At Relay" },
        ),
        step(
            "store",
            "Mars checks the publisher and local permissions before storing the copy.",
            { Queue: "Drained", Archive: "Stored" },
        ),
        step(
            "read",
            "The vault checks that the copy is still eligible and serves it locally.",
            { Page: "Open" },
        ),
    ),
    tour(
        "Archives",
        "What if Earth revokes a page offline?",
        step(
            "read",
            "Mars can still read its valid local copy after the link goes down.",
            { Link: "Offline", Archive: "Available" },
        ),
        step(
            "sign",
            "Earth signs a withdrawal. Mars has no way to know about it yet.",
        ),
        step("enqueue", "The withdrawal enters the outgoing queue."),
        step(
            "receive",
            "Relay receives the withdrawal but cannot reach Mars. It keeps the record until reconnection.",
            { Queue: "Waiting at Relay" },
        ),
        step(
            "store",
            "The link reopens. Mars verifies and applies the withdrawal.",
            { Link: "Restored", Queue: "Drained", Archive: "Revoked" },
        ),
        step(
            "read",
            "The vault returns a 410 response. The withdrawn page can no longer be opened.",
            { Page: "Denied" },
        ),
    ),
    tour(
        "Checkout",
        "Did my order go through?",
        step(
            "record",
            "The browser saves your intended purchase with a unique ID.",
            { Mars: "Pending" },
        ),
        step("send", "Firefox submits the order with that ID."),
        step("commit", "Earth records the order once.", { Earth: "Committed" }),
        step(
            "ack",
            "The acknowledgment is lost. Mars cannot tell whether the order succeeded.",
            { Mars: "Uncertain" },
            true,
        ),
        step(
            "lookup",
            "The browser retrieves the original ID instead of placing another order.",
        ),
        step("check", "It asks for the status of that exact order."),
        step("query", "Earth looks up the existing record."),
        step("ack", "This time the receipt reaches the gateway."),
        step(
            "receipt",
            "Firefox checks that the receipt matches the original action.",
        ),
        step("save", "Mars records confirmation. Only one order was placed.", {
            Mars: "Confirmed",
        }),
    ),
    tour(
        "Routing",
        "Why wait for a satellite?",
        step(
            "plan",
            "Orbital positions determine when stations can see each other. A contact is a window when a link can carry data.",
            { Contact: "Closed" },
        ),
        step(
            "route",
            "The planner compares future windows. In this example a relay will soon come into view.",
            { Contact: "Scheduled" },
        ),
        step(
            "schedule",
            "The simulator holds the message until the planned transmission can start.",
            { Message: "Waiting" },
        ),
        step(
            "trace",
            "Once the link opens, the simulation records the transfer. The dashboard separates queue time from travel time.",
            { Contact: "Open", Message: "Forwarded" },
        ),
    ),
    tour(
        "Routing",
        "Why do routing policies disagree?",
        step(
            "plan",
            "Start with the same workload and link schedule for every policy.",
        ),
        step("route", "Direct Live needs each link to be open when the message reaches it.", {
            Policy: "Direct Live",
        }),
        step("route", "Static DTN can wait for its fixed next hop.", {
            Policy: "Static DTN",
        }),
        step(
            "route",
            "Contact Routing compares arrival times across scheduled paths.",
            { Policy: "Contact Routing" },
        ),
        step(
            "schedule",
            "Cache + Contact Routing skips the network when the requested read is already local.",
            { Policy: "Cache + Contact Routing" },
        ),
        step(
            "trace",
            "Open Request timelines in the simulator to compare the same request across policies.",
        ),
    ),
    tour(
        "Research",
        "How does a result reach the paper?",
        step(
            "configure",
            "The lab chooses a workload and controls the experimental conditions.",
        ),
        step(
            "place",
            "Study runs different strategies for keeping content close to readers.",
        ),
        step(
            "metrics",
            "The lab saves results alongside information about their inputs.",
            { Evidence: "Recorded run" },
        ),
        step(
            "summarize",
            "Analysis compares like workloads and generates summary statistics.",
        ),
        step(
            "publish",
            "The paper uses the generated tables and figures. Conclusions depend on the simulated conditions.",
            { Evidence: "Simulation" },
        ),
    ),
    tour(
        "Research",
        "Where do saved comparisons come from?",
        step("configure", "Set demand for two regions."),
        step(
            "share",
            "Trunk compares separate links with a shared capacity budget.",
        ),
        step("capacity", "Save completion rates for each region."),
        step(
            "tables",
            "The dashboard reads saved results. Changing an orbit does not recompute them.",
        ),
    ),
    tour(
        "Research",
        "How is peer behavior checked?",
        step("configure", "Prepare the validation experiment."),
        step(
            "validate",
            "Replay runs a model and local peer processes through the same sequence.",
        ),
        step(
            "checks",
            "Compare six checkpoints. Agreement covers these cases only.",
            { Scope: "Six checkpoints" },
        ),
    ),
];
export function stateAt(scenario, index) {
    return Object.assign(
        {},
        ...scenario.steps.slice(0, index + 1).map((step) => step.state),
    );
}
