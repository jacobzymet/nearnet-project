import { setPlaying } from "./playback";
import { $, $select, $div, closestElement, el, isDiv } from "./dom";
import { humanizeStationIds, state } from "./state";
import type { PolicyRunResult, SimEvent } from "./types";
import { formatDurationUs } from "./view2d";
import { renderRequestList } from "./workbenchRequests";

interface EventStreamState {
  events: SimEvent[] | null;
  renderedStart: number;
  renderedEnd: number;
  rows: HTMLDivElement[];
  rowByEvent: WeakMap<SimEvent, HTMLDivElement>;
  activeIndex: number;
  pinnedSeq: number | null;
  pinnedTimeUs: number | null;
  onRender: () => void;
}

const streamStates = new WeakMap<HTMLElement, EventStreamState>();
const listenerHosts = new WeakSet<HTMLElement>();
const orderedEvents = new WeakMap<SimEvent[], SimEvent[]>();

// Custody reservations may record future transmissions before the next
// request is created. Preserve the simulator sequence for simultaneous events.
export function chronologicalEvents(events: SimEvent[]): SimEvent[] {
  let ordered = orderedEvents.get(events);
  if (!ordered) {
    ordered = [...events].sort((a, b) => a.time_us - b.time_us || a.seq - b.seq);
    orderedEvents.set(events, ordered);
  }
  return ordered;
}

export function selectActiveEventIndex(
  events: readonly SimEvent[],
  simTimeUs: number,
  pinnedSeq: number | null
): number {
  if (pinnedSeq !== null) {
    const pinnedIndex = events.findIndex((event) => event.seq === pinnedSeq);
    if (pinnedIndex !== -1) return pinnedIndex;
  }
  let low = 0;
  let high = events.length;
  while (low < high) {
    const mid = (low + high) >>> 1;
    const event = events[mid];
    if (event && event.time_us <= simTimeUs) low = mid + 1;
    else high = mid;
  }
  return low - 1;
}

function eventBadgeClass(kind: string): string {
  if (kind === "cache_hit" || kind === "request_completed") return "nn-badge-ok";
  if (kind === "request_dropped") return "nn-badge-err";
  if (kind === "custody_tx_start") return "nn-badge-warn";
  return "nn-badge-neutral";
}

const EVENT_KIND_LABELS: Record<string, string> = {
  request_created: "Created",
  cache_hit: "Cache hit",
  custody_tx_start: "Sent hop",
  hop_tx_start: "Sent hop",
  request_completed: "Delivered",
  request_dropped: "Dropped",
};

function eventKindLabel(kind: string): string {
  return EVENT_KIND_LABELS[kind] ?? kind.replace(/_/g, " ");
}

function buildEventRow(event: SimEvent): HTMLDivElement {
  const row = el("div", {
    className: "nn-event-row",
    attrs: { role: "button", tabindex: "0" },
  });
  row.dataset.evTime = String(event.time_us);
  row.dataset.evReq = String(event.req_id);
  row.dataset.evSeq = String(event.seq);
  const kindBadge = el("span", {
    className: eventBadgeClass(event.kind),
    text: eventKindLabel(event.kind),
  });
  kindBadge.title = event.kind;
  row.append(
    el("span", { className: "text-muted", text: `T+${formatDurationUs(event.time_us)}` }),
    kindBadge,
    el("strong", { text: `#${event.req_id}` }),
    el("span", { className: "text-muted", text: humanizeStationIds(event.detail) })
  );
  return row;
}

function ensureStreamListeners(
  host: HTMLElement,
  getState: () => EventStreamState | undefined
): void {
  if (listenerHosts.has(host)) return;
  listenerHosts.add(host);

  const jump = (row: HTMLDivElement): void => {
    const streamState = getState();
    if (!streamState) return;
    setPlaying(false);
    $select("reqFilterStatus").value = "all";
    const targetTime = Math.min(state.sim?.duration_us ?? 0, Number(row.dataset.evTime ?? "0"));
    state.simTimeUs = targetTime;
    const rawSeq = row.dataset.evSeq;
    const parsedSeq = rawSeq !== undefined ? Number(rawSeq) : Number.NaN;
    streamState.pinnedSeq = Number.isFinite(parsedSeq) ? parsedSeq : null;
    streamState.pinnedTimeUs = streamState.pinnedSeq !== null ? targetTime : null;
    state.selectedRequestId = Number(row.dataset.evReq ?? "1");
    renderRequestList(streamState.onRender);
    streamState.onRender();
  };

  host.addEventListener("click", (event) => {
    const row = closestElement(event.target, ".nn-event-row", isDiv);
    if (row) jump(row);
  });
  host.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    const row = closestElement(event.target, ".nn-event-row", isDiv);
    if (!row) return;
    event.preventDefault();
    jump(row);
  });
}

