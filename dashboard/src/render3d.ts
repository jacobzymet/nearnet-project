import { solarSection } from "./solar";
import { CameraController } from "./camera";
import { beginCanvasFrame } from "./canvas";
import { evaluateLinkStatus } from "./linkState";
import { computeVisualPositions, createCameraBasis } from "./sceneGeometry";
import {
  computeMaxExtent,
  createProjector,
  createStarfield,
  drawBackground,
  drawAxes,
  drawBundles,
  globeRadius,
  drawLabels,
  drawLinks,
  drawNodes,
  drawStars,
  drawOrbits,
  resolveSceneCenter,
  type SceneHit,
  type Star,
} from "./render3dLayers";
import { TrajectoryTrailCache } from "./trails";
import type { PolicyRunResult, SimulationOutput } from "./types";

export type { SceneHit } from "./render3dLayers";

interface RenderStats {
  activeLinks: number;
  downLinks: number;
  inFlight: number;
}

/**
 * Canvas orchestrator for the interactive 3D orbital viewport.
 *
 * Camera/pointer state lives in `CameraController`, trail samples in
 * `TrajectoryTrailCache`, and stateless drawing layers in `render3dLayers`.
 */
export class OrbitalRenderer3D {
  private readonly canvas: HTMLCanvasElement;
  private readonly camera: CameraController;
  private readonly onSelect?: (hit: SceneHit | null) => void;
  private readonly trailCache = new TrajectoryTrailCache();
  private readonly stars: Star[] = createStarfield();
  labelsOn = true;
  orbitsOn = true;
  private hits: SceneHit[] = [];
  private selectedId: string | null = null;

  constructor(canvas: HTMLCanvasElement, onChange: () => void, onSelect?: (hit: SceneHit | null) => void) {
    this.canvas = canvas;
    canvas.addEventListener("dblclick", () => {
      if (!this.selectedId) return;
      const select = document.getElementById("focusSelect") as HTMLSelectElement;
      select.value = this.selectedId;
      this.setFocus(this.selectedId);
      onChange();
    });
    if (!canvas.getContext("2d")) throw new Error("2D canvas context unavailable");
    this.onSelect = onSelect;
    this.camera = new CameraController(canvas, {
      onChange,
      onSelect: (event) => {
        this.handlePointerSelect(event);
        onChange();
      },
    });
  }

  private handlePointerSelect(event: PointerEvent): void {
    const rect = this.canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const cx = ((event.clientX - rect.left) * Math.max(300, Math.floor(rect.width))) / rect.width;
    const cy = ((event.clientY - rect.top) * Math.max(240, Math.floor(rect.height))) / rect.height;
    let best: SceneHit | null = null;
    let bestDistance = 14;
    for (const hit of this.hits) {
      const distance = Math.hypot(hit.screenX - cx, hit.screenY - cy);
      if (
        distance <= hit.radius ||
        (!best && distance < bestDistance) ||
        (best && bestDistance > best.radius && distance < bestDistance)
      ) {
        bestDistance = distance;
        best = hit;
      }
    }
    this.selectedId = best ? best.id : null;
    this.onSelect?.(best);
  }

  setFocus(id: string): void {
    this.camera.setFocus(id);
    this.selectedId = id === "system" ? null : id;
    if (!this.selectedId) this.onSelect?.(null);
  }

  overhead(): void {
    this.camera.pitch = Math.PI / 2;
    this.camera.yaw = 0;
    this.camera.panX = this.camera.panY = 0;
  }

  toggleScaleMode(): boolean {
    const isLog = this.camera.toggleScaleMode();
    this.trailCache.invalidate();
    return isLog;
  }

  adjustZoom(factor: number): void {
    this.camera.adjustZoom(factor);
  }

  resetCamera(): void {
    this.camera.reset();
    this.selectedId = null;
    this.onSelect?.(null);
  }

