import type { CameraBasis, ProjectedPoint, Vec3 } from "./sceneGeometry";
import type { BodySpec } from "./types";

// Small equirectangular albedo maps. Coastlines and terrain are illustrative.
// A full 720 × 360 RGBA map costs just under 1 MiB. Use plain discs for
// additional visible bodies so a frame cannot evict its own working set.
export const MAX_TEXTURE_CACHE_ENTRIES = 32;

export class LruCache<K, V> {
  private readonly entries = new Map<K, V>();
  private readonly maxEntries: number;

  constructor(maxEntries: number) {
    this.maxEntries = Math.max(1, maxEntries);
  }

  get size(): number {
    return this.entries.size;
  }

  get(key: K): V | undefined {
    const value = this.entries.get(key);
    if (value === undefined) return undefined;
    // Refresh recency so the active visible working set is not evicted.
    this.entries.delete(key);
    this.entries.set(key, value);
    return value;
  }

  set(key: K, value: V): void {
    if (this.entries.has(key)) {
      this.entries.delete(key);
    } else if (this.entries.size >= this.maxEntries) {
      const oldest = this.entries.keys().next().value;
      if (oldest !== undefined) this.entries.delete(oldest);
    }
    this.entries.set(key, value);
  }
}

const maps = new LruCache<string, ImageData>(MAX_TEXTURE_CACHE_ENTRIES);

/**
 * Map a unit surface normal `(nx, ny, nz)` in ecliptic J2000 coordinates back to
 * body-fixed `(latRad, lonUnit)` texture coordinates.
 *
 * Rust `src/orbit/kepler.rs` maps body-fixed equatorial coordinates to ecliptic J2000
 * via `R_x(-ob)` (`y_ecl = y*cos + z*sin`, `z_ecl = -y*sin + z*cos`), so the inverse
 * display transform is `R_x(+ob)` (`y_eq = ny*cos - nz*sin`, `z_eq = ny*sin + nz*cos`).
 */
export function eclipticNormalToBodyLatLon(
  nx: number,
  ny: number,
  nz: number,
  spinRad: number,
  ct: number,
  st: number
): { latRad: number; lonUnit: number } {
  const by = ny * ct - nz * st;
  const bz = ny * st + nz * ct;
  const lonUnit = (Math.atan2(by, nx) - spinRad) / (2 * Math.PI) + 0.5;
  const latRad = Math.asin(Math.max(-1, Math.min(1, bz)));
  return { latRad, lonUnit };
}
const continents = [
  [
    -168, 66, -150, 71, -114, 70, -95, 74, -83, 62, -59, 53, -76, 42, -81, 26, -96, 30, -88, 18, -79, 8, -95, 15,
    -115, 30, -126, 51, -142, 58,
  ],
  [-81, 9, -62, 11, -49, 0, -35, -7, -49, -28, -62, -40, -68, -55, -75, -43, -71, -19, -81, -5],
  [-73, 79, -42, 84, -18, 77, -43, 60, -53, 64],
  [-17, 15, -8, 34, 9, 37, 32, 31, 43, 12, 51, 11, 40, -2, 33, -25, 20, -35, 12, -20, 9, 3, -8, 5],
  [
    -10, 36, -9, 44, 5, 49, 11, 56, 6, 62, 23, 71, 41, 65, 68, 73, 112, 76, 144, 70, 179, 66, 162, 52, 140, 57,
    120, 39, 119, 22, 104, 11, 100, 2, 92, 22, 77, 7, 66, 24, 55, 26, 47, 14, 35, 31, 28, 41, 18, 44, 12, 37, 5,
    44,
  ],
  [113, -22, 130, -12, 139, -17, 145, -11, 154, -27, 146, -39, 133, -32, 116, -35],
  [130, -3, 148, -5, 152, -11, 138, -8],
  [96, 5, 106, -7, 117, -8, 107, -4],
  [130, 31, 143, 45, 141, 36],
  [44, -14, 51, -13, 46, -26, 43, -23],
  [-8, 50, 0, 51, -4, 59],
];

