import {
  $,
  $input,
  $select,
  eventTargetInput,
  eventTargetValue,
  inputNumber,
  inputText,
  optionalElement,
  selectValue,
} from "./dom";
import { userFacingError } from "./errors";
import { PALETTE } from "./palette";
import { setBackendState, state } from "./state";
import { wireTabList } from "./tabs";
import type {
  OrbitElements,
  Scenario,
  ScenarioEdit,
  ScenarioEditPayload,
  SimulationOutput,
} from "./types";
import { parseScenarioJson } from "./validation";

export type ScenarioRunStatus = "applied" | "canceled" | "error";

export interface EditorHandlers {
  onImport: () => void;
  tryScenario: (
    scenario: Scenario,
    onCommit?: (sim: SimulationOutput) => void
  ) => Promise<ScenarioRunStatus>;
  appendEditAndSimulate: (payload: ScenarioEditPayload) => Promise<void>;
}

export interface StationPreset {
  id: string;
  name: string;
  parent: string;
  orbit: OrbitElements;
}

export interface BodyPreset {
  id: string;
  name: string;
  parent: string;
  radiusKm: number;
  semiMajorAxisKm: number;
  eccentricity: number;
  muKm3S2: number;
  isPhobos: boolean;
}

const MAX_IMPORT_BYTES = 2_000_000;
const DEFAULT_STATION_CACHE_BYTES = 33_554_432;
const DEFAULT_STATION_COLOR = PALETTE.roleRelay;
const DEFAULT_BODY_COLOR = PALETTE.bodyMoon;
const DEFAULT_BODY_INCLINATION_DEG = 1.1;
const DEFAULT_BODY_MEAN_ANOMALY_DEG = 45;
const DEFAULT_SOLAR_MU_KM3_S2 = 132_712_440_018.0;
const DEFAULT_POPULATION_WRITE_FRACTION = 0.25;
const DEFAULT_POPULATION_CACHEABLE_FRACTION = 0.7;
const DEFAULT_POPULATION_CATALOG_SIZE = 6;
const DEFAULT_POPULATION_TTL_S = 14_400;
const DEFAULT_POPULATION_DEADLINE_S = 43_200;
const DEFAULT_POPULATION_START_OFFSET_S = 600;
const MAX_ERROR_LENGTH = 260;

export function clearEditError(): void {
  $("editError").hidden = true;
}

export function reportEditError(error: unknown): void {
  const status = $("editError");
  status.hidden = false;
  status.textContent = `Scenario unchanged. ${userFacingError(error, "Unknown error").slice(0, MAX_ERROR_LENGTH)}`;
  setBackendState(!!state.sim, "Schedule rejected");
}

function setSelectOptions(select: HTMLSelectElement, options: Array<[string, string]>): void {
  select.replaceChildren();
  for (const [value, label] of options) {
    select.add(new Option(label, value));
  }
}

const DEFAULT_EARTH_MU_KM3_S2 = 398_600.441_8;
const DEFAULT_MARS_MU_KM3_S2 = 42_828.37;
const DEFAULT_MOON_MU_KM3_S2 = 4_902.800_066;
const KNOWN_PARENT_MU_KM3_S2: Record<string, number> = {
  sun: DEFAULT_SOLAR_MU_KM3_S2,
  earth: DEFAULT_EARTH_MU_KM3_S2,
  mars: DEFAULT_MARS_MU_KM3_S2,
  moon: DEFAULT_MOON_MU_KM3_S2,
};
const PHOBOS_RADIUS_KM = 11.27;
const PHOBOS_SMA_KM = 9_376;
const PHOBOS_ECC = 0.015;

function normalizeDeg(deg: number): number {
  const mod = deg % 360;
  return mod < 0 ? mod + 360 : mod;
}

/**
 * Resolve the central gravitational parameter GM for a small body or satellite
 * orbiting `parentId` (small-body approximation: mu ≈ GM_parent, excluding child mass).
 *
 * Prefers an existing orbital station around `parentId`, then known single-body GM
 * constants, and only falls back to a child body's relative two-body mu (which may
 * include GM_child, e.g. Earth+Moon 403,503.24 vs Earth-only 398,600.44 km^3/s^2).
 */
