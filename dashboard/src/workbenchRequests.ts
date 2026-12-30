import { setPlaying } from "./playback";
import { POLICY_LABELS } from "./charts";
import { $, $div, $select, closestElement, el, isTableRow, rowSelection, setCssPosition } from "./dom";
import { fmtBytes, fmtSec, getActivePolicy, state, stationLabel } from "./state";
import type { RequestTrace } from "./types";
import { formatDurationUs } from "./view2d";

const bindSelection = rowSelection("tr[data-req-id]");
const arrowBoundTables = new WeakSet<HTMLElement>();

function ensureRequestArrowNavigation(tbody: HTMLElement): void {
  if (arrowBoundTables.has(tbody)) return;
  arrowBoundTables.add(tbody);
  tbody.addEventListener("keydown", (event) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const row = closestElement(event.target, "tr[data-req-id]", isTableRow);
    if (!row) return;
    const rows = Array.from(tbody.querySelectorAll<HTMLTableRowElement>("tr[data-req-id]"));
    const index = rows.indexOf(row);
    if (index === -1 || rows.length === 0) return;
    let nextIndex = index;
    if (event.key === "ArrowDown") nextIndex = Math.min(rows.length - 1, index + 1);
    else if (event.key === "ArrowUp") nextIndex = Math.max(0, index - 1);
    else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = rows.length - 1;
    event.preventDefault();
    const target = rows[nextIndex];
    if (!target) return;
    for (const candidate of rows) candidate.tabIndex = candidate === target ? 0 : -1;
    target.focus();
  });
}


function statusBadge(request: RequestTrace): HTMLSpanElement {
  if (request.cache_hit) return el("span", { className: "nn-badge-ok", text: "Cache Hit" });
  if (request.status === "delivered") {
    return el("span", {
      className: "nn-badge-neutral",
      text: `Delivered · ${request.hops.length} hop${request.hops.length === 1 ? "" : "s"}`,
    });
  }
  return el("span", { className: "nn-badge-err", text: "Dropped" });
}

export function renderRequestList(onRender: () => void, focusRequestId?: number): void {
  const active = getActivePolicy();
  const tbody = $("requestListBody");
  ensureRequestArrowNavigation(tbody);
  bindSelection(tbody, (row) => {
    const reqId = Number(row.dataset.reqId);
    state.selectedRequestId = reqId;
    renderRequestList(onRender, reqId);
    const active = getActivePolicy();
    const found = active?.requests.find((request) => request.id === reqId);
    if (found) {
      setPlaying(false);
      state.simTimeUs = found.created_us;
      onRender();
    }
  });
  if (!active) {
    tbody.replaceChildren();
    return;
  }
  const filter = $select("reqFilterStatus").value;
  const filtered = active.requests.filter(request => matchesFilter(request, filter));

  const selected = filtered.find(request => request.id === state.selectedRequestId) ?? filtered[0];
  state.selectedRequestId = selected?.id ?? null;

  const rows: HTMLTableRowElement[] = [];
  const rowById = new Map<number, HTMLTableRowElement>();
  for (const request of filtered) {
    const isSelected = request.id === state.selectedRequestId;
    const row = el("tr", {
      className: isSelected ? "is-selected" : undefined,
      attrs: { tabindex: isSelected ? "0" : "-1" },
    });
    row.dataset.reqId = String(request.id);
    if (isSelected) row.setAttribute("aria-current", "true");
    const latency = request.latency_us !== null ? fmtSec(request.latency_us / 1e6) : "—";
    const idCell = el("td", { className: "nn-mono", text: `#${request.id}` });
    const typeCell = el("td", { className: "nn-mono", text: request.is_write ? "Write" : "Read" });
    const statusCell = el("td");
    statusCell.append(statusBadge(request));
    const latencyCell = el("td", {
      className: "nn-mono text-end",
      text: latency,
    });
    row.append(idCell, typeCell, statusCell, latencyCell);
    rows.push(row);
    rowById.set(request.id, row);
  }
  tbody.replaceChildren(...rows);

  if (focusRequestId !== undefined) {
    rowById.get(focusRequestId)?.focus();
  }

  renderRequestWaterfall(selected ?? null);
}

