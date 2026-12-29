import { compressVec, type Vec3 } from "./sceneGeometry";
import type { OrbitElements, SimulationOutput } from "./types";

// Sample eccentric anomaly over a revolution, using the same perifocal
// rotation as src/orbit/kepler.rs. Offsets follow the parent during playback.
export function ellipse(o: OrbitElements, compressed: boolean, nested: boolean): Vec3[] {
  const rad = Math.PI / 180;
  const inc = o.inclination_deg * rad,
    node = o.raan_deg * rad,
    peri = o.arg_periapsis_deg * rad;
  const a = o.semi_major_axis_km,
    e = o.eccentricity;
  return Array.from({ length: 257 }, (_, i) => {
    const angle = (Math.PI * i) / 128;
    const x = a * (Math.cos(angle) - e),
      y = a * Math.sqrt(1 - e * e) * Math.sin(angle);
    const u = x * Math.cos(peri) - y * Math.sin(peri),
      v = x * Math.sin(peri) + y * Math.cos(peri);
    const vector: Vec3 = [
      u * Math.cos(node) - v * Math.cos(inc) * Math.sin(node),
      u * Math.sin(node) + v * Math.cos(inc) * Math.cos(node),
      v * Math.sin(inc),
    ];
    if (!compressed) return vector;
    const p = compressVec(vector, nested);
    return nested ? [p[0] * 0.56, p[1] * 0.56, p[2] * 0.56] : p;
  });
}

export function paths(sim: SimulationOutput, compressed: boolean): Map<string, Vec3[]> {
  const result = new Map<string, Vec3[]>();
  const seen = new Set<string>();
  for (const item of [...sim.scenario.bodies, ...sim.scenario.stations]) {
    if (!("orbit" in item) || !item.orbit || !item.parent) continue;
    const o = item.orbit;
    const key = [
      item.parent,
      o.semi_major_axis_km,
      o.eccentricity,
      o.raan_deg,
      o.inclination_deg,
      o.arg_periapsis_deg,
    ].join("/");
    if (seen.has(key)) continue;
    seen.add(key);
    const nested = Boolean(sim.scenario.bodies.find((b) => b.id === item.parent)?.parent);
    const local = "kind" in item && item.parent !== "sun" && !nested;
    result.set(
      item.id,
      local && compressed
        ? ellipse(o, false, false).map((p) => compressVec(p, true))
        : ellipse(o, compressed, nested)
    );
  }
  return result;
}