export function inferMuForParent(scenario: Scenario, parentId: string): number {
  for (const station of scenario.stations) {
    if (station.kind === "orbit" && station.parent === parentId) return station.orbit.mu_km3_s2;
  }
  const known = KNOWN_PARENT_MU_KM3_S2[parentId];
  if (known !== undefined) return known;
  for (const body of scenario.bodies) {
    if (body.parent === parentId && body.orbit) return body.orbit.mu_km3_s2;
  }
  return DEFAULT_EARTH_MU_KM3_S2;
}

export function deriveStationPreset(scenario: Scenario): StationPreset | null {
  const primary = scenario.bodies[0];
  if (!primary) return null;

  const sun = scenario.bodies.find((body) => body.id === "sun");
  const earth = scenario.bodies.find(
    (body) => body.id === "earth" && body.parent === "sun" && body.orbit !== null
  );
  if (sun && earth?.orbit) {
    return {
      id: "l5_relay",
      name: "L5 Backup Relay",
      parent: sun.id,
      orbit: {
        semi_major_axis_km: earth.orbit.semi_major_axis_km,
        eccentricity: earth.orbit.eccentricity,
        inclination_deg: earth.orbit.inclination_deg,
        raan_deg: earth.orbit.raan_deg,
        arg_periapsis_deg: earth.orbit.arg_periapsis_deg,
        mean_anomaly_deg: normalizeDeg(earth.orbit.mean_anomaly_deg - 60),
        mu_km3_s2: earth.orbit.mu_km3_s2,
      },
    };
  }

  const refStation = scenario.stations.find(
    (station): station is Extract<Scenario["stations"][number], { kind: "orbit" }> =>
      station.kind === "orbit" && station.parent === primary.id
  );
  if (refStation) {
    return {
      id: "aux_relay",
      name: "Auxiliary Relay",
      parent: primary.id,
      orbit: {
        semi_major_axis_km: refStation.orbit.semi_major_axis_km,
        eccentricity: refStation.orbit.eccentricity,
        inclination_deg: refStation.orbit.inclination_deg,
        raan_deg: refStation.orbit.raan_deg,
        arg_periapsis_deg: refStation.orbit.arg_periapsis_deg,
        mean_anomaly_deg: normalizeDeg(refStation.orbit.mean_anomaly_deg + 60),
        mu_km3_s2: refStation.orbit.mu_km3_s2,
      },
    };
  }

  const safeSma = Math.max(Math.round(primary.radius_km * 2.5), 8_000);
  return {
    id: "aux_relay",
    name: "Auxiliary Relay",
    parent: primary.id,
    orbit: {
      semi_major_axis_km: safeSma,
      eccentricity: 0.01,
      inclination_deg: 15,
      raan_deg: 0,
      arg_periapsis_deg: 0,
      mean_anomaly_deg: 45,
      mu_km3_s2: inferMuForParent(scenario, primary.id),
    },
  };
}

export function deriveBodyPreset(scenario: Scenario): BodyPreset | null {
  const mars = scenario.bodies.find((body) => body.id === "mars");
  if (mars) {
    return {
      id: "phobos",
      name: "Phobos",
      parent: mars.id,
      radiusKm: PHOBOS_RADIUS_KM,
      semiMajorAxisKm: PHOBOS_SMA_KM,
      eccentricity: PHOBOS_ECC,
      muKm3S2: inferMuForParent(scenario, mars.id),
      isPhobos: true,
    };
  }
  const primary = scenario.bodies[0];
  if (!primary) return null;
  const radiusKm = Math.max(10, Math.round(primary.radius_km * 0.02));
  const safeSma = Math.max(Math.round((primary.radius_km + radiusKm) * 3), 20_000);
  return {
    id: "aux_moon",
    name: "Custom Moon",
    parent: primary.id,
    radiusKm,
    semiMajorAxisKm: safeSma,
    eccentricity: 0.02,
    muKm3S2: inferMuForParent(scenario, primary.id),
    isPhobos: false,
  };
}

let lastPresetKey = "";

function applyStationPreset(preset: StationPreset): void {
  $input("stId").value = preset.id;
  $input("stName").value = preset.name;
  $select("stParent").value = preset.parent;
  $input("stSma").value = String(preset.orbit.semi_major_axis_km);
  $input("stEcc").value = String(preset.orbit.eccentricity);
  $input("stInc").value = String(preset.orbit.inclination_deg);
  $input("stRaan").value = String(preset.orbit.raan_deg);
  $input("stArgp").value = String(preset.orbit.arg_periapsis_deg);
  $input("stMa").value = String(preset.orbit.mean_anomaly_deg);
  $input("stMu").value = String(preset.orbit.mu_km3_s2);
}