function matchesFilter(request: RequestTrace, filter: string): boolean {
  if (filter === "delivered") return request.status === "delivered" && !request.cache_hit;
  if (filter === "cache_hit") return request.cache_hit;
  if (filter === "dropped") return request.status !== "delivered";
  return true;
}

// Policies share a workload. Match IDs rather than completion order.
function compareRequest(request: RequestTrace): HTMLElement {
  const box = el("div", { className: "nn-request-compare" });
  box.append(el("strong", { text: "Same request under each policy" }));
  const choices = el("div", { className: "nn-request-choices" });
  for (const run of state.sim?.policies ?? []) {
    const other = run.requests.find(item => item.id === request.id);
    if (!other) continue;
    const selected = run.policy === state.activePolicyName;
    const choice = el("button", {
      attrs: { type: "button", "aria-pressed": String(selected) },
      title: "Inspect this request under this policy",
    });
    const outcome = other.latency_us === null ? "Dropped"
      : (other.cache_hit ? "Local · " : "") + fmtSec(other.latency_us / 1e6);
    choice.append(
      el("span", { text: POLICY_LABELS[run.policy] ?? run.policy }),
      el("strong", { text: outcome })
    );
    choice.addEventListener("click", () => {
      if (selected) return;
      const filter = $select("reqFilterStatus");
      if (!matchesFilter(other, filter.value)) filter.value = "all";
      const policy = $select("policySelect");
      policy.value = run.policy;
      policy.dispatchEvent(new Event("change", { bubbles: true }));
      $("requestDetailPane").querySelector<HTMLButtonElement>('[aria-pressed="true"]')?.focus({ preventScroll: true });
    });
    choices.append(choice);
  }
  box.append(choices);
  return box;
}

const dropReasons: Record<string, string> = {
  unknown_source: "The starting node was missing from this scenario.",
  unknown_destination: "The destination was missing from this scenario.",
  deadline_exceeded: "The request ran out of time.",
  response_expired_in_transit: "The reply missed its deadline in transit.",
  unconfirmed_write: "The sender received no confirmation. The change may have taken effect.",
  hop_limit: "The message reached the limit on forwarding steps.",
  partition_no_live_path: "No complete route was open when the message needed to travel.",
  no_contact_before_deadline: "This policy found no usable contact before the deadline.",
};

function calloutSegment(className: string, ...children: Array<Node | string>): HTMLDivElement {
  const box = el("div", { className: `nn-callout ${className}` });
  box.append(...children);
  return box;
}

function waterfallSegment(
  className: string,
  leftPercent: number,
  widthPercent: number
): HTMLDivElement {
  const segment = el("div", { className: `nn-wf-seg ${className}` });
  setCssPosition(segment, "--nn-left", `${leftPercent.toFixed(6)}%`);
  setCssPosition(segment, "--nn-width", `${widthPercent.toFixed(6)}%`);
  return segment;
}

