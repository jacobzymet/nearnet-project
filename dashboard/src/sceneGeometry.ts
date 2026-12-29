import type { SimulationOutput, TrajectorySeries } from "./types";

export interface LabelCandidate {
  id: string;
  text: string;
  x: number;
  y: number;
  markerRadius: number;
  priority: number;
  isBody: boolean;
  isSelected: boolean;
  color: string;
}

export interface PlacedLabel {
  cand: LabelCandidate;
  boxX: number;
  boxY: number;
  boxW: number;
  boxH: number;
  displaced: boolean;
}

export interface ProjectedPoint {
  x: number;
  y: number;
  z: number;
  scale: number;
}

export interface CameraBasis {
  center: [number, number, number];
  maxExtent: number;
  scaleNorm: number;
  width: number;
  height: number;
  cy: number;
  sy: number;
  cp: number;
  sp: number;
}

const ORIGIN: [number, number, number] = [0, 0, 0];

export function createCameraBasis(params: {
  center: [number, number, number];
  yaw: number;
  pitch: number;
  maxExtent: number;
  scaleNorm: number;
  width: number;
  height: number;
}): CameraBasis {
  return {
    center: params.center,
    maxExtent: params.maxExtent,
    scaleNorm: params.scaleNorm,
    width: params.width,
    height: params.height,
    cy: Math.cos(params.yaw),
    sy: Math.sin(params.yaw),
    cp: Math.cos(params.pitch),
    sp: Math.sin(params.pitch),
  };
}

export function projectScenePoint(
  p: [number, number, number],
  camera: CameraBasis
): ProjectedPoint {
  const dx = p[0] - camera.center[0];
  const dy = p[1] - camera.center[1];
  const dz = p[2] - camera.center[2];
  const rx = dx * camera.cy - dy * camera.sy;
  const ry = dx * camera.sy + dy * camera.cy;
  const rz = dz;

  const tx = rx;
  const ty = -ry * camera.sp - rz * camera.cp;
  const tz = ry * camera.cp - rz * camera.sp;

  const persp = 1.0 / (1.0 + (tz / (camera.maxExtent * 3.0 + 1e-6)));
  return {
    x: camera.width * 0.5 + tx * camera.scaleNorm * persp,
    y: camera.height * 0.5 + ty * camera.scaleNorm * persp,
    z: tz,
    scale: persp,
  };
}

export function interpolatePosition(
  series: TrajectorySeries,
  sampleTimesUs: number[],
  tUs: number
): [number, number, number] {
  const n = sampleTimesUs.length;
  const firstPosition = series.positions[0];
  const lastPosition = series.positions[series.positions.length - 1];
  const firstTime = sampleTimesUs[0];
  const lastTime = sampleTimesUs[n - 1];
  if (
    n === 0 ||
    firstPosition === undefined ||
    lastPosition === undefined ||
    firstTime === undefined ||
    lastTime === undefined
  ) {
    return ORIGIN;
  }
  if (tUs <= firstTime) return firstPosition;
  if (tUs >= lastTime) return lastPosition;

  let lo = 0;
  let hi = n - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    const midTime = sampleTimesUs[mid];
    if (midTime !== undefined && midTime <= tUs) lo = mid;
    else hi = mid;
  }
  const t0 = sampleTimesUs[lo];
  const t1 = sampleTimesUs[hi];
  const p0 = series.positions[lo];
  const p1 = series.positions[hi];
  if (t0 === undefined || t1 === undefined || p0 === undefined || p1 === undefined) {
    return lastPosition;
  }
  const f = t1 > t0 ? (tUs - t0) / (t1 - t0) : 0;
  return [
    p0[0] + (p1[0] - p0[0]) * f,
    p0[1] + (p1[1] - p0[1]) * f,
    p0[2] + (p1[2] - p0[2]) * f,
  ];
}

export function computeVisualPositions(
  sim: SimulationOutput,
  tUs: number,
  logScale: boolean
): Map<string, [number, number, number]> {
  const raw = new Map<string, [number, number, number]>();
  const meta = new Map<string, TrajectorySeries>();
  for (const trajectory of sim.trajectories) {
    raw.set(trajectory.id, interpolatePosition(trajectory, sim.sample_times_us, tUs));
    meta.set(trajectory.id, trajectory);
  }

  if (!logScale) {
    return raw;
  }

  const mapped = new Map<string, [number, number, number]>();

  const resolve = (id: string, depth = 0): [number, number, number] => {
    const cached = mapped.get(id);
    if (cached) return cached;
    if (depth > 8) return [0, 0, 0];
    const trajectory = meta.get(id);
    const rawPosition = raw.get(id) ?? ORIGIN;
    const parentRaw = trajectory?.parent ? raw.get(trajectory.parent) : undefined;
    if (!trajectory || !trajectory.parent || !parentRaw) {
      const position = compressVec(rawPosition, false);
      mapped.set(id, position);
      return position;
    }
    const parentVisible = resolve(trajectory.parent, depth + 1);
    const relative: [number, number, number] = [
      rawPosition[0] - parentRaw[0],
      rawPosition[1] - parentRaw[1],
      rawPosition[2] - parentRaw[2],
    ];
    const parentIsSubordinate = Boolean(meta.get(trajectory.parent)?.parent);
    const isSubCluster = parentIsSubordinate;
    const localRelative = compressVec(
      relative,
      isSubCluster || (trajectory.entity_type === "station" && trajectory.parent !== "sun")
    );
    const scaleFactor = isSubCluster ? 0.56 : 1.0;
    const out: [number, number, number] = [
      parentVisible[0] + localRelative[0] * scaleFactor,
      parentVisible[1] + localRelative[1] * scaleFactor,
      parentVisible[2] + localRelative[2] * scaleFactor,
    ];
    mapped.set(id, out);
    return out;
  };

  for (const trajectory of sim.trajectories) {
    resolve(trajectory.id);
  }
  return mapped;
}

