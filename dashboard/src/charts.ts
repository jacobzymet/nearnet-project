import { beginCanvasFrame } from "./canvas";
import { PALETTE, canvasFontMono, canvasFontSans, policyColor, withAlpha } from "./palette";
import type { CdfPoint, PolicyRunResult, RequestTrace, SimulationOutput } from "./types";

export const POLICY_LABELS: Record<string, string> = {
  direct: "Direct Live",
  static_dtn: "Static DTN",
  cgr: "Contact Routing",
  cache_cgr: "Cache + Contact Routing",
};

export const MIN_LATENCY_S = 0.001;
export const MAX_LATENCY_S = 86_400;

export function clampedFraction(value: number): number {
  return Math.max(0, Math.min(1, value));
}

export function logLatencyFraction(seconds: number): number {
  const clamped = Math.max(MIN_LATENCY_S, Math.min(MAX_LATENCY_S, seconds));
  const minLog = Math.log10(MIN_LATENCY_S);
  const maxLog = Math.log10(MAX_LATENCY_S);
  return (Math.log10(clamped) - minLog) / (maxLog - minLog);
}

export function logLatencyX(seconds: number, left: number, width: number): number {
  return left + logLatencyFraction(seconds) * width;
}

export function buildEmpiricalCdf(
  requests: readonly RequestTrace[],
  totalRequests: number
): CdfPoint[] {
  const denom = Math.max(1, totalRequests || requests.length);
  const latencies: number[] = [];
  for (const request of requests) {
    if (request.latency_us !== null && Number.isFinite(request.latency_us)) {
      latencies.push(request.latency_us / 1e6);
    }
  }
  latencies.sort((a, b) => a - b);

  const points: CdfPoint[] = [];
  let countAtOrBelowMin = 0;
  while (
    countAtOrBelowMin < latencies.length &&
    (latencies[countAtOrBelowMin] ?? Infinity) <= MIN_LATENCY_S
  ) {
    countAtOrBelowMin += 1;
  }
  points.push({ latency_s: MIN_LATENCY_S, fraction: countAtOrBelowMin / denom });

  let index = countAtOrBelowMin;
  while (index < latencies.length) {
    const latency = latencies[index] ?? MAX_LATENCY_S;
    while (index + 1 < latencies.length && latencies[index + 1] === latency) {
      index += 1;
    }
    points.push({ latency_s: latency, fraction: (index + 1) / denom });
    index += 1;
  }

  const last = points[points.length - 1];
  if (!last || last.latency_s < MAX_LATENCY_S) {
    points.push({ latency_s: MAX_LATENCY_S, fraction: latencies.length / denom });
  }
  return points;
}

export function cdfSeriesForPolicy(policy: PolicyRunResult): CdfPoint[] {
  if (policy.requests.length > 0 || policy.summary.cdf.length === 0) {
    return buildEmpiricalCdf(policy.requests, policy.summary.total_requests);
  }
  return policy.summary.cdf;
}

export function buildCdfStepPoints(
  cdf: CdfPoint[],
  xForSec: (seconds: number) => number,
  yForFrac: (fraction: number) => number
): Array<[number, number]> {
  const points: Array<[number, number]> = [];
  let previousY = yForFrac(0);
  cdf.forEach((point, index) => {
    const x = xForSec(point.latency_s);
    const y = yForFrac(point.fraction);
    if (index === 0) {
      points.push([x, y]);
    } else {
      points.push([x, previousY], [x, y]);
    }
    previousY = y;
  });
  return points;
}