function applyBodyPreset(preset: BodyPreset): void {
  $input("bdId").value = preset.id;
  $input("bdName").value = preset.name;
  $select("bdParent").value = preset.parent;
  $input("bdRadius").value = String(preset.radiusKm);
  $input("bdSma").value = String(preset.semiMajorAxisKm);
  $input("bdEcc").value = String(preset.eccentricity);
  $input("bdMu").value = String(preset.muKm3S2);
}

export function populateEditorDropdowns(scenario: Scenario): void {
  const linkOptions: Array<[string, string]> = scenario.links.map((link) => [
    link.id,
    `${link.id} (${link.from} ↔ ${link.to})`,
  ]);
  setSelectOptions($select("outLinkId"), linkOptions);

  const bodyOptions: Array<[string, string]> = scenario.bodies.map((body) => [
    body.id,
    `${body.name} (${body.id})`,
  ]);
  const prevStParent = $select("stParent").value;
  const prevBdParent = $select("bdParent").value;
  setSelectOptions($select("stParent"), bodyOptions);
  setSelectOptions($select("bdParent"), bodyOptions);

  const hasMars = scenario.bodies.some((body) => body.id === "mars");
  const phobosWrap = optionalElement("bdPhobosPresetWrap");
  if (phobosWrap) {
    phobosWrap.hidden = !hasMars;
    phobosWrap.classList.toggle("d-none", !hasMars);
  }

  const scenarioKey = `${scenario.name}|${scenario.epoch_iso}|${hasMars ? "mars" : "nomars"}`;
  if (scenarioKey !== lastPresetKey) {
    lastPresetKey = scenarioKey;
    const stationPreset = deriveStationPreset(scenario);
    if (stationPreset) applyStationPreset(stationPreset);
    const bodyPreset = deriveBodyPreset(scenario);
    if (bodyPreset) applyBodyPreset(bodyPreset);
  } else {
    if (scenario.bodies.some((body) => body.id === prevStParent)) {
      $select("stParent").value = prevStParent;
    }
    if (scenario.bodies.some((body) => body.id === prevBdParent)) {
      $select("bdParent").value = prevBdParent;
    } else if (hasMars) {
      $select("bdParent").value = "mars";
    }
  }

  const stationOptions: Array<[string, string]> = scenario.stations.map((station) => [
    station.id,
    `${station.name} (${station.id})`,
  ]);
  const linkFrom = $select("lkFrom");
  const linkTo = $select("lkTo");
  setSelectOptions(linkFrom, stationOptions);
  setSelectOptions(linkTo, stationOptions);
  if (scenario.stations.length >= 2) linkTo.selectedIndex = 1;

  const popSrc = $select("popSrc");
  const popDst = $select("popDst");
  setSelectOptions(popSrc, stationOptions);
  setSelectOptions(popDst, stationOptions);
  if (scenario.stations.length >= 2) {
    popDst.selectedIndex = 0;
    popSrc.selectedIndex = scenario.stations.length - 1;
  }

  const orbitOptions: Array<[string, string]> = [];
  for (const body of scenario.bodies) {
    if (body.orbit) orbitOptions.push([`body:${body.id}`, `Body: ${body.name}`]);
  }
  for (const station of scenario.stations) {
    if (station.kind === "orbit") {
      orbitOptions.push([`station:${station.id}`, `Station: ${station.name}`]);
    }
  }
  setSelectOptions($select("orbTarget"), orbitOptions);
  syncOrbitFormFields();
}

function parseTargetKey(raw: string): [string, string] | null {
  const sep = raw.indexOf(":");
  if (sep <= 0 || sep === raw.length - 1) return null;
  return [raw.slice(0, sep), raw.slice(sep + 1)];
}