function boxesOverlap(
  ax: number,
  ay: number,
  aw: number,
  ah: number,
  bx: number,
  by: number,
  bw: number,
  bh: number,
  pad = 4
): boolean {
  return !(
    ax + aw + pad <= bx ||
    bx + bw + pad <= ax ||
    ay + ah + pad <= by ||
    by + bh + pad <= ay
  );
}

export function placeLabelsWithoutOverlap(
  candidates: LabelCandidate[],
  measureWidth: (text: string, isBody: boolean) => number,
  bounds: { minX: number; maxX: number; minY: number; maxY: number }
): PlacedLabel[] {
  const sorted = [...candidates].sort((a, b) => b.priority - a.priority);
  const placed: PlacedLabel[] = [];

  for (const cand of sorted) {
    const textW = measureWidth(cand.text, cand.isBody);
    const boxW = textW + 10;
    const boxH = 18;
    const r = cand.markerRadius + 6;

    if (boxW > bounds.maxX - bounds.minX || cand.x < 0 || cand.x > bounds.maxX + 12 ||
        cand.y < 0 || cand.y > bounds.maxY + 46) continue;
    const fits = (bx: number, by: number): boolean =>
      !placed.some(p => boxesOverlap(bx, by, boxW, boxH, p.boxX, p.boxY, p.boxW, p.boxH, 4)) &&
      !candidates.some(marker => {
        const radius = marker.markerRadius;
        return boxesOverlap(bx, by, boxW, boxH, marker.x - radius, marker.y - radius,
          2 * radius, 2 * radius, 2);
      });

    const offsets: Array<[number, number, boolean]> = [
      [r, -boxH * 0.5, false],
      [-r - boxW, -boxH * 0.5, false],
      [-boxW * 0.5, -r - boxH, false],
      [-boxW * 0.5, r, false],
      [r, -r - boxH * 0.75, false],
      [r, r * 0.7, false],
      [-r - boxW, -r - boxH * 0.75, false],
      [-r - boxW, r * 0.7, false],
      [r + 22, -boxH * 1.6, true],
      [r + 22, boxH * 0.85, true],
      [-r - boxW - 22, -boxH * 1.6, true],
      [-r - boxW - 22, boxH * 0.85, true],
      [-boxW * 0.5, -r - boxH - 22, true],
      [-boxW * 0.5, r + 22, true],
      [r + 44, -boxH * 0.5, true],
      [-r - boxW - 44, -boxH * 0.5, true],
    ];

    let chosen: PlacedLabel | null = null;
    for (const [ox, oy, displaced] of offsets) {
      const bx = cand.x + ox;
      const by = cand.y + oy;
      if (
        bx < bounds.minX ||
        bx + boxW > bounds.maxX ||
        by < bounds.minY ||
        by + boxH > bounds.maxY
      ) {
        continue;
      }
      if (fits(bx, by)) {
        chosen = { cand, boxX: bx, boxY: by, boxW, boxH, displaced };
        break;
      }
    }

    // Dense station clusters need a leader to a nearby clear row.
    // Omit lower-priority labels if no legible placement exists.
    if (!chosen) {
      const left = Math.max(bounds.minX, Math.min(bounds.maxX - boxW, cand.x - boxW / 2));
      for (let offset = r; offset < 125 && !chosen; offset += boxH + 5) {
        for (const by of [cand.y - offset - boxH, cand.y + offset]) {
          if (by < bounds.minY || by + boxH > bounds.maxY || !fits(left, by)) continue;
          chosen = { cand, boxX: left, boxY: by, boxW, boxH, displaced: true };
          break;
        }
      }
    }
    if (!chosen) continue;
    placed.push(chosen);
  }

  return placed;
}

export type Vec3 = [number, number, number];

export function compressVec(vector: Vec3, local: boolean): Vec3 {
  const r = Math.hypot(...vector);
  if (r < 1e-6) return [0, 0, 0];
  // Preserve separation of heliocentric orbits while expanding the planet systems.
  const scale = (local ? Math.log10(1 + r / 650) * 1.45 + .95 : (3.4 * Math.log10(1 + Math.min(r, 1e7)/2200) + 12 * Math.log10(Math.max(1, r/1e7)))) / r;
  return [vector[0]*scale, vector[1]*scale, vector[2]*scale];
}

/** Distance from the center to the nearest point on the finite link, in km. */
export function clearance(a: Vec3, b: Vec3, center: Vec3): number {
  const d = b.map((v,i) => v - a[i]!);
  const u = a.map((v,i) => v - center[i]!);
  const length2 = d.reduce((s,v) => s + v*v, 0);
  const t = length2 ? Math.max(0, Math.min(1, -d.reduce((s,v,i) => s + v*u[i]!, 0)/length2)) : 0;
  return Math.hypot(...u.map((v,i) => v + t*d[i]!));
}