export function renderCdfChart(
  canvas: HTMLCanvasElement,
  policies: PolicyRunResult[],
  activePolicyName: string
): void {
  const frame = beginCanvasFrame(canvas, 280, 220);
  if (!frame) return;
  const { ctx, width: w, height: h } = frame;

  try {
    ctx.fillStyle = PALETTE.surface;
    ctx.fillRect(0, 0, w, h);

    const padL = 44;
    const padR = 16;
    ctx.font = canvasFontSans(600, 12);
    let testX = 12;
    let legendRows = 1;
    for (const policy of policies) {
      const label = POLICY_LABELS[policy.policy] ?? policy.policy;
      const itemW = ctx.measureText(label).width + 24;
      if (testX + itemW > w - padR) {
        testX = 12;
        legendRows += 1;
      }
      testX += itemW + 6;
    }
    const padT = legendRows > 1 ? 52 : 34;
    const padB = 34;
    const plotW = w - padL - padR;
    const plotH = h - padT - padB;

    const xForSec = (seconds: number): number => logLatencyX(seconds, padL, plotW);
    const yForFrac = (fraction: number): number =>
      padT + (1 - clampedFraction(fraction)) * plotH;

    ctx.font = canvasFontMono(400, 10.5);
    for (const pct of [0, 0.25, 0.5, 0.75, 1.0]) {
      const y = yForFrac(pct);
      ctx.strokeStyle = pct === 0 ? PALETTE.ruleStrong : PALETTE.ruleFaint;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(padL, y);
      ctx.lineTo(w - padR, y);
      ctx.stroke();

      ctx.fillStyle = PALETTE.inkMuted;
      ctx.textAlign = "right";
      ctx.fillText(`${Math.round(pct * 100)}%`, padL - 7, y + 3.5);
    }

    const refs: Array<{ seconds: number; label: string; highlight: boolean }> = [
      { seconds: 0.001, label: "1ms", highlight: false },
      { seconds: 0.1, label: "0.1s", highlight: false },
      { seconds: 1, label: "1s", highlight: true },
      { seconds: 60, label: "60s", highlight: true },
      { seconds: 3600, label: "1h", highlight: true },
      { seconds: 86_400, label: "24h", highlight: false },
    ];

    ctx.textAlign = "center";
    for (const ref of refs) {
      const x = xForSec(ref.seconds);
      ctx.save();
      ctx.strokeStyle = ref.highlight
        ? withAlpha(PALETTE.rust, 0.36)
        : PALETTE.ruleHairline;
      ctx.lineWidth = 1;
      if (ref.highlight) ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(x, padT);
      ctx.lineTo(x, padT + plotH);
      ctx.stroke();
      ctx.restore();

      ctx.fillStyle = ref.highlight ? PALETTE.rustDark : PALETTE.inkDim;
      ctx.fillText(ref.label, x, padT + plotH + 16);
    }

    ctx.fillStyle = PALETTE.inkSubtle;
    ctx.font = canvasFontSans(400, 10);
    ctx.textAlign = "center";
    ctx.fillText("End-to-end completion latency (log scale)", padL + plotW * 0.5, h - 4);

    ctx.strokeStyle = PALETTE.ruleSpine;
    ctx.lineWidth = 1.1;
    ctx.beginPath();
    ctx.moveTo(padL, padT);
    ctx.lineTo(padL, padT + plotH);
    ctx.lineTo(padL + plotW, padT + plotH);
    ctx.stroke();

    const ordered = [...policies].sort((a, b) =>
      a.policy === activePolicyName ? 1 : b.policy === activePolicyName ? -1 : 0
    );

    for (const policy of ordered) {
      const color = policyColor(policy.policy);
      const isActive = policy.policy === activePolicyName;
      ctx.save();
      ctx.strokeStyle = color;
      ctx.lineWidth = isActive ? 2.6 : 1.7;
      ctx.globalAlpha = isActive ? 1.0 : 0.78;
      ctx.beginPath();
      const points = buildCdfStepPoints(cdfSeriesForPolicy(policy), xForSec, yForFrac);
      points.forEach(([x, y], index) => {
        if (index === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.stroke();
      ctx.restore();
    }

    let lx = 12;
    let ly = 14;
    ctx.textAlign = "left";
    ctx.font = canvasFontSans(600, 12);
    for (const policy of policies) {
      const color = policyColor(policy.policy);
      const label = POLICY_LABELS[policy.policy] ?? policy.policy;
      const itemW = ctx.measureText(label).width + 24;
      if (lx + itemW > w - padR) { lx = 12; ly += 19; }
      ctx.strokeStyle = color;
      ctx.lineWidth = policy.policy === activePolicyName ? 3 : 2;
      ctx.beginPath();
      ctx.moveTo(lx, ly);
      ctx.lineTo(lx + 11, ly);
      ctx.stroke();

      ctx.fillStyle = policy.policy === activePolicyName ? PALETTE.ink : PALETTE.inkMuted;
      ctx.fillText(label, lx + 15, ly + 4);
      lx += itemW + 6;
    }
  } finally {
    ctx.restore();
  }
}

export function renderQueueChart(
  canvas: HTMLCanvasElement,
  sim: SimulationOutput,
  activePolicy: PolicyRunResult | null,
  tUs: number
): void {
  const frame = beginCanvasFrame(canvas, 260, 105);
  if (!frame) return;
  const { ctx, width: w, height: h } = frame;

  try {
    ctx.fillStyle = PALETTE.surface;
    ctx.fillRect(0, 0, w, h);

    const padL = 56;
    const padR = 12;
    const padT = 12;
    const padB = 22;
    const plotW = w - padL - padR;
    const plotH = h - padT - padB;

    const samples = activePolicy?.queue_samples ?? [];
    const duration = Math.max(1, sim.duration_us);
    const maxBacklogS = Math.max(1, ...samples.map((sample) => sample.backlog_us / 1e6));

    ctx.strokeStyle = PALETTE.ruleFaint;
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(padL, padT + plotH * 0.5);
    ctx.lineTo(padL + plotW, padT + plotH * 0.5);
    ctx.stroke();

    ctx.strokeStyle = PALETTE.ruleSpine;
    ctx.beginPath();
    ctx.moveTo(padL, padT);
    ctx.lineTo(padL, padT + plotH);
    ctx.lineTo(padL + plotW, padT + plotH);
    ctx.stroke();

    ctx.fillStyle = PALETTE.inkMuted;
    ctx.font = canvasFontMono(400, 10);
    ctx.textAlign = "right";
    ctx.fillText(`${maxBacklogS.toFixed(0)}s`, padL - 6, padT + 8);
    ctx.fillText("0s", padL - 6, padT + plotH + 2);

    ctx.textAlign = "left";
    ctx.fillText("0h", padL, h - 6);
    ctx.textAlign = "right";
    ctx.fillText(
      `${Number((sim.duration_us / 3_600_000_000).toFixed(2))}h`,
      padL + plotW,
      h - 6
    );

    ctx.fillStyle = policyColor(activePolicy?.policy ?? "cgr");
    ctx.globalAlpha = 0.72;
    for (const sample of samples) {
      const x = padL + (sample.time_us / duration) * plotW;
      const barHeight = (sample.backlog_us / 1e6 / maxBacklogS) * plotH;
      ctx.fillRect(x, padT + plotH - barHeight, 3, barHeight);
    }
    ctx.globalAlpha = 1.0;

    const cursorX = padL + clampedFraction(tUs / duration) * plotW;
    ctx.strokeStyle = PALETTE.rust;
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.moveTo(cursorX, padT);
    ctx.lineTo(cursorX, padT + plotH);
    ctx.stroke();
  } finally {
    ctx.restore();
  }
}
