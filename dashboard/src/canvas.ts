export interface CanvasFrame {
  ctx: CanvasRenderingContext2D;
  width: number;
  height: number;
  dpr: number;
}

/**
 * Size a canvas backing store for the current device pixel ratio and prepare a
 * 2D context scaled to CSS pixels. Callers must call `ctx.restore()` when done.
 */
export function beginCanvasFrame(
  canvas: HTMLCanvasElement,
  minWidth: number,
  minHeight: number
): CanvasFrame | null {
  const rect = canvas.getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  const width = Math.max(minWidth, Math.floor(rect.width));
  const height = Math.max(minHeight, Math.floor(rect.height));
  const pixelWidth = Math.floor(width * dpr);
  const pixelHeight = Math.floor(height * dpr);
  if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
    canvas.width = pixelWidth;
    canvas.height = pixelHeight;
  }

  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.save();
  ctx.scale(dpr, dpr);
  return { ctx, width, height, dpr };
}
