import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import process from "node:process";
import test from "node:test";
import { deriveBodyPreset, deriveStationPreset } from "./editor";
import type { Scenario } from "./types";
import { parseScenario } from "./validation";

function loadScenario(name: string): Scenario {
  const dashboardDir = process.env.NN_DASHBOARD_DIR ?? process.cwd();
  const raw = readFileSync(resolve(dashboardDir, "..", "scenarios", name), "utf8");
  return parseScenario(JSON.parse(raw));
}

test("Earth-Mars presets derive L5 from Earth orbit and attach Phobos to Mars", () => {
  const scenario = loadScenario("orbit_earth_mars.json");
  const earth = scenario.bodies.find((body) => body.id === "earth");
  const mars = scenario.bodies.find((body) => body.id === "mars");
  if (!earth?.orbit || !mars) throw new Error("missing Earth or Mars in default scenario");

  const stationPreset = deriveStationPreset(scenario);
  if (!stationPreset) throw new Error("missing station preset");
  assert.equal(stationPreset.id, "l5_relay");
  assert.equal(stationPreset.parent, "sun");
  assert.equal(stationPreset.orbit.semi_major_axis_km, earth.orbit.semi_major_axis_km);
  assert.equal(stationPreset.orbit.eccentricity, earth.orbit.eccentricity);
  assert.equal(stationPreset.orbit.inclination_deg, earth.orbit.inclination_deg);
  assert.equal(stationPreset.orbit.raan_deg, earth.orbit.raan_deg);
  assert.equal(stationPreset.orbit.arg_periapsis_deg, earth.orbit.arg_periapsis_deg);
  assert.equal(stationPreset.orbit.mu_km3_s2, earth.orbit.mu_km3_s2);
  const deltaMa = (((earth.orbit.mean_anomaly_deg - stationPreset.orbit.mean_anomaly_deg) % 360) + 360) % 360;
  assert.ok(Math.abs(deltaMa - 60) < 1e-9, `expected 60 deg behind Earth, got ${deltaMa}`);

  const bodyPreset = deriveBodyPreset(scenario);
  if (!bodyPreset) throw new Error("missing body preset");
  assert.equal(bodyPreset.isPhobos, true);
  assert.equal(bodyPreset.id, "phobos");
  assert.equal(bodyPreset.parent, "mars");
  const periapsis = bodyPreset.semiMajorAxisKm * (1 - bodyPreset.eccentricity);
  assert.ok(periapsis > mars.radius_km + bodyPreset.radiusKm);
});

test("non-Mars scenarios hide Phobos preset and derive clearing generic presets", () => {
  for (const filename of ["orbit_cislunar.json", "orbit_leo_mesh.json"]) {
    const scenario = loadScenario(filename);
    const bodyPreset = deriveBodyPreset(scenario);
    if (!bodyPreset) throw new Error(`missing body preset for ${filename}`);
    assert.equal(bodyPreset.isPhobos, false);
    assert.ok(bodyPreset.id !== "phobos");
    const bodyParent = scenario.bodies.find((body) => body.id === bodyPreset.parent);
    if (!bodyParent) throw new Error(`missing body parent for ${filename}`);
    assert.ok(
      bodyPreset.semiMajorAxisKm * (1 - bodyPreset.eccentricity) >
        bodyParent.radius_km + bodyPreset.radiusKm
    );

    const stationPreset = deriveStationPreset(scenario);
    if (!stationPreset) throw new Error(`missing station preset for ${filename}`);
    assert.ok(stationPreset.id !== "l5_relay");
    const stParent = scenario.bodies.find((body) => body.id === stationPreset.parent);
    if (!stParent) throw new Error(`missing station parent for ${filename}`);
    assert.ok(
      stationPreset.orbit.semi_major_axis_km * (1 - stationPreset.orbit.eccentricity) >
        stParent.radius_km
    );
  }

  // Cislunar Custom Moon preset must inherit Earth-only GM (398,600.4418) from the Earth satellite,
  // not the combined Earth+Moon relative two-body mu (403,503.24) from the Moon's orbit.
  const cislunar = loadScenario("orbit_cislunar.json");
  const cislunarBodyPreset = deriveBodyPreset(cislunar);
  if (!cislunarBodyPreset) throw new Error("missing cislunar body preset");
  assert.equal(cislunarBodyPreset.parent, "earth");
  assert.ok(
    Math.abs(cislunarBodyPreset.muKm3S2 - 398_600.441_8) < 1e-3,
    `expected Earth-only GM ~398600.44, got ${cislunarBodyPreset.muKm3S2}`
  );
});