export function syncOrbitFormFields(): void {
  if (!state.sim) return;
  const parsed = parseTargetKey($select("orbTarget").value);
  if (!parsed) return;
  const [kind, id] = parsed;
  let orbit: OrbitElements | null = null;
  if (kind === "body") {
    orbit = state.sim.scenario.bodies.find((body) => body.id === id)?.orbit ?? null;
  } else if (kind === "station") {
    const station = state.sim.scenario.stations.find((candidate) => candidate.id === id);
    if (station && station.kind === "orbit") orbit = station.orbit;
  }
  if (!orbit) return;
  $input("orbSma").value = String(orbit.semi_major_axis_km);
  $input("orbEcc").value = String(orbit.eccentricity);
  $input("orbInc").value = String(orbit.inclination_deg);
  $input("orbRaan").value = String(orbit.raan_deg);
  $input("orbMa").value = String(orbit.mean_anomaly_deg);
}

function summarizeEdit(edit: ScenarioEdit): string {
  switch (edit.op) {
    case "inject_outage":
      return `Outage ${edit.outage.link_id} [${edit.outage.start_s}s..${edit.outage.end_s}s] (${edit.outage.reason})`;
    case "add_station":
      return `Station ${edit.station.id} (${edit.station.kind})`;
    case "add_link":
      return `Link ${edit.link.id}: ${edit.link.from}↔${edit.link.to} @ ${(edit.link.bps / 1e6).toFixed(2)} Mbps`;
    case "add_body":
      return `Body ${edit.body.id}`;
    case "update_body_orbit":
      return `Orbit body ${edit.body_id} a=${edit.orbit.semi_major_axis_km} km`;
    case "update_station_orbit":
      return `Orbit station ${edit.station_id} a=${edit.orbit.semi_major_axis_km} km`;
    case "add_population":
      return `Population ${edit.population.id} (${edit.population.request_count} reqs)`;
  }
}

export function renderEditLog(edits: ScenarioEdit[]): void {
  const host = $("editLogList");
  const pill = $("editCountPill");
  pill.textContent = String(edits.length);
  pill.classList.toggle("d-none", edits.length === 0);

  host.replaceChildren();
  if (edits.length === 0) {
    const empty = document.createElement("div");
    empty.className = "text-muted";
    empty.textContent = "No changes yet.";
    host.append(empty);
    return;
  }
  edits.forEach((edit, index) => {
    const entry = document.createElement("div");
    entry.className = "nn-edit-entry";
    const badge = document.createElement("span");
    badge.className = "nn-badge-warn me-1";
    badge.textContent = `#${index + 1}`;
    const op = document.createElement("strong");
    op.textContent = edit.op;
    entry.append(badge, " ", op, ` · ${summarizeEdit(edit)}`);
    host.append(entry);
  });
}

function wireEditorTabs(): void {
  const editorTabs = Array.from(
    document.querySelectorAll<HTMLButtonElement>("#editorTabs button[data-editor-tab]")
  );
  const activateEditorTab = (button: HTMLButtonElement): void => {
    const target = button.dataset.editorTab ?? "outage";
    editorTabs.forEach((tab) => {
      const isSelected = tab === button;
      tab.classList.toggle("active", isSelected);
      tab.setAttribute("aria-selected", String(isSelected));
      tab.tabIndex = isSelected ? 0 : -1;
    });
    document.querySelectorAll<HTMLElement>(".editor-pane").forEach((pane) => {
      pane.classList.toggle("d-none", pane.dataset.pane !== target);
    });
  };
  wireTabList(editorTabs, activateEditorTab);
  const initialTab =
    editorTabs.find((tab) => tab.getAttribute("aria-selected") === "true") ?? editorTabs[0];
  if (initialTab) activateEditorTab(initialTab);
}

function wireStationKindToggle(): void {
  $select("stKind").addEventListener("change", (event) => {
    const kind = eventTargetValue(event);
    $("stOrbitFields").classList.toggle("d-none", kind !== "orbit");
    $("stSurfaceFields").classList.toggle("d-none", kind !== "surface");
  });
}

function wireOutageForm(handlers: EditorHandlers): void {
  $("formOutage").addEventListener("submit", async (event) => {
    event.preventDefault();
    await handlers.appendEditAndSimulate({
      op: "inject_outage",
      outage: {
        id: `out_${Date.now()}`,
        link_id: selectValue("outLinkId"),
        start_s: inputNumber("outStartS"),
        end_s: inputNumber("outEndS"),
        reason: inputText("outReason") || "scheduled_outage",
      },
    });
  });
}

