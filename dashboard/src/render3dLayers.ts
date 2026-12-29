import { globe, MAX_TEXTURE_CACHE_ENTRIES } from "./globes";
import { shortStationLabel } from "./state";
import { hopProgress, interpolatePoint } from "./linkState";
import { MUTED_BODY_COLORS, PALETTE, roleColor, canvasFontSans, withAlpha } from "./palette";
import {
  placeLabelsWithoutOverlap,
  projectScenePoint,
  type CameraBasis,
  type LabelCandidate,
  type ProjectedPoint,
} from "./sceneGeometry";
import type { LinkStatus } from "./linkState";
import type { PolicyRunResult, SimulationOutput, TrajectorySeries } from "./types";

export interface SceneHit {
  id: string;
  name: string;
  entity_type: "body" | "station";
  screenX: number;
  screenY: number;
  radius: number;
  posKm: [number, number, number];
}

export interface Star {
  x: number;
  y: number;
  r: number;
  a: number;
}

export interface LinkCounts {
  activeLinks: number;
  downLinks: number;
}

export interface NodeDrawResult {
  hits: SceneHit[];
  labels: LabelCandidate[];
}

type ProjectFn = (point: [number, number, number]) => ProjectedPoint;
type PositionMap = Map<string, [number, number, number]>;

export function createStarfield(): Star[] {
  const stars: Star[] = [];
  let seed = 4207;
  const rnd = (): number => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return seed / 0xffffffff;
  };
  for (let i = 0; i < 640; i++) {
    stars.push({
      x: rnd(),
      y: rnd(),
      r: 0.28 + rnd() ** 4 * 1.04,
      a: 0.14 + rnd() * 0.4,
    });
  }
  return stars;
}

export function computeMaxExtent(positions: PositionMap, center: [number, number, number]): number {
  let maxExtent = 1e-6;
  for (const position of positions.values()) {
    const distance = Math.hypot(position[0] - center[0], position[1] - center[1], position[2] - center[2]);
    if (distance > maxExtent) maxExtent = distance;
  }
  return maxExtent;
}

export function resolveSceneCenter(positions: PositionMap, focusId: string): [number, number, number] {
  if (focusId !== "system") {
    const focused = positions.get(focusId);
    if (focused) return focused;
  }
  return [0, 0, 0];
}

export function createProjector(camera: CameraBasis): ProjectFn {
  return (point) => projectScenePoint(point, camera);
}

export function drawBackground(ctx: CanvasRenderingContext2D, w: number, h: number): void {
  const background = ctx.createRadialGradient(w * 0.5, h * 0.48, 12, w * 0.5, h * 0.5, Math.max(w, h) * 0.72);
  background.addColorStop(0, PALETTE.spaceField);
  background.addColorStop(0.65, PALETTE.spaceMid);
  background.addColorStop(1, PALETTE.spaceDeep);
  ctx.fillStyle = background;
  ctx.fillRect(0, 0, w, h);
}

export function drawStars(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  stars: Star[],
  yaw: number,
  pitch: number
): void {
  for (const star of stars) {
    ctx.fillStyle = withAlpha(PALETTE.star, star.a);
    ctx.beginPath();
    ctx.arc(
      ((((star.x + yaw / (2 * Math.PI)) % 1) + 1) % 1) * w,
      ((((star.y + pitch / Math.PI) % 1) + 1) % 1) * h,
      star.r,
      0,
      Math.PI * 2
    );
    ctx.fill();
  }
}

export function drawOrbits(
  ctx: CanvasRenderingContext2D,
  sim: SimulationOutput,
  paths: Map<string, [number, number, number][]>,
  positions: PositionMap,
  project: ProjectFn
): void {
  for (const item of sim.trajectories) {
    const path = paths.get(item.id),
      parent = positions.get(item.parent ?? "");
    if (!path || !parent) continue;
    const color =
      item.entity_type === "body" ? (MUTED_BODY_COLORS[item.id] ?? PALETTE.star) : PALETTE.trailStation;
    ctx.save();
    // Vary brightness and line weight from the far arc to the near arc.
    for (let start = 0; start < 256; start += 8) {
      ctx.beginPath();
      let depth = 1;
      for (let i = start; i <= start + 8; i++) {
        const v = path[i]!;
        const pt = project([parent[0] + v[0], parent[1] + v[1], parent[2] + v[2]]);
        depth = pt.scale;
        if (i === start) ctx.moveTo(pt.x, pt.y);
        else ctx.lineTo(pt.x, pt.y);
      }
      ctx.lineWidth = depth * 1.15;
      ctx.strokeStyle = withAlpha(color, Math.min(0.82, depth ** 3 * (item.entity_type === "body" ? 0.42 : 0.19)));
      ctx.stroke();
    }
    ctx.restore();
  }
}

