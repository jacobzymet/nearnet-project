import {
    nodes,
    views,
    scenarios,
    stateAt,
    symbols,
} from "./architecture-data.js";
const $ = (id) => document.getElementById(id);
const el = (tag, text) => {
    const e = document.createElement(tag);
    if (text) e.textContent = text;
    return e;
};
const svg = (tag, attrs = {}) => {
    const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [key, value] of Object.entries(attrs))
        e.setAttribute(key, value);
    return e;
};
const icons = {
    browser: "M3 6H33V29H3Z M3 13H33 M7 9.5h1m3 0h1 M11 19h14m-14 5h9",
    cache: "M4 9Q18 -1 32 9V27Q18 37 4 27Z M4 9Q18 19 32 9M4 18Q18 28 32 18",
    gate: "M5 31V5H31V31 M11 31V11H25V31 M2 21H33m-5 -5 5 5-5 5",
    earth: "M33 18A15 15 0 1 1 3 18A15 15 0 1 1 33 18M3 18H33M18 3Q4 18 18 33Q32 18 18 3M6 10Q18 15 30 10M6 26Q18 21 30 26",
    local: "M3 16L18 4L33 16M7 14V31H29V14M15 31V21H21V31",
    transit:
        "M5 9L27 31Q3 33 5 9ZM16 20L25 11M24 6Q30 6 30 12M23 2Q34 2 34 13M11 28L8 33H20",
    publisher: "M20 5H5V31H29V20M12 24L14 18L28 4L32 8L18 22ZM24 8L28 12",
    carriage:
        "M4 10L18 3L32 10V26L18 33L4 26ZM4 10L18 17L32 10M18 17V33M11 7L25 14V20",
    peer: "M4 5H32V12H4ZM4 15H32V22H4ZM4 25H22V32H4ZM8 8H10M8 18H10M8 28H10",
    vault: "M18 3L31 8V17Q31 27 18 33Q5 27 5 17V8ZM11 18L16 23L25 13",
    actions: "M11 7H5V32H31V7H25M12 3H24V10H12ZM10 17H25M10 24H19",
    orders: "M5 4H31V32L25 28L18 32L11 28L5 32ZM11 15L16 20L25 11",
    inputs: "M4 8H10M16 8H32M4 18H21M27 18H32M4 28H10M16 28H32M10 5H16V11H10ZM21 15H27V21H21ZM10 25H16V31H10Z",
    contacts: "M4 7H32V31H4ZM4 14H32M11 4V10M25 4V10M9 20H16M19 25H27",
    orbit: "M4 27H12V19H24V8H32M26 3L32 8L26 13M4 8H11M20 27H31",
    engine: "M32 18A14 14 0 1 1 4 18A14 14 0 1 1 32 18M18 9V18L25 22",
    dashboard: "M3 5H33V26H3ZM18 26V32M11 32H25M9 20L16 13L21 17L27 10",
    lab: "M12 4H24M15 4V14L5 30Q18 34 31 30L21 14V4M11 21H25",
    analysis: "M5 5V31H32M12 25V18M20 25V10M28 25V5",
    replay: "M5 13A14 14 0 1 1 6 26M5 4V13H14M15 13L24 18L15 23Z",
    paper: "M7 3H22L30 11V33H7ZM22 3V11H30M13 17H24M13 22H24M13 27H20",
};
const fallback = {
    relay: "transit",
    trunk: "gate",
    study: "analysis",
    results: "cache",
};
const compactResearch = matchMedia("(max-width:1240px)");
const narrow = matchMedia("(max-width:680px)");
const reduced = matchMedia("(prefers-reduced-motion: reduce)");
let scenario = scenarios[0],
    index = 0,
    selected = "browser",
    timer = null,
    exploring = false;