function wireStationForm(handlers: EditorHandlers): void {
  $("formStation").addEventListener("submit", async (event) => {
    event.preventDefault();
    const id = inputText("stId");
    const name = inputText("stName");
    const kind = selectValue("stKind");
    const parent = selectValue("stParent");
    if (kind === "surface") {
      await handlers.appendEditAndSimulate({
        op: "add_station",
        station: {
          id,
          name,
          role: "relay",
          kind: "surface",
          body: parent,
          lat_deg: inputNumber("stLat"),
          lon_deg: inputNumber("stLon"),
          alt_km: inputNumber("stAlt"),
          cache_bytes: DEFAULT_STATION_CACHE_BYTES,
          color: DEFAULT_STATION_COLOR,
        },
      });
      return;
    }
    await handlers.appendEditAndSimulate({
      op: "add_station",
      station: {
        id,
        name,
        role: "relay",
        kind: "orbit",
        parent,
        orbit: {
          semi_major_axis_km: inputNumber("stSma"),
          eccentricity: inputNumber("stEcc"),
          inclination_deg: inputNumber("stInc"),
          raan_deg: inputNumber("stRaan"),
          arg_periapsis_deg: inputNumber("stArgp"),
          mean_anomaly_deg: inputNumber("stMa"),
          mu_km3_s2: inputNumber("stMu"),
        },
        cache_bytes: DEFAULT_STATION_CACHE_BYTES,
        color: DEFAULT_STATION_COLOR,
      },
    });
  });
}

function wireLinkForm(handlers: EditorHandlers): void {
  $("formLink").addEventListener("submit", async (event) => {
    event.preventDefault();
    await handlers.appendEditAndSimulate({
      op: "add_link",
      link: {
        id: inputText("lkId"),
        from: selectValue("lkFrom"),
        to: selectValue("lkTo"),
        bps: inputNumber("lkBps"),
        acquisition_us: Math.round(inputNumber("lkAcquisition") * 1e6),
        overhead_per_mille: Math.round(inputNumber("lkOverhead") * 10),
        bidirectional: true,
        min_elevation_deg: inputNumber("lkElev"),
      },
    });
  });
}

function wireOrbitForm(handlers: EditorHandlers): void {
  $select("orbTarget").addEventListener("change", syncOrbitFormFields);
  $("formOrbit").addEventListener("submit", async (event) => {
    event.preventDefault();
    if (!state.sim) return;
    const parsed = parseTargetKey(selectValue("orbTarget"));
    if (!parsed) return;
    const [kind, id] = parsed;
    let baseMu = DEFAULT_SOLAR_MU_KM3_S2;
    let baseArgp = 0;
    if (kind === "body") {
      const body = state.sim.scenario.bodies.find((candidate) => candidate.id === id);
      if (body?.orbit) {
        baseMu = body.orbit.mu_km3_s2;
        baseArgp = body.orbit.arg_periapsis_deg;
      }
      await handlers.appendEditAndSimulate({
        op: "update_body_orbit",
        body_id: id,
        orbit: readOrbitInputs(baseMu, baseArgp),
      });
      return;
    }
    if (kind === "station") {
      const station = state.sim.scenario.stations.find((candidate) => candidate.id === id);
      if (station && station.kind === "orbit") {
        baseMu = station.orbit.mu_km3_s2;
        baseArgp = station.orbit.arg_periapsis_deg;
      }
      await handlers.appendEditAndSimulate({
        op: "update_station_orbit",
        station_id: id,
        orbit: readOrbitInputs(baseMu, baseArgp),
      });
    }
  });
}

function readOrbitInputs(muKm3S2: number, argPeriapsisDeg: number): OrbitElements {
  return {
    semi_major_axis_km: inputNumber("orbSma"),
    eccentricity: inputNumber("orbEcc"),
    inclination_deg: inputNumber("orbInc"),
    raan_deg: inputNumber("orbRaan"),
    arg_periapsis_deg: argPeriapsisDeg,
    mean_anomaly_deg: inputNumber("orbMa"),
    mu_km3_s2: muKm3S2,
  };
}