function albedo(id: string, fill: string): ImageData {
  const key = id === "earth" || id === "mars" ? id : (id === "sun" ? "sun:" : "rock:") + fill;
  const cached = maps.get(key);
  if (cached) return cached;
  const c = document.createElement("canvas");
  c.width = 720;
  c.height = 360;
  const g = c.getContext("2d")!;
  g.fillStyle = id === "earth" ? "#1965aa" : id === "mars" ? "#e48350" : fill;
  g.fillRect(0, 0, 720, 360);
  if (id === "earth") {
    g.fillStyle = "#699578";
    for (const path of continents) {
      g.beginPath();
      for (let i = 0; i < path.length; i += 2) g.lineTo(360 + 2 * path[i]!, 180 - 2 * path[i + 1]!);
      g.fill();
    }
  }
  let seed = 29;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const field = Float32Array.from({ length: 256 * 256 }, random);
  function noise(x: number, y: number): number {
    const i = Math.floor(x),
      j = Math.floor(y);
    const row = (k: number) =>
      field[(k & 255) * 256 + (i & 255)]! * (1 - x + i) + field[(k & 255) * 256 + ((i + 1) & 255)]! * (x - i);
    return row(j) * (1 - y + j) + row(j + 1) * (y - j);
  }
  const map = g.getImageData(0, 0, 720, 360);
  const data = map.data;
  for (let y = 0; y < 360; y++)
    for (let x = 0; x < 720; x++) {
      const i = (y * 720 + x) * 4;
      const u = x / 720,
        v = y / 360;
      const n =
        0.48 * noise(16 * u, 8 * v) +
        0.28 * noise(32 * u, 16 * v) +
        0.15 * noise(64 * u, 32 * v) +
        0.09 * random();
      const polar = Math.abs(v - 0.5) + 0.11 * (n - 0.5);
      const cloud = noise(32 * u, 34 * v + 3 * n) * 0.6 + noise(64 * u, 76 * v + 6 * n) * 0.4;
      const white =
        id === "earth"
          ? polar > 0.417 || v > 0.88
            ? 1
            : Math.min(0.86, Math.max(0, (cloud - 0.56) * 2.6))
          : id === "mars" && polar > 0.46
            ? 0.94
            : 0;
      if (id === "earth" && data[i]! > 80 && Math.abs(v - 0.38) < 0.052 && x > 340 && x < 510) {
        data[i] = 208;
        data[i + 1] = 176;
        data[i + 2] = 117;
      }
      const grain = id === "sun" ? 0.82 + 0.34 * random() : 0.59 + 0.82 * n + 0.13 * (random() - 0.5);
      for (let k = i; k < i + 3; k++) data[k] = data[k]! * grain * (1 - white) + 245 * white;
    }
  maps.set(key, map);
  return map;
}

let buffer: HTMLCanvasElement | null = null;
let pixels: CanvasRenderingContext2D | null = null;

function ensureBuffer(size: number): { canvas: HTMLCanvasElement; ctx: CanvasRenderingContext2D } {
  if (!buffer) {
    buffer = document.createElement("canvas");
    pixels = buffer.getContext("2d")!;
  }
  if (buffer.width !== size) buffer.width = buffer.height = size;
  return { canvas: buffer, ctx: pixels! };
}

// Ray/sphere intersection in view space. Invert the camera and the body's
// rotation for texture coordinates, then light the visible normal from the Sun.
export function globe(
  ctx: CanvasRenderingContext2D,
  pt: ProjectedPoint,
  radius: number,
  body: BodySpec,
  fill: string,
  camera: CameraBasis,
  light: Vec3,
  time: number
): void {
  const size = Math.min(384, Math.ceil(radius * 3));
  const { canvas: buf, ctx: bufCtx } = ensureBuffer(size);
  const image = bufCtx.createImageData(size, size);
  const map = albedo(body.id, fill).data;
  const { cy, sy, cp, sp } = camera;
  const spin =
    ((body.prime_meridian_deg ?? 0) * Math.PI) / 180 +
    (body.rotation_period_s ? (2 * Math.PI * time) / 1e6 / body.rotation_period_s : 0);
  const tilt = ((body.obliquity_deg ?? 0) * Math.PI) / 180;
  const ct = Math.cos(tilt), st = Math.sin(tilt);
  const len = Math.hypot(...light);
  const sun = body.id === "sun",
    earth = body.id === "earth";
  for (let j = 0; j < size; j++)
    for (let i = 0; i < size; i++) {
      const x = (2 * i + 1) / size - 1,
        y = (2 * j + 1) / size - 1;
      const d = 1 - x * x - y * y;
      if (d <= 0) continue;
      const z = -Math.sqrt(d),
        ry = -y * sp + z * cp;
      const nx = x * cy + ry * sy,
        ny = -x * sy + ry * cy,
        nz = -y * cp - z * sp;
      const { latRad: lat, lonUnit: lon } = eclipticNormalToBodyLatLon(nx, ny, nz, spin, ct, st);
      const m =
        4 *
        (Math.min(359, Math.floor(180 - (360 * lat) / Math.PI)) * 720 + Math.floor((lon - Math.floor(lon)) * 720));
      const diffuse = len
        ? (nx * light[0] + ny * light[1] + nz * light[2]) / len
        : -0.43 * x - 0.35 * y - 0.83 * z;
      const intensity = sun ? 1.42 + 0.36 * -z : 0.24 + 0.92 * Math.sqrt(Math.max(0, diffuse));
      const rim = (1 + z) ** 2 * (earth ? 155 : 44);
      const k = 4 * (j * size + i);
      image.data[k] = map[m]! * intensity + rim * 0.45;
      image.data[k + 1] = sun ? 94 - 108 * z + 0.22 * map[m + 1]! : map[m + 1]! * intensity + rim * 0.8;
      image.data[k + 2] = sun ? 10 - 117 * z + 0.12 * map[m + 2]! : map[m + 2]! * intensity + rim;
      image.data[k + 3] = Math.min(255, d * size * 128);
    }
  bufCtx.putImageData(image, 0, 0);
  ctx.drawImage(buf, pt.x - radius, pt.y - radius, 2 * radius, 2 * radius);
}
