export const DEFAULT_YAW = -1.26;
export const DEFAULT_PITCH = 0.58;
export const DEFAULT_ZOOM = 1;
export const MIN_ZOOM = 0.25;
export const MAX_ZOOM = 32;
export const PITCH_LIMIT = Math.PI / 2;

interface CameraControllerOptions {
  onChange: () => void;
  onSelect: (event: PointerEvent) => void;
}

type Point = { x: number; y: number };

export class CameraController {
  yaw = DEFAULT_YAW;
  pitch = DEFAULT_PITCH;
  zoom = DEFAULT_ZOOM;
  focusId = "system";
  logScale = true;
  panX = 0;
  panY = 0;
  private pointers = new Map<number, Point>();
  private start: Point | null = null;

  constructor(canvas: HTMLCanvasElement, options: CameraControllerOptions) {
    const local = (e: MouseEvent): Point => {
      const box = canvas.getBoundingClientRect();
      return { x: e.clientX - box.left - box.width / 2, y: e.clientY - box.top - box.height / 2 };
    };
    canvas.addEventListener("contextmenu", (e) => e.preventDefault());
    canvas.addEventListener("pointerdown", (e) => {
      canvas.focus({ preventScroll: true });
      canvas.setPointerCapture(e.pointerId);
      this.pointers.set(e.pointerId, local(e));
      this.start = this.pointers.size === 1 && e.button === 0 && !e.shiftKey ? local(e) : null;
    });
    canvas.addEventListener("pointermove", (e) => {
      const previous = this.pointers.get(e.pointerId);
      if (!previous) return;
      const p = local(e);
      this.pointers.set(e.pointerId, p);
      const dx = p.x - previous.x,
        dy = p.y - previous.y;
      if (this.start && Math.hypot(p.x - this.start.x, p.y - this.start.y) > 4) this.start = null;
      if (this.pointers.size === 2) {
        const other = Array.from(this.pointers.values()).find((v) => v !== p)!;
        const distance = (v: Point) => Math.max(8, Math.hypot(v.x - other.x, v.y - other.y));
        this.adjustZoom(distance(p) / distance(previous), (previous.x + other.x) / 2, (previous.y + other.y) / 2);
        this.panX += dx / 2;
        this.panY += dy / 2;
      } else if (e.shiftKey || e.buttons & 6) {
        this.panX += dx;
        this.panY += dy;
      } else if (this.pointers.size === 1 && !this.start) {
        this.rotate(dx * 0.0075, dy * 0.0075);
      }
      options.onChange();
    });
    canvas.addEventListener("pointerup", (e) => {
      if (this.pointers.delete(e.pointerId) && this.start) options.onSelect(e);
      this.start = null;
    });
    const cancel = (e: PointerEvent) => {
      if (this.pointers.delete(e.pointerId)) this.start = null;
    };
    canvas.addEventListener("pointercancel", cancel);
    canvas.addEventListener("lostpointercapture", cancel);
    canvas.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const p = local(e);
        const pixels = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? canvas.clientHeight : 1);
        this.adjustZoom(Math.exp(-clamp(pixels, -200, 200) * 0.002), p.x, p.y);
        options.onChange();
      },
      { passive: false }
    );
    canvas.addEventListener("keydown", (e) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const x = Number(e.key === "ArrowRight") - Number(e.key === "ArrowLeft");
      const y = Number(e.key === "ArrowDown") - Number(e.key === "ArrowUp");
      if (x || y) {
        if (e.shiftKey) {
          this.panX += 30 * x;
          this.panY += 30 * y;
        } else this.rotate(0.12 * x, 0.12 * y);
      } else if (e.key === "+" || e.key === "=") this.adjustZoom(1.25);
      else if (e.key === "-") this.adjustZoom(0.8);
      else if (e.key === "Home") document.getElementById("btnResetCam")?.click();
      else return;
      e.preventDefault();
      options.onChange();
    });
  }

  private rotate(dx: number, dy: number): void {
    this.yaw += dx;
    this.pitch = clamp(this.pitch + dy, -PITCH_LIMIT, PITCH_LIMIT);
  }

  setFocus(id: string): void {
    this.focusId = id;
    this.panX = this.panY = 0;
    this.zoom = id === "system" ? 1 : 6;
  }

  toggleScaleMode(): boolean {
    this.logScale = !this.logScale;
    this.panX = this.panY = 0;
    return this.logScale;
  }

  adjustZoom(factor: number, x = 0, y = 0): void {
    const before = this.zoom;
    this.zoom = clamp(before * factor, MIN_ZOOM, MAX_ZOOM);
    this.panX = x + ((this.panX - x) * this.zoom) / before;
    this.panY = y + ((this.panY - y) * this.zoom) / before;
  }

  reset(): void {
    this.yaw = DEFAULT_YAW;
    this.pitch = DEFAULT_PITCH;
    this.setFocus("system");
  }
}

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}