function wireBodyForm(handlers: EditorHandlers): void {
  optionalElement("btnPresetPhobos")?.addEventListener("click", () => {
    if (!state.sim) return;
    const preset = deriveBodyPreset(state.sim.scenario);
    if (preset?.isPhobos) applyBodyPreset(preset);
  });
  $("formBody").addEventListener("submit", async (event) => {
    event.preventDefault();
    await handlers.appendEditAndSimulate({
      op: "add_body",
      body: {
        id: inputText("bdId"),
        name: inputText("bdName"),
        parent: selectValue("bdParent"),
        radius_km: inputNumber("bdRadius"),
        color: DEFAULT_BODY_COLOR,
        orbit: {
          semi_major_axis_km: inputNumber("bdSma"),
          eccentricity: inputNumber("bdEcc"),
          inclination_deg: DEFAULT_BODY_INCLINATION_DEG,
          raan_deg: 0,
          arg_periapsis_deg: 0,
          mean_anomaly_deg: DEFAULT_BODY_MEAN_ANOMALY_DEG,
          mu_km3_s2: inputNumber("bdMu"),
        },
      },
    });
  });
}

function wirePopulationForm(handlers: EditorHandlers): void {
  $("formPop").addEventListener("submit", async (event) => {
    event.preventDefault();
    const sourceStation = selectValue("popSrc");
    const destinationStation = selectValue("popDst");
    if (sourceStation === destinationStation) {
      reportEditError("Source and destination stations must be distinct.");
      return;
    }
    await handlers.appendEditAndSimulate({
      op: "add_population",
      population: {
        id: inputText("popId"),
        name: inputText("popName"),
        source_station: sourceStation,
        destination_station: destinationStation,
        request_count: inputNumber("popCount"),
        req_bytes: inputNumber("popReqB"),
        resp_bytes: inputNumber("popRespB"),
        write_fraction: DEFAULT_POPULATION_WRITE_FRACTION,
        cacheable_fraction: DEFAULT_POPULATION_CACHEABLE_FRACTION,
        catalog_size: DEFAULT_POPULATION_CATALOG_SIZE,
        ttl_s: DEFAULT_POPULATION_TTL_S,
        deadline_s: DEFAULT_POPULATION_DEADLINE_S,
        start_offset_s: DEFAULT_POPULATION_START_OFFSET_S,
        window_s: null,
      },
    });
  });
}

function wireEditHistoryControls(handlers: EditorHandlers): void {
  $("btnUndoEdit").addEventListener("click", async () => {
    if (!state.baseScenario || state.baseScenario.edits.length === 0) return;
    await handlers.tryScenario({
      ...state.baseScenario,
      edits: state.baseScenario.edits.slice(0, -1),
    });
  });
  $("btnClearEdits").addEventListener("click", async () => {
    if (!state.baseScenario) return;
    await handlers.tryScenario({ ...state.baseScenario, edits: [] });
  });
}

function wireScenarioImportExport(handlers: EditorHandlers): void {
  $("btnExportJson").addEventListener("click", () => {
    if (!state.baseScenario) return;
    const blob = new Blob([JSON.stringify(state.baseScenario, null, 2)], {
      type: "application/json",
    });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = `${state.baseScenario.name.toLowerCase().replace(/[^a-z0-9]+/g, "_")}_reproducible.json`;
    anchor.click();
    URL.revokeObjectURL(url);
  });

  $("btnImportJson").addEventListener("click", () => {
    $input("importJsonInput").click();
  });

  $input("importJsonInput").addEventListener("change", async (event) => {
    const input = eventTargetInput(event);
    const file = input.files?.[0];
    if (!file) return;
    try {
      if (file.size > MAX_IMPORT_BYTES) throw new Error("Scenario exceeds 2 MB.");
      const scenario = parseScenarioJson(await file.text());
      await handlers.tryScenario(scenario, () => {
        handlers.onImport();
        state.editCounter = Math.max(state.editCounter, scenario.edits.length);
        const select = $select("scenarioSelect");
        select.querySelector('option[value="imported"]')?.remove();
        const label = new Option(scenario.name, "imported", true, true);
        label.disabled = true;
        select.add(label);
        select.value = "imported";
      });
    } catch (error) {
      reportEditError(error);
    } finally {
      input.value = "";
    }
  });
}

export function wireEditorControls(handlers: EditorHandlers): void {
  wireEditorTabs();
  wireStationKindToggle();
  wireOutageForm(handlers);
  wireStationForm(handlers);
  wireLinkForm(handlers);
  wireOrbitForm(handlers);
  wireBodyForm(handlers);
  wirePopulationForm(handlers);
  wireEditHistoryControls(handlers);
  wireScenarioImportExport(handlers);
}