export function renderEventStream(active: PolicyRunResult | null, onRender: () => void): void {
  const host = $div("eventStreamHost");
  const badge = $("eventCountBadge");

  let streamState = streamStates.get(host);
  if (!streamState) {
    streamState = {
      events: null,
      renderedStart: -1,
      renderedEnd: -1,
      rows: [],
      rowByEvent: new WeakMap<SimEvent, HTMLDivElement>(),
      activeIndex: -2,
      pinnedSeq: null,
      pinnedTimeUs: null,
      onRender,
    };
    streamStates.set(host, streamState);
  }
  streamState.onRender = onRender;
  ensureStreamListeners(host, () => streamStates.get(host));

  if (!active) {
    badge.textContent = "0";
    if (streamState.events !== null) {
      host.replaceChildren();
      streamState.events = null;
      streamState.rows = [];
      streamState.renderedStart = -1;
      streamState.renderedEnd = -1;
      streamState.activeIndex = -2;
      streamState.pinnedSeq = null;
      streamState.pinnedTimeUs = null;
    }
    return;
  }

  const events = chronologicalEvents(active.events);
  badge.textContent = String(events.length);
  if (events.length === 0) {
    host.replaceChildren();
    streamState.events = events;
    streamState.rows = [];
    streamState.renderedStart = 0;
    streamState.renderedEnd = 0;
    streamState.activeIndex = -2;
    streamState.pinnedSeq = null;
    streamState.pinnedTimeUs = null;
    return;
  }

  if (
    streamState.pinnedSeq !== null &&
    (state.playing ||
      streamState.pinnedTimeUs !== state.simTimeUs ||
      (streamState.events !== null && streamState.events !== events))
  ) {
    streamState.pinnedSeq = null;
    streamState.pinnedTimeUs = null;
  }

  const currentIndex = selectActiveEventIndex(events, state.simTimeUs, streamState.pinnedSeq);
  const start = Math.max(0, currentIndex - 16);
  const end = Math.min(events.length, start + 48);

  const sliceChanged =
    streamState.events !== events ||
    streamState.renderedStart !== start ||
    streamState.renderedEnd !== end;
  if (sliceChanged) {
    const rows: HTMLDivElement[] = [];
    for (let index = start; index < end; index++) {
      const event = events[index];
      if (!event) continue;
      let row = streamState.rowByEvent.get(event);
      if (!row) {
        row = buildEventRow(event);
        streamState.rowByEvent.set(event, row);
      }
      rows.push(row);
    }
    host.replaceChildren(...rows);
    streamState.events = events;
    streamState.renderedStart = start;
    streamState.renderedEnd = end;
    streamState.rows = rows;
    streamState.activeIndex = -2;
  }

  if (streamState.activeIndex === currentIndex) return;
  streamState.activeIndex = currentIndex;
  for (let offset = 0; offset < streamState.rows.length; offset++) {
    const row = streamState.rows[offset];
    if (!row) continue;
    const index = start + offset;
    const isActive = index === currentIndex;
    row.classList.toggle("is-active", isActive);
    if (isActive) {
      row.setAttribute("aria-current", "true");
      if (host.clientHeight > 0 && !host.contains(document.activeElement)) {
        const top = row.getBoundingClientRect().top - host.getBoundingClientRect().top;
        if (top < 0 || top + row.offsetHeight > host.clientHeight) {
          host.scrollTop += top - host.clientHeight / 2;
        }
      }
    } else row.removeAttribute("aria-current");
  }
}