export function drawLinks(
  ctx: CanvasRenderingContext2D,
  sim: SimulationOutput,
  visPos: PositionMap,
  linkStatus: Map<string, LinkStatus>,
  project: ProjectFn
): LinkCounts {
  let activeLinks = 0;
  let downLinks = 0;
  for (const link of sim.scenario.links) {
    const pa = visPos.get(link.from);
    const pb = visPos.get(link.to);
    if (!pa || !pb) continue;
    const sa = project(pa);
    const sb = project(pb);
    const status = linkStatus.get(link.id);

    ctx.save();
    if (status?.state === "up") {
      activeLinks++;
      ctx.strokeStyle = withAlpha(PALETTE.linkUp, 0.94);
      ctx.lineWidth = 1.8;
      ctx.shadowColor = PALETTE.linkUp;
      ctx.shadowBlur = 5;
    } else if (status?.state === "outage") {
      downLinks++;
      ctx.strokeStyle = withAlpha(PALETTE.linkOutage, 0.78);
      ctx.lineWidth = 1.4;
      ctx.setLineDash([5, 4]);
    } else {
      downLinks++;
      ctx.strokeStyle = withAlpha(PALETTE.linkOccluded, 0.62);
      ctx.lineWidth = 1.0;
      ctx.setLineDash([2, 5]);
    }
    ctx.beginPath();
    ctx.moveTo(sa.x, sa.y);
    ctx.lineTo(sb.x, sb.y);
    ctx.stroke();
    ctx.restore();
  }
  return { activeLinks, downLinks };
}