const diagram = $("diagram");
const lines = svg("svg", { id: "lines", "aria-hidden": true });
const buttons = new Map();
const current = () => scenario.steps[index];
const view = () => views[scenario.view];
const active = () => view().edges[current().edge];
function layout() {
    const isNarrow =
        narrow.matches ||
        (scenario.view === "Research" && compactResearch.matches);
    const rows = (isNarrow ? view().narrow : view().rows).map((r) =>
        r.split(" "),
    );
    const cols = rows[0].length;
    diagram.dataset.view = scenario.view;
    diagram.style.gridTemplateColumns = "repeat(" + cols + ",minmax(0,1fr))";
    diagram.style.gridTemplateRows = "repeat(" + rows.length + ",1fr)";
    const rowHeight = narrow.matches ? 116 : rows.length === 2 ? 148 : 126;
    const minH =
        rows.length === 1
            ? narrow.matches
                ? 170
                : 196
            : Math.max(narrow.matches ? 236 : 268, rows.length * rowHeight + 26);
    diagram.style.minHeight = minH + "px";
    diagram.classList.toggle("research", scenario.view === "Research");
    diagram.classList.toggle("has-zones", !isNarrow && Boolean(view().zones));
    buttons.clear();
    const frag = document.createDocumentFragment();
    if (!isNarrow && view().zones) {
        const zonesLayer = el("div");
        zonesLayer.className = "zones";
        zonesLayer.setAttribute("aria-hidden", "true");
        zonesLayer.style.gridTemplateColumns =
            "repeat(" + cols + ",minmax(0,1fr))";
        for (const z of view().zones) {
            const band = el("div");
            band.className = "zone zone-" + z.tone;
            band.style.gridColumn = z.cols[0] + " / " + (z.cols[1] + 1);
            band.append(el("span", z.label));
            zonesLayer.append(band);
        }
        frag.append(zonesLayer);
    }
    frag.append(lines);
    diagram.replaceChildren(frag);
    rows.forEach((row, y) =>
        row.forEach((id, x) => {
            if (id === ".") return;
            const node = el("button");
            node.title = "Inspect " + nodes[id].name;
            node.className = "node role-" + (nodes[id].role || "transit");
            node.dataset.node = id;
            node.style.gridArea = y + 1 + " / " + (x + 1);
            const image = svg("svg", {
                viewBox: "0 0 36 36",
                fill: "none",
                stroke: "currentColor",
                "stroke-width": 2,
                "stroke-linecap": "round",
                "stroke-linejoin": "round",
                "aria-hidden": true,
            });
            image.append(svg("path", { d: icons[id] || icons[fallback[id]] }));
            node.append(image, el("span", nodes[id].name));
            node.onclick = () => select(id);
            buttons.set(id, node);
            diagram.append(node);
        }),
    );
}
function select(id) {
    stop();
    selected = id;
    exploring = true;
    paint();
    if (matchMedia("(max-width:940px)").matches)
        $("inspector").querySelector("h2").focus();
}
function draw() {
    const rect = diagram.getBoundingClientRect();
    const point = (id) => {
        const b = buttons.get(id).getBoundingClientRect();
        return [
            b.left + b.width / 2 - rect.left,
            b.top + b.height / 2 - rect.top,
            b.width / 2,
        ];
    };
    lines.replaceChildren();
    const seen = new Set();
    // Draw each physical connection once. The selected step supplies direction.
    for (const [key, [from, to]] of Object.entries(view().edges)) {
        const pair = [from, to].sort().join("/");
        const [start, end] = active();
        const on = !exploring && key === current().edge;
        if (!exploring && !on && from === end && to === start) continue;
        if (seen.has(pair)) continue;
        seen.add(pair);
        const related = exploring && [from, to].includes(selected);
        const blocked = on && current().blocked;
        const offline =
            stateAt(scenario, index).Link === "Offline" &&
            ((from === "relay" && to === "vault") || pair === "gate/transit");
        const color =
            blocked || offline
                ? "#a82d30"
                : on
                  ? "#b13813"
                  : related
                    ? "#1959a0"
                    : "#9bacc2";
        const [x, y, r] = point(from),
            [xx, yy] = point(to);
        const angle = Math.atan2(yy - y, xx - x),
            length = Math.hypot(xx - x, yy - y);
        const vertical = Math.abs(xx - x) < 1;
        const offset = (id) =>
            buttons.get(id).querySelector("span").offsetHeight + 4;
        const a = r + 6 + (vertical && yy > y ? offset(from) : 0),
            b = length - r - 6 - (vertical && yy < y ? offset(to) : 0);
        const g = svg("g", {
            transform:
                "translate(" +
                x +
                " " +
                y +
                ") rotate(" +
                (angle * 180) / Math.PI +
                ")",
        });
        const attrs = {
            x1: a,
            x2: b,
            y1: 0,
            y2: 0,
            stroke: color,
            "stroke-width": on ? 3 : 2,
        };
        if (blocked || offline) attrs["stroke-dasharray"] = "5 5";
        g.append(svg("line", attrs));
        if (blocked || offline) {
            const mid = (a + b) / 2;
            g.append(
                svg("circle", { cx: mid, r: 9, fill: "#fff" }),
                svg("path", {
                    d: "M-4 -4L4 4M4 -4L-4 4",
                    transform: "translate(" + mid + " 0)",
                    stroke: color,
                    "stroke-width": 2,
                }),
            );
        } else {
            const arrow = (pos, rotation) =>
                g.append(
                    svg("path", {
                        d: "M0 0L-9 -5V5Z",
                        transform:
                            "translate(" + pos + " 0) rotate(" + rotation + ")",
                        fill: color,
                    }),
                );
            arrow(b, 0);
            if (
                !on &&
                Object.values(view().edges).some(
                    ([u, v]) => u === to && v === from,
                )
            )
                arrow(a, 180);
            if (on && timer !== null && !reduced.matches && b - a > 20) {
                const dot = svg("circle", {
                    cx: a,
                    cy: 0,
                    r: 4,
                    fill: color,
                    stroke: "white",
                    "stroke-width": 1.5,
                });
                g.append(dot);
                dot.animate(
                    [
                        { transform: "translateX(0)" },
                        { transform: "translateX(" + (b - a - 6) + "px)" },
                    ],
                    {
                        duration: 1450 / Number($("speed").value),
                        iterations: Infinity,
                    },
                );
            }
        }
        lines.append(g);
    }
}
function inspect() {
    const info = nodes[selected],
        root = $("inspector"),
        heading = el("h2", info.name);
    heading.tabIndex = -1;
    const roleLabel =
        info.role === "endpoint"
            ? "Endpoint"
            : info.role === "store"
              ? "Store"
              : info.role === "engine"
                ? "Engine"
                : info.role === "artifact"
                  ? "Artifact"
                  : "Transit";
    const meta = el("div", info.domain + " · " + roleLabel);
    meta.className = "inspector-meta";
    root.replaceChildren(meta, heading, el("p", info.plain));
    if ($("depth").selectedIndex > 0) {
        const risk = el("div");
        risk.className = "inspector-risk";
        risk.append(el("strong", "Failure mode"), el("p", info.failure));
        root.append(el("h3", "Mechanism"), el("p", info.technical), risk);
    }
    if ($("depth").selectedIndex === 2) {
        root.append(el("h3", "In the repository"));
        if (symbols[selected]) {
            const entry = el("p", "Entry point: ");
            entry.append(el("code", symbols[selected]));
            root.append(entry);
        }
        for (const [label, path] of [
            ["Source", info.source],
            ["Guide", info.doc],
            ["Verification", info.test],
        ]) {
            const link = el("a", label + " · " + path + " ↗");
            link.href =
                "https://github.com/jacobzymet/nearnet-project/blob/main/" + path;
            link.target = "_blank";
            link.rel = "noopener";
            root.append(link);
        }
    }
    for (const [i, title] of [
        [1, "Receives from"],
        [0, "Sends to"],
    ]) {
        const edges = Object.values(view().edges).filter(
            (edge) => edge[i] === selected,
        );
        if (!edges.length) continue;
        root.append(el("h3", title));
        for (const edge of edges) {
            const target = edge[1 - i],
                button = el("button", nodes[target].name);
            button.className = "relation";
            button.append(el("span", edge[2]));
            button.onclick = () => {
                select(target);
                root.querySelector("h2").focus();
            };
            root.append(button);
        }
    }
    const other = Object.keys(views).filter(
        (name) =>
            name !== scenario.view &&
            Object.values(views[name].edges).some(([a, b]) =>
                [a, b].includes(selected),
            ),
    );
    if (other.length) root.append(el("h3", "Also appears in"));
    for (const name of other) {
        const jump = el("button", name + " →");
        jump.className = "relation";
        jump.onclick = () => {
            const id = selected;
            load(scenarios.find((s) => s.view === name));
            select(id);
            buttons.get(id).focus();
        };
        root.append(jump);
    }
    if (!exploring && matchMedia("(min-width:941px)").matches) return;
    const back = el("button", "↖ Back to walkthrough");
    back.className = "relation";
    back.onclick = () => {
        seek(index);
        $("play").focus();
    };
    root.append(back);
}
function paint() {
    const state = stateAt(scenario, index);
    for (const [id, node] of buttons) {
        node.setAttribute("aria-pressed", String(id === selected));
        node.classList.toggle(
            "active",
            !exploring && active().slice(0, 2).includes(id),
        );
        if (id === "relay" && state.Queue === "Waiting at Relay")
            node.dataset.flag = "Queued";
        else delete node.dataset.flag;
    }
    $("key").firstElementChild.textContent = exploring
        ? "Connected to selection"
        : "Current step";
    $("key").classList.toggle("inspecting", exploring);
    const ribbon = $("orbit-ribbon");
    ribbon.hidden = scenario.view !== "Routing";
    if (scenario.view === "Routing") {
        const contact = state.Contact || "Scheduled";
        ribbon.dataset.contact = contact.toLowerCase();
        $("orbit-ribbon-state").textContent = contact;
    }
    $("counter").textContent =
        "Step " +
        (index + 1) +
        " of " +
        scenario.steps.length +
        " · " +
        active()[2];
    $("route").textContent =
        nodes[active()[0]].name +
        (current().blocked ? " × " : " → ") +
        nodes[active()[1]].name;
    $("step").textContent = current().text;
    $("status").replaceChildren();
    for (const [k, v] of Object.entries(state)) {
        const pair = el("div");
        pair.append(el("dt", k), el("dd", v));
        $("status").append(pair);
    }
    [...$("progress").children].forEach((b, i) => {
        b.classList.toggle("past", i < index);
        if (i === index) b.setAttribute("aria-current", "step");
        else b.removeAttribute("aria-current");
    });
    $("previous").disabled = index === 0;
    $("next").disabled = index === scenario.steps.length - 1;
    inspect();
    draw();
}
function stop() {
    clearInterval(timer);
    timer = null;
    $("play").classList.remove("playing");
    $("play").textContent = "Play";
}
function seek(i) {
    index = Math.min(scenario.steps.length - 1, Math.max(0, i));
    exploring = false;
    selected = current().blocked ? active()[0] : active()[1];
    // Paint while the playback timer is still active so the final step animates its packet dot,
    // then stop playback at the last step.
    paint();
    if (index === scenario.steps.length - 1) stop();
}
function start() {
    stop();
    timer = setInterval(() => seek(index + 1), 4800 / Number($("speed").value));
    $("play").classList.add("playing");
    $("play").textContent = "Pause";
    seek(index === scenario.steps.length - 1 ? 0 : index);
}
function load(s) {
    stop();
    scenario = s;
    for (const b of $("views").children)
        b.setAttribute("aria-pressed", String(b.textContent === s.view));
    $("experiment").hidden = s.view !== "Routing";
    $("view-note").textContent = view().note;
    $("scenario").value = String(scenarios.indexOf(s));
    $("progress").replaceChildren(
        ...s.steps.map((item, i) => {
            const b = el("button");
            b.title = i + 1 + ". " + item.text;
            b.setAttribute("aria-label", b.title);
            b.onclick = () => {
                stop();
                seek(i);
            };
            return b;
        }),
    );
    layout();
    seek(0);
}
for (const name of Object.keys(views)) {
    const b = el("button", name);
    b.onclick = () => load(scenarios.find((s) => s.view === name));
    $("views").append(b);
    const group = el("optgroup");
    group.label = name;
    scenarios.forEach((s, i) => {
        if (s.view === name) group.append(new Option(s.title, String(i)));
    });
    $("scenario").append(group);
}
$("scenario").onchange = () => load(scenarios[Number($("scenario").value)]);
$("depth").onchange = inspect;
$("play").onclick = () => {
    if (timer === null) start();
    else {
        stop();
        draw();
    }
};
$("speed").onchange = () => {
    if (timer !== null) start();
};
for (const [id, delta] of [
    ["previous", -1],
    ["next", 1],
    ["restart", 0],
])
    $(id).onclick = () => {
        stop();
        seek(delta ? index + delta : 0);
    };