  render(sim: SimulationOutput, policyRun: PolicyRunResult | null, tUs: number): RenderStats {
    const frame = beginCanvasFrame(this.canvas, 300, 240);
    if (!frame) return { activeLinks: 0, downLinks: 0, inFlight: 0 };
    const { ctx, width: w, height: h } = frame;

    try {
      const trails = this.trailCache.get(sim, this.camera.logScale);
      drawBackground(ctx, w, h);
      drawStars(ctx, w, h, this.stars, this.camera.yaw, this.camera.pitch);

      const visPos = computeVisualPositions(sim, tUs, this.camera.logScale);
      const rawPos = computeVisualPositions(sim, tUs, false);
      solarSection(sim, rawPos);
      const center = resolveSceneCenter(visPos, this.camera.focusId);
      const reference = this.trailCache.reference;
      const origin = resolveSceneCenter(reference, this.camera.focusId);
      const maxExtent = computeMaxExtent(reference, origin);
      // A fixed camera must not zoom in and out as a satellite crosses the frame.
      const scaleNorm =
        Math.min(w * 0.4, (h / 2 - 30) / Math.max(0.67, Math.abs(Math.sin(this.camera.pitch)) * 1.2)) / maxExtent;
      const cameraBasis = createCameraBasis({
        center,
        yaw: this.camera.yaw,
        pitch: this.camera.pitch,
        maxExtent,
        scaleNorm,
        width: w,
        height: h,
      });
      const unscaled = createProjector({ ...cameraBasis, center: origin });
      let left = 0,
        right = 0,
        top = 0,
        bottom = 0;
      for (const position of reference.values()) {
        const p = unscaled(position);
        left = Math.min(left, p.x - w / 2);
        right = Math.max(right, p.x - w / 2);
        top = Math.min(top, p.y - h / 2);
        bottom = Math.max(bottom, p.y - h / 2);
      }
      // Center the projected orbit envelope. A tracked object stays at the
      // optical center even as it moves around its parent.
      const system = this.camera.focusId === "system";
      const fit = system
        ? Math.min(1.3, (w - 80) / Math.max(1, right - left), (h - 50) / Math.max(1, bottom - top))
        : 1;
      const magnification = fit * this.camera.zoom;
      const dx = system ? ((left + right) * magnification) / 2 : 0;
      const dy = system ? ((top + bottom) * magnification) / 2 : 0;
      const lens = createProjector({ ...cameraBasis, scaleNorm: scaleNorm * magnification });
      const project: typeof lens = (position) => {
        const p = lens(position);
        p.x += this.camera.panX - dx;
        p.y += this.camera.panY - dy;
        return p;
      };
      if (this.orbitsOn) drawOrbits(ctx, sim, trails, visPos, project);

      // Mask projected overlaps, never bend a straight line of sight.
      ctx.save();
      const sun = sim.trajectories.find((t) => t.id === "sun" && t.entity_type === "body");
      const pos = visPos.get("sun");
      if (sun && pos) {
        const p = project(pos);
        const gap = globeRadius(sun, p, this.camera.zoom) + 12;
        ctx.beginPath();
        ctx.rect(0, 0, w, h);
        ctx.moveTo(p.x + gap, p.y);
        ctx.arc(p.x, p.y, gap, 0, 2 * Math.PI);
        ctx.clip("evenodd");
      }
      const linkStatus = evaluateLinkStatus(sim, tUs);
      const { activeLinks, downLinks } = drawLinks(ctx, sim, visPos, linkStatus, project);
      const inFlight = drawBundles(ctx, policyRun, visPos, project, tUs);
      ctx.restore();
      const { hits, labels } = drawNodes(
        ctx,
        sim,
        visPos,
        rawPos,
        project,
        this.selectedId,
        cameraBasis,
        this.camera.zoom,
        tUs
      );
      this.hits = hits;
      if (this.selectedId) this.onSelect?.(hits.find((hit) => hit.id === this.selectedId) ?? null);
      drawLabels(ctx, labels, w, h, this.labelsOn);
      if (w > 520) drawAxes(ctx, cameraBasis);

      return { activeLinks, downLinks, inFlight };
    } finally {
      ctx.restore();
    }
  }
}