export function drawBundles(
  ctx: CanvasRenderingContext2D,
  policyRun: PolicyRunResult | null,
  visPos: PositionMap,
  project: ProjectFn,
  tUs: number
): number {
  let inFlight = 0;
  if (!policyRun) return inFlight;

  for (const request of policyRun.requests) {
    for (const hop of request.hops) {
      const fraction = hopProgress(hop, tUs);
      if (fraction === null) continue;
      inFlight++;
      const pa = visPos.get(hop.from);
      const pb = visPos.get(hop.to);
      if (!pa || !pb) continue;
      const point = project(interpolatePoint(pa, pb, fraction));
      ctx.save();
      const color = hop.phase === "response" ? PALETTE.bundleResponse : PALETTE.bundleRequest;
      const start = project(pa);
      const dx = point.x - start.x,
        dy = point.y - start.y;
      const length = Math.hypot(dx, dy);
      if (length > 5) {
        const f = Math.min(1, 22 / length);
        const x = point.x - f * dx,
          y = point.y - f * dy;
        const tail = ctx.createLinearGradient(x, y, point.x, point.y);
        tail.addColorStop(0, withAlpha(color, 0));
        tail.addColorStop(1, color);
        ctx.strokeStyle = tail;
        ctx.lineWidth = 3;
        ctx.beginPath();
        ctx.moveTo(x, y);
        ctx.lineTo(point.x, point.y);
        ctx.stroke();
      }
      ctx.fillStyle = color;
      ctx.strokeStyle = PALETTE.spaceInk;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.arc(point.x, point.y, 4.0, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
      ctx.restore();
    }
  }
  return inFlight;
}

export function drawNodes(
  ctx: CanvasRenderingContext2D,
  sim: SimulationOutput,
  visPos: PositionMap,
  rawPos: PositionMap,
  project: ProjectFn,
  selectedId: string | null,
  camera: CameraBasis,
  zoom: number,
  time: number
): NodeDrawResult {
  const drawItems: Array<{ trajectory: TrajectorySeries; pt: ProjectedPoint }> = [];
  for (const trajectory of sim.trajectories) {
    const visible = visPos.get(trajectory.id);
    if (!visible) continue;
    drawItems.push({ trajectory, pt: project(visible) });
  }
  // Stations are map markers. Keep them selectable even on the far side.
  drawItems.sort(
    (a, b) =>
      Number(a.trajectory.entity_type === "station") - Number(b.trajectory.entity_type === "station") ||
      b.pt.z - a.pt.z
  );

  const hits: SceneHit[] = [];
  let texturesLeft = MAX_TEXTURE_CACHE_ENTRIES;
  const labels: LabelCandidate[] = [];

  for (const { trajectory, pt } of drawItems) {
    const rawPosition = rawPos.get(trajectory.id) ?? [0, 0, 0];
    hits.push({
      id: trajectory.id,
      name: trajectory.name,
      entity_type: trajectory.entity_type,
      screenX: pt.x,
      screenY: pt.y,
      posKm: rawPosition,
      radius: trajectory.entity_type === "body" ? globeRadius(trajectory, pt, zoom) : 7,
    });

    const isSelected = selectedId === trajectory.id;
    const bodyFill = MUTED_BODY_COLORS[trajectory.id] ?? trajectory.color;

    if (trajectory.entity_type === "body") {
      const body = sim.scenario.bodies.find((b) => b.id === trajectory.id);
      if (!body) continue;
      const sun = rawPos.get("sun") ?? rawPosition;
      const radius = globeRadius(trajectory, pt, zoom);
      if (
        pt.x < -4 * radius ||
        pt.x > camera.width + 4 * radius ||
        pt.y < -4 * radius ||
        pt.y > camera.height + 4 * radius
      )
        continue;
      if (trajectory.id === "sun") drawSunHalo(ctx, pt, radius);
      if (texturesLeft > 0) {
        texturesLeft--;
        globe(
          ctx,
          pt,
          radius,
          body,
          bodyFill,
          camera,
          [sun[0] - rawPosition[0], sun[1] - rawPosition[1], sun[2] - rawPosition[2]],
          time
        );
      } else {
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, radius, 0, 2 * Math.PI);
        ctx.fillStyle = bodyFill;
        ctx.fill();
      }
      labels.push(drawBody(ctx, trajectory, pt, radius, isSelected));
    } else {
      labels.push(drawStation(ctx, trajectory, pt, isSelected));
    }
  }
  return { hits, labels };
}

export function globeRadius(body: TrajectorySeries, pt: ProjectedPoint, zoom: number): number {
  const r =
    body.id === "sun" ? 25 : !body.parent ? 57 : body.radius_km > 4000 ? 18 : body.radius_km > 2000 ? 14 : 7;
  return Math.min(140, Math.max(4, r * pt.scale * Math.pow(zoom, 0.65)));
}

function drawBody(
  ctx: CanvasRenderingContext2D,
  trajectory: TrajectorySeries,
  pt: ProjectedPoint,
  radius: number,
  isSelected: boolean
): LabelCandidate {
  const isSun = trajectory.id === "sun";
  if (isSelected) {
    ctx.strokeStyle = PALETTE.bundleRequest;
    ctx.lineWidth = 1.8;
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, radius + 4, 0, Math.PI * 2);
    ctx.stroke();
  }

  return {
    id: trajectory.id,
    text: trajectory.name,
    x: pt.x,
    y: pt.y,
    markerRadius: radius,
    priority: isSelected ? 100 : isSun ? 90 : 80,
    isBody: true,
    isSelected,
    color: PALETTE.labelLight,
  };
}

function drawSunHalo(ctx: CanvasRenderingContext2D, pt: ProjectedPoint, radius: number): void {
  const halo = ctx.createRadialGradient(pt.x, pt.y, radius * 0.5, pt.x, pt.y, radius * 3.6);
  halo.addColorStop(0, withAlpha(PALETTE.bodySun, 0.85));
  halo.addColorStop(0.32, withAlpha(PALETTE.bodySun, 0.22));
  halo.addColorStop(1, withAlpha(PALETTE.bodySun, 0));
  ctx.fillStyle = halo;
  ctx.beginPath();
  ctx.arc(pt.x, pt.y, radius * 3.6, 0, Math.PI * 2);
  ctx.fill();
}