compactResearch.onchange = narrow.onchange = () => {
    layout();
    paint();
};
reduced.onchange = draw;
load(scenarios[0]);
new ResizeObserver(draw).observe(diagram);

// The optional experiment runs independently from the illustrative player.
// Use an ID shared by all four traces, never their array position.
$("simulate").onclick = async () => {
    const button = $("simulate"),
        output = $("evidence");
    button.disabled = true;
    output.textContent = "Running the local orbit simulator…";
    try {
        const input = await fetch("/api/scenario?file=orbit_earth_mars.json");
        if (!input.ok) throw new Error();
        const response = await fetch("/api/simulate", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(await input.json()),
        });
        if (!response.ok) throw new Error();
        const { policies } = await response.json();
        const labels = {
            cache_cgr: "Cache + Contact Routing",
            cgr: "Contact Routing",
            static_dtn: "Static DTN",
            direct: "Direct Live",
        };
        const read = policies
            .find((p) => p.policy === "cache_cgr")
            .requests.find((r) => r.cache_hit && !r.is_write);
        const list = el("dl");
        for (const [id, label] of Object.entries(labels)) {
            const req = policies
                .find((p) => p.policy === id)
                .requests.find((r) => r.id === read.id);
            const ms = req.latency_us / 1000;
            const duration =
                req.latency_us === null
                    ? "Dropped"
                    : ms < 1000
                      ? ms.toFixed(1) + " ms"
                      : ms < 60000
                        ? (ms / 1000).toFixed(1) + " s"
                        : ms < 3600000
                          ? (ms / 60000).toFixed(1) + " min"
                          : (ms / 3600000).toFixed(2) + " h";
            const pair = el("div");
            pair.append(el("dt", label), el("dd", duration));
            list.append(pair);
        }
        const link = el("a", "Inspect read #" + read.id + " in Request timelines");
        link.href = "/#read-" + read.id;
        output.replaceChildren(
            el("strong", "Earth–Mars simulation · Read #" + read.id),
            list,
            el(
                "p",
                "Cache + Contact Routing reused a local copy. Each other policy had to route the request and reply across orbital contacts.",
            ),
            link,
        );
    } catch {
        output.textContent =
            "Could not compare the four traces. Check that the dashboard has a working orbit build and try again.";
    } finally {
        button.disabled = false;
    }
};