function renderRequestWaterfall(request: RequestTrace | null): void {
  const pane = $div("requestDetailPane");
  if (!request) {
    const filter = $select("reqFilterStatus");
    const filtered = filter.value !== "all";
    pane.replaceChildren(el("p", { className: "text-muted mb-0",
      text: filtered ? "No requests match this filter under the selected policy." : "This workload has no requests." }));
    if (filtered) {
      const clear = el("button", { className: "btn nn-btn-ghost mt-2", text: "Show all requests", attrs:{type:"button"} });
      clear.addEventListener("click", () => {
        filter.value = "all";
        filter.dispatchEvent(new Event("change", { bubbles:true }));
        filter.focus();
      });
      pane.append(clear);
    }
    return;
  }

  const endUs =
    request.completed_us ??
    (request.hops.length > 0
      ? (request.hops[request.hops.length - 1]?.arrival_us ?? request.created_us)
      : request.created_us + 1_000_000);
  const spanUs = Math.max(1, endUs - request.created_us);

  const headerLeft = el("div");
  headerLeft.append(
    el("strong", { className: "nn-mono", text: `Request #${request.id}` }),
    el("span", {
      className: "nn-badge-neutral ms-1",
      text: request.is_write ? "Write" : "Read",
    })
  );
  if (request.cache_hit) {
    headerLeft.append(el("span", { className: "nn-badge-ok ms-1", text: "Local Cache Hit" }));
  }

  const latencyText =
    request.latency_us !== null
      ? `End-to-end: ${fmtSec(request.latency_us / 1e6)}`
      : `Dropped (${request.drop_reason ?? "unknown"})`;
  const headerRight = el("span", {
    className: `nn-mono fw-semibold ${request.latency_us !== null ? "nn-latency-ok" : "nn-latency-err"}`,
    text: latencyText,
  });
  const header = el("div", {
    className: "d-flex flex-wrap justify-content-between align-items-baseline gap-2 mb-2",
  });
  header.append(headerLeft, headerRight);

  const srcName = stationLabel(request.source);
  const dstName = stationLabel(request.destination);
  const subline = el("div", {
    className: "small nn-mono text-muted mb-3",
    text:
      `${srcName} → ${dstName} · ${request.object_key} · ` +
      `T+${formatDurationUs(request.created_us)} · ${fmtBytes(request.total_link_bytes)} on wire · ` +
      `Contact wait ${fmtSec(request.total_contact_wait_us / 1e6)} · Queue wait ${fmtSec(request.total_queue_wait_us / 1e6)}`,
  });

  const children: Array<Node> = [header, subline, compareRequest(request)];

  if (request.cache_hit) {
    const latency = request.latency_us !== null ? fmtSec(request.latency_us / 1e6) : "unknown";
    children.push(
      calloutSegment(
        "nn-callout-ok",
        "Served locally from ",
        el("strong", { text: srcName }),
        " cache in ",
        el("strong", { text: latency }),
        " with ",
        el("strong", { text: fmtBytes(request.total_link_bytes) }),
        " transmitted across orbital links. Because this policy checks the local cache first, it avoided waiting for a contact window."
      )
    );
    pane.replaceChildren(...children);
    return;
  }

  if (request.status !== "delivered") {
    const reason = request.drop_reason;
    children.push(calloutSegment("nn-callout-err",
      (reason && dropReasons[reason]) || "The request did not complete."));
  } else if (request.hops.length) {
    const policy = state.activePolicyName;
    const totalHopWait = (hop: RequestTrace["hops"][number]): number =>
      hop.contact_wait_us + hop.queue_wait_us;
    const slowest = request.hops.reduce((a, b) => totalHopWait(a) >= totalHopWait(b) ? a : b);
    const contactWait = slowest.contact_wait_us;
    const queueWait = slowest.queue_wait_us;
    const decisionNote =
      policy === "direct"
        ? "Direct Live used links that were open when the message reached each transmitter."
        : policy === "static_dtn"
          ? "Static DTN held messages in store-and-forward custody along its fixed next hop until each link opened."
          : policy === "cache_cgr" && request.is_write
            ? "Writes always require confirmation from the remote authority, so Contact Routing chose the earliest-arrival scheduled path."
            : policy === "cache_cgr"
              ? "No fresh local copy was available, so Contact Routing chose the earliest-arrival path across scheduled contacts."
              : "Contact Routing evaluated the contact plan to choose the earliest-arrival sequence of hops.";
    const waitParts: string[] = [];
    if (contactWait > 0) waitParts.push(`${fmtSec(contactWait / 1e6)} waiting for a contact window`);
    if (queueWait > 0) waitParts.push(`${fmtSec(queueWait / 1e6)} queued for a busy transmitter`);
    const waitNote = waitParts.length > 0
      ? " The longest wait was at " + stationLabel(slowest.from) + ", where the " +
        (slowest.phase === "request" ? "request" : "reply") + " spent " +
        waitParts.join(" and ") + " before transmitting to " + stationLabel(slowest.to) + "."
      : " Every hop started transmitting as soon as the message arrived.";
    children.push(el("p", { className: "small", text: decisionNote + waitNote }));
  }
  if (!request.hops.length) {
    pane.replaceChildren(...children);
    return;
  }

  for (const [idx, hop] of request.hops.entries()) {
    const cLeft = ((hop.ready_us - request.created_us) / spanUs) * 100;
    const cWidth = (hop.contact_wait_us / spanUs) * 100;
    const qLeft = ((hop.ready_us + hop.contact_wait_us - request.created_us) / spanUs) * 100;
    const qWidth = (hop.queue_wait_us / spanUs) * 100;
    const txLeft = ((hop.tx_start_us - request.created_us) / spanUs) * 100;
    const txWidth = (hop.serialization_us / spanUs) * 100;
    const propLeft = ((hop.tx_end_us - request.created_us) / spanUs) * 100;
    const propWidth = (hop.light_us / spanUs) * 100;
    const contactText = fmtSec(hop.contact_wait_us / 1e6);
    const queueText = fmtSec(hop.queue_wait_us / 1e6);
    const txText = fmtSec(hop.serialization_us / 1e6);
    const lightText = fmtSec(hop.light_us / 1e6);
    const phaseLabel = hop.phase === "request" ? "Request" : "Reply";
    const fromName = stationLabel(hop.from);
    const toName = stationLabel(hop.to);
    const rowTitle = `${phaseLabel}: ${fromName} → ${toName} via ${hop.link_id}`;
    const trackTitle = `Contact wait ${contactText} | Queue wait ${queueText} | Transmit ${txText} | Travel ${lightText}`;

    const row = el("div", { className: "nn-waterfall-row" });
    const label = el("div", { className: "nn-hop-label", title: rowTitle });
    label.append(
      el("span", {
        className: `${hop.phase === "request" ? "nn-badge-neutral" : "nn-badge-ok"} me-1`,
        text: phaseLabel,
      }),
      `${idx + 1}. ${fromName} → ${toName}`
    );

    const track = el("div", {
      className: "nn-waterfall-track",
      title: trackTitle,
      attrs: { role: "img", "aria-label": trackTitle },
    });
    if (hop.contact_wait_us > 0) {
      track.append(waterfallSegment("nn-wf-seg-contact", cLeft, cWidth));
    }
    if (hop.queue_wait_us > 0) {
      track.append(waterfallSegment("nn-wf-seg-wait", qLeft, qWidth));
    }
    track.append(
      waterfallSegment("nn-wf-seg-tx", txLeft, txWidth),
      waterfallSegment("nn-wf-seg-prop", propLeft, propWidth)
    );

    const duration = el("div", {
      className: "nn-mono text-end text-muted",
      text: fmtSec((hop.arrival_us - hop.ready_us) / 1e6),
    });
    const breakdown = el("div", {
      className: "nn-hop-detail",
      text: `Contact wait ${contactText} · Queue wait ${queueText} · Transmit ${txText} · Travel ${lightText}`,
    });
    row.append(label, duration, track, breakdown);
    children.push(row);
  }

  const legend = el("div", { className: "d-flex flex-wrap gap-3 small mt-3 text-muted" });
  const legendItems: Array<[string, string]> = [
    ["nn-swatch-contact", "Contact wait"],
    ["nn-swatch-queue", "Queue wait (busy link)"],
    ["nn-swatch-tx", "Serialization"],
    ["nn-swatch-prop", "Light-time propagation"],
  ];
  for (const [swatchClass, text] of legendItems) {
    const item = el("span");
    item.append(el("i", { className: `nn-swatch ${swatchClass}` }), text);
    legend.append(item);
  }
  children.push(legend);
  pane.replaceChildren(...children);
}