function drawStation(
  ctx: CanvasRenderingContext2D,
  trajectory: TrajectorySeries,
  pt: ProjectedPoint,
  isSelected: boolean
): LabelCandidate {
  const size = trajectory.role === "authority" ? 5.6 : 4.8;
  ctx.save();
  ctx.translate(pt.x, pt.y);
  if (isSelected) {
    ctx.strokeStyle = PALETTE.labelLight;
    ctx.beginPath();
    ctx.arc(0, 0, 10, 0, 2 * Math.PI);
    ctx.stroke();
  }
  ctx.fillStyle = roleColor(trajectory.role);
  ctx.strokeStyle = isSelected ? PALETTE.labelLight : PALETTE.spaceInk;
  ctx.lineWidth = isSelected ? 1.8 : 1.1;
  ctx.beginPath();
  ctx.moveTo(0, -size);
  ctx.lineTo(size, 0);
  ctx.lineTo(0, size);
  ctx.lineTo(-size, 0);
  ctx.closePath();
  ctx.fill();
  ctx.stroke();
  ctx.restore();

  return {
    id: trajectory.id,
    text: isSelected ? trajectory.name : shortStationLabel(trajectory.id),
    x: pt.x,
    y: pt.y,
    markerRadius: size,
    priority: isSelected ? 95 : trajectory.role === "authority" || trajectory.role === "client" ? 65 : 50,
    isBody: false,
    isSelected,
    color: PALETTE.labelMuted,
  };
}

export function drawLabels(
  ctx: CanvasRenderingContext2D,
  labelCandidates: LabelCandidate[],
  w: number,
  h: number,
  labelsOn: boolean
): void {
  const bodyFont = canvasFontSans(650, 13);
  const stationFont = canvasFontSans(500, 12);
  const placedLabels = placeLabelsWithoutOverlap(
    labelsOn ? labelCandidates : labelCandidates.filter((c) => c.isSelected),
    (text, isBody) => {
      ctx.font = isBody ? bodyFont : stationFont;
      return ctx.measureText(text).width;
    },
    { minX: 12, maxX: w - 12, minY: 12, maxY: h - 12 }
  );

  for (const placed of placedLabels) {
    const { cand, boxX, boxY, boxW, boxH, displaced } = placed;
    if (displaced) {
      const anchorX = Math.max(boxX, Math.min(boxX + boxW, cand.x));
      const anchorY = Math.max(boxY, Math.min(boxY + boxH, cand.y));
      ctx.strokeStyle = withAlpha(PALETTE.star, 0.28);
      ctx.lineWidth = 0.9;
      ctx.beginPath();
      ctx.moveTo(cand.x, cand.y);
      ctx.lineTo(anchorX, anchorY);
      ctx.stroke();
    }

    ctx.fillStyle = cand.isSelected ? withAlpha(PALETTE.rust, 0.85) : withAlpha(PALETTE.labelPill, 0.72);
    ctx.beginPath();
    ctx.roundRect(boxX, boxY, boxW, boxH, 3);
    ctx.fill();

    ctx.font = cand.isBody ? bodyFont : stationFont;
    ctx.fillStyle = cand.isSelected ? PALETTE.surface : cand.color;
    ctx.fillText(cand.text, boxX + 5, boxY + 12.5);
  }
}

// Unit vectors in camera space provide a fixed orientation reference during pans.
export function drawAxes(ctx: CanvasRenderingContext2D, basis: CameraBasis): void {
  const { cy, sy, cp, sp } = basis;
  const axes = [
    { x: cy, y: -sy * sp, z: sy * cp, label: "X", color: "#ffab90" },
    { x: -sy, y: -cy * sp, z: cy * cp, label: "Y", color: "#73d6ac" },
    { x: 0, y: -cp, z: -sp, label: "Z", color: "#86caff" },
  ];
  ctx.save();
  ctx.translate(48, basis.height - 48);
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.font = canvasFontSans(600, 10);
  for (const a of axes.sort((a, b) => b.z - a.z)) {
    ctx.globalAlpha = a.z > 0 ? 0.66 : 1;
    ctx.strokeStyle = ctx.fillStyle = a.color;
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(26 * a.x, 26 * a.y);
    ctx.stroke();
    ctx.fillText(a.label, 35 * a.x, 35 * a.y);
  }
  ctx.restore();
}
