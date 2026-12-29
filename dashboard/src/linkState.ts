import type {
  ContactWindow,
  HopTrace,
  LinkDownInterval,
  PolicyRunResult,
  SimulationOutput,
} from "./types";

export interface FrameStats {
  activeLinks: number;
  downLinks: number;
  inFlight: number;
}

export type LinkStateKind = "up" | "occluded" | "outage";

export interface LinkStatus {
  state: LinkStateKind;
  contact?: ContactWindow;
  down?: LinkDownInterval;
  reason?: string;
}

export interface TimeSpan {
  start_us: number;
  end_us: number;
}

export interface LinkDowntimePartition {
  totalDownUs: number;
  outageOnlyUs: number;
  outageOverlapUs: number;
  outageOnly: TimeSpan[];
  outageOverlap: TimeSpan[];
}

export function mergeTimeSpans(spans: readonly TimeSpan[]): TimeSpan[] {
  const valid = spans
    .filter((s) => s.end_us > s.start_us)
    .map((s) => ({ start_us: s.start_us, end_us: s.end_us }))
    .sort((a, b) => a.start_us - b.start_us || a.end_us - b.end_us);
  if (valid.length === 0) return [];
  const merged: TimeSpan[] = [valid[0]!];
  for (let i = 1; i < valid.length; i++) {
    const cur = valid[i]!;
    const last = merged[merged.length - 1]!;
    if (cur.start_us <= last.end_us) {
      last.end_us = Math.max(last.end_us, cur.end_us);
    } else {
      merged.push(cur);
    }
  }
  return merged;
}

export function intersectTimeSpans(
  left: readonly TimeSpan[],
  right: readonly TimeSpan[]
): TimeSpan[] {
  const a = mergeTimeSpans(left);
  const b = mergeTimeSpans(right);
  const out: TimeSpan[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    const start = Math.max(a[i]!.start_us, b[j]!.start_us);
    const end = Math.min(a[i]!.end_us, b[j]!.end_us);
    if (end > start) out.push({ start_us: start, end_us: end });
    if (a[i]!.end_us < b[j]!.end_us) i += 1;
    else j += 1;
  }
  return out;
}

export function subtractTimeSpans(
  base: readonly TimeSpan[],
  subtract: readonly TimeSpan[]
): TimeSpan[] {
  const a = mergeTimeSpans(base);
  const b = mergeTimeSpans(subtract);
  const out: TimeSpan[] = [];
  let j = 0;
  for (const span of a) {
    let cursor = span.start_us;
    while (j < b.length && b[j]!.end_us <= span.start_us) j += 1;
    let k = j;
    while (k < b.length && b[k]!.start_us < span.end_us) {
      if (b[k]!.start_us > cursor) {
        out.push({ start_us: cursor, end_us: b[k]!.start_us });
      }
      cursor = Math.max(cursor, b[k]!.end_us);
      if (cursor >= span.end_us) break;
      k += 1;
    }
    if (cursor < span.end_us) {
      out.push({ start_us: cursor, end_us: span.end_us });
    }
  }
  return out;
}

function sumSpans(spans: readonly TimeSpan[]): number {
  return spans.reduce((total, s) => total + (s.end_us - s.start_us), 0);
}

/**
 * Partition overlapping down-interval reason layers for one directed link:
 * - `totalDownUs` uses the union of all layers (never double-counting overlaps),
 * - `outageOnly` marks scheduled outage time when the link was geometrically clear,
 * - `outageOverlap` marks scheduled outage time already blocked by horizon/occlusion.
 */
export function partitionLinkDowntime(
  downIntervals: readonly LinkDownInterval[],
  linkId: string,
  from: string
): LinkDowntimePartition {
  const matching = downIntervals.filter(
    (interval) => interval.link_id === linkId && interval.from === from && interval.end_us > interval.start_us
  );
  const outageSpans = mergeTimeSpans(matching.filter((iv) => iv.reason.startsWith("outage:")));
  const nonOutageSpans = mergeTimeSpans(matching.filter((iv) => !iv.reason.startsWith("outage:")));
  const unionAll = mergeTimeSpans(matching);
  const outageOnly = subtractTimeSpans(outageSpans, nonOutageSpans);
  const outageOverlap = intersectTimeSpans(outageSpans, nonOutageSpans);
  return {
    totalDownUs: sumSpans(unionAll),
    outageOnlyUs: sumSpans(outageOnly),
    outageOverlapUs: sumSpans(outageOverlap),
    outageOnly,
    outageOverlap,
  };
}

export function evaluateLinkStatus(sim: SimulationOutput, tUs: number): Map<string, LinkStatus> {
  // The scrubber includes the right edge of the schedule. At that edge
  // retain its final sample instead of inventing an outage on every link.
  const sample = Math.min(tUs, Math.max(0, sim.duration_us - 1));
  const statuses = new Map<string, LinkStatus>();
  for (const link of sim.scenario.links) {
    let activeContact: ContactWindow | undefined;
    for (const contact of sim.contacts) {
      if (contact.link_id === link.id && sample >= contact.start_us && sample < contact.end_us) {
        activeContact = contact;
        break;
      }
    }
    if (activeContact) {
      statuses.set(link.id, { state: "up", contact: activeContact });
      continue;
    }

    let down: LinkDownInterval | undefined;
    for (const interval of sim.down_intervals) {
      if (interval.link_id === link.id && sample >= interval.start_us && sample < interval.end_us) {
        down = interval;
        if (interval.reason.startsWith("outage:")) break;
      }
    }
    const isOutage = down?.reason.startsWith("outage:") ?? false;
    statuses.set(link.id, {
      state: isOutage ? "outage" : "occluded",
      down,
      reason: down?.reason ?? "down",
    });
  }
  return statuses;
}

/** Return interpolation fraction on [start, arrival), so a relay handoff counts once, else null. */
export function hopProgress(hop: HopTrace, tUs: number): number | null {
  if (tUs < hop.tx_start_us || tUs >= hop.arrival_us) return null;
  const span = Math.max(1, hop.arrival_us - hop.tx_start_us);
  return Math.max(0, Math.min(1, (tUs - hop.tx_start_us) / span));
}

export function interpolatePoint(
  from: [number, number, number],
  to: [number, number, number],
  fraction: number
): [number, number, number] {
  return [
    from[0] + (to[0] - from[0]) * fraction,
    from[1] + (to[1] - from[1]) * fraction,
    from[2] + (to[2] - from[2]) * fraction,
  ];
}

export function computeFrameStats(
  sim: SimulationOutput,
  policyRun: PolicyRunResult | null,
  tUs: number
): FrameStats {
  const statuses = evaluateLinkStatus(sim, tUs);
  let activeLinks = 0;
  let downLinks = 0;
  for (const link of sim.scenario.links) {
    if (statuses.get(link.id)?.state === "up") activeLinks += 1;
    else downLinks += 1;
  }
  let inFlight = 0;
  if (policyRun) {
    for (const request of policyRun.requests) {
      for (const hop of request.hops) {
        if (hopProgress(hop, tUs) !== null) inFlight += 1;
      }
    }
  }
  return { activeLinks, downLinks, inFlight };
}
