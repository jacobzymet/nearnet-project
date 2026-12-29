import { clearance, type Vec3 } from "./sceneGeometry";
import { shortStationLabel } from "./state";
import type { SimulationOutput } from "./types";

// The map is compressed. Show the closest approach in an independent,
// linear cross section in the plane of the link and the solar center.
export function solarSection(sim: SimulationOutput, raw: Map<string, Vec3>): void {
  const panel = document.getElementById("solarSection")!;
  const sun = sim.scenario.bodies.find((b) => b.id === "sun");
  const center = raw.get("sun");
  if (!sun || !center) {
    panel.hidden = true;
    return;
  }
  const limit = sun.occult_radius_km ?? sun.radius_km;
  let before = 0,
    after = 0;
  let distance = Infinity,
    name = "";
  for (const link of sim.scenario.links) {
    const a = raw.get(link.from),
      b = raw.get(link.to);
    if (!a || !b) continue;
    const km = clearance(a, b, center);
    if (km < distance) {
      distance = km;
      const offset = (p: Vec3) =>
        Math.sqrt(Math.max(0, p.reduce((sum, x, i) => sum + (x - center[i]!) ** 2, 0) - km ** 2));
      before = offset(a);
      after = offset(b);
      name = shortStationLabel(link.from) + " – " + shortStationLabel(link.to);
    }
  }
  panel.hidden = !Number.isFinite(distance);
  if (panel.hidden) return;
  const scale = 25 / Math.max(1, limit, distance, sun.radius_km);
  document.getElementById("solarDisk")!.setAttribute("r", String(sun.radius_km * scale));
  document.getElementById("solarLimit")!.setAttribute("r", String(limit * scale));
  const line = (x: number, y: number, s: number) =>
    `M${Math.max(3, x - before * s)} ${y - distance * s}H${Math.min(2 * x - 3, x + after * s)}`;
  document.getElementById("solarLine")!.setAttribute("d", line(43, 31, scale));
  const million = (km: number) => (km / 1e6).toFixed(2);
  const text = name + (distance > limit ? " · Outside solar exclusion zone" : " · Within solar exclusion zone");
  const detail =
    "≈ " + million(distance) + " million km from Sun center · Exclusion radius " + million(limit) + " million km";
  const title = document.getElementById("solarName")!,
    caption = document.getElementById("solarCaption")!;
  if (title.textContent !== text) title.textContent = text;
  if (caption.textContent !== detail) caption.textContent = detail;

  const s = scale * 4.8;
  const y = 164 - distance * s,
    edge = 164 - limit * s;
  const byId = (id: string) => document.getElementById(id)!;
  byId("solarRoute").textContent = name + " · " + byId("hudClock").textContent;
  byId("limitDetail").setAttribute("r", String(limit * s));
  byId("glowDetail").setAttribute("r", String(sun.radius_km * s * 3));
  byId("diskDetail").setAttribute("r", String(sun.radius_km * s));
  byId("lineDetail").setAttribute("d", line(230, 164, s));
  byId("solarPathName").setAttribute("y", String(y - 10));
  byId("solarBoundary").setAttribute("y", String(164 + limit * s + 18));
  byId("solarMeasure").setAttribute("d", `M224 ${y}h12m-6 0V${edge}m-6 0h12`);
  const gap = Math.round(Math.abs(distance - limit)).toLocaleString("en-US") + " km";
  byId("solarGapLabel").setAttribute("y", String((y + edge) / 2 + 5));
  byId("solarGapLabel").textContent = gap;
  byId("solarSummary").textContent =
    `The link passes about ${million(distance)} million km from the Sun’s center, roughly ${gap} ${distance > limit ? "outside" : "inside"} the ${million(limit)} million km exclusion radius.`;
}
