import Offcanvas from "bootstrap/js/dist/offcanvas";

import { renderQueueChart } from "./charts";
import {
  $,
  $canvas,
  $select,
  $tbody,
  MOBILE_BREAKPOINT_PX,
  eventTargetValue,
} from "./dom";
import {
  clearEditError,
  populateEditorDropdowns,
  renderEditLog,
  reportEditError,
  wireEditorControls,
  type ScenarioRunStatus,
} from "./editor";
import { computeFrameStats } from "./linkState";
import {
  populateFocusDropdown,
  startAnimationLoop,
  setPlaying,
  syncScrubberBounds,
  updateHudAndReadout,
  wirePlaybackControls,
} from "./playback";
import { OrbitalRenderer3D } from "./render3d";
import { fetchJson, getActivePolicy, prefersReducedMotion, setBackendState, state } from "./state";
import { loadStudy } from "./study";
import type { Scenario, ScenarioEdit, ScenarioEditPayload, SimulationOutput } from "./types";
import { parseScenario, parseScenarioList, parseSimulationOutput } from "./validation";
import { renderAccessible2DView } from "./view2d";
import {
  loadGeometryValidation,
  loadVerification,
  refreshPolicyUI,
  renderEventStream,
  renderPolicyCharts,
  wireWorkbenchControls,
} from "./workbench";

function renderCurrentFrame(): void {
  if (!state.sim) return;
  const active = getActivePolicy();
  const stats =
    state.activeViewTab === "3d" && state.renderer3d
      ? state.renderer3d.render(state.sim, active, state.simTimeUs)
      : computeFrameStats(state.sim, active, state.simTimeUs);

  updateHudAndReadout(state.sim, stats);
  renderQueueChart($canvas("chartQueue"), state.sim, active, state.simTimeUs);
  if (!$("wbPaneEvents").classList.contains("d-none")) {
    renderEventStream(active, renderCurrentFrame);
  }

  if (state.activeViewTab === "2d") {
    renderAccessible2DView(
      state.sim,
      state.simTimeUs,
      $("svg2dHost"),
      $("contactGanttHost"),
      $tbody("a11yLinkTableBody"),
      $("a11ySelectionBox")
    );
  }
}

let simRequestSeq = 0;
let simAbortController: AbortController | null = null;

async function runRustSimulation(
  scenario: Scenario,
  onCommit?: (sim: SimulationOutput) => void
): Promise<"applied" | "canceled"> {
  const reqSeq = ++simRequestSeq;
  simAbortController?.abort();
  const controller = new AbortController();
  simAbortController = controller;
  setBackendState(false, "Running simulation…");

  let rawSim: unknown;
  try {
    rawSim = await fetchJson("/api/simulate", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(scenario),
      signal: controller.signal,
    });
  } catch (error) {
    if (
      (error instanceof DOMException && error.name === "AbortError") ||
      reqSeq !== simRequestSeq
    ) {
      return "canceled";
    }
    throw error;
  }
  if (reqSeq !== simRequestSeq) return "canceled";
  const sim = parseSimulationOutput(rawSim);
  if (reqSeq !== simRequestSeq) return "canceled";

  $("simError").hidden = true;
  clearEditError();
  pendingEditScenario = null;
  state.baseScenario = scenario;
  state.sim = sim;
  onCommit?.(sim);
  state.simTimeUs = Math.min(state.simTimeUs, sim.duration_us);

  syncScrubberBounds(sim);
  setBackendState(true, `Ready (${sim.contacts.length} contacts)`);

  populateFocusDropdown(sim.scenario);
  state.renderer3d?.setFocus($select("focusSelect").value);
  populateEditorDropdowns(sim.scenario);
  renderEditLog(scenario.edits);
  refreshPolicyUI(renderCurrentFrame);
  renderCurrentFrame();
  return "applied";
}

let pendingEditScenario: Scenario | null = null;

async function tryScenario(
  scenario: Scenario,
  onCommit?: (sim: SimulationOutput) => void
): Promise<ScenarioRunStatus> {
  clearEditError();
  try {
    return await runRustSimulation(scenario, onCommit);
  } catch (error) {
    pendingEditScenario = null;
    reportEditError(error);
    return "error";
  }
}

async function appendEditAndSimulate(editPayload: ScenarioEditPayload): Promise<void> {
  const base = pendingEditScenario ?? state.baseScenario;
  if (!base) return;
  do {
    state.editCounter++;
  } while (base.edits.some(edit => edit.id === `edit_${state.editCounter}`));
  const edit: ScenarioEdit = {
    ...editPayload,
    id: `edit_${state.editCounter}`,
    recorded_at_iso: new Date().toISOString(),
  };
  const next: Scenario = {
    ...base,
    edits: [...base.edits, edit],
  };
  pendingEditScenario = next;
  await tryScenario(next);
}

function showSimulationError(error: unknown): void {
  const message = error instanceof Error ? error.message : String(error);
  const alert = $("simError");
  alert.textContent = state.sim
    ? `Could not load this simulation. Showing the previous results. ${message}`
    : `Could not load the simulator. ${message}`;
  alert.hidden = false;
  if (!state.sim) $("scenarioName").textContent = "No simulation loaded";
  setBackendState(false, "Simulation failed");
}

let activeFile = "";
let scenarioLoadSeq = 0;

function fallbackScenarioSelection(currentActiveFile: string, attemptedFile: string): string {
  return currentActiveFile || attemptedFile;
}

async function loadScenarioFile(file: string): Promise<void> {
  const select = $select("scenarioSelect");
  const loadSeq = ++scenarioLoadSeq;
  let expectedSeq = simRequestSeq;
  setPlaying(false);
  pendingEditScenario = null;
  select.disabled = true;
  clearEditError();
  try {
    const scenario = parseScenario(await fetchJson(`/api/scenario?file=${encodeURIComponent(file)}`));
    if (loadSeq !== scenarioLoadSeq || simRequestSeq !== expectedSeq) return;
    expectedSeq++;
    await runRustSimulation(scenario, () => {
      state.simTimeUs = 0;
      state.selectedRequestId = null;
      activeFile = file;
      select.querySelector('option[value="imported"]')?.remove();
      select.value = file;
      state.renderer3d?.resetCamera();
      $select("focusSelect").value = "system";
    });
  } catch (error) {
    if (loadSeq === scenarioLoadSeq && simRequestSeq === expectedSeq) {
      select.value = fallbackScenarioSelection(activeFile, file);
      showSimulationError(error);
    }
  } finally {
    if (loadSeq === scenarioLoadSeq) {
      select.value = fallbackScenarioSelection(activeFile, file);
      select.disabled = false;
    }
  }
}

function hideMobileSidebar(): void {
  if (window.innerWidth >= MOBILE_BREAKPOINT_PX) return;
  const sidebarElement = document.getElementById("sidebarNav");
  if (!sidebarElement || !sidebarElement.classList.contains("show")) return;
  Offcanvas.getOrCreateInstance(sidebarElement).hide();
}

function wireSidebarNavigation(): void {
  const railLinks = document.querySelectorAll<HTMLAnchorElement>("a.nn-rail-link");
  railLinks.forEach((link) => {
    link.addEventListener("click", (event) => {
      const targetId = link.dataset.railTarget;
      const workbenchTabId = link.dataset.jumpWb;
      railLinks.forEach((candidate) => candidate.classList.toggle("is-active", candidate === link));
      if (workbenchTabId) {
        document.getElementById(workbenchTabId)?.click();
      }
      if (targetId) {
        const section = document.getElementById(targetId);
        if (section) {
          event.preventDefault();
          section.scrollIntoView({
            behavior: prefersReducedMotion() ? "auto" : "smooth",
            block: "start",
          });
        }
      }
      hideMobileSidebar();
    });
  });

  // Keep the navigation in sync when readers scroll between sections.
  const syncRail = (): void => {
    const atBottom = window.scrollY + window.innerHeight >= document.documentElement.scrollHeight - 2;
    const section = atBottom || $("secWorkbench").getBoundingClientRect().top < window.innerHeight * 0.4
      ? "secWorkbench"
      : $("secComparison").getBoundingClientRect().top < window.innerHeight * 0.4
        ? "secComparison" : "secObservatory";
    const tab = document.querySelector("#workbenchTabs [aria-selected=true]")?.id;
    for (const link of railLinks) {
      const active = link.dataset.railTarget === section && (!link.dataset.jumpWb || link.dataset.jumpWb === tab);
      link.classList.toggle("is-active", active);
      if (active) link.setAttribute("aria-current", "location");
      else link.removeAttribute("aria-current");
    }
  };
  window.addEventListener("scroll", syncRail, { passive: true });
  window.addEventListener("resize", syncRail);
  syncRail();
  $("btnOpenEditor").addEventListener("click", hideMobileSidebar);
}

function wireTopBarControls(): void {
  $select("scenarioSelect").addEventListener("change", async (event) => {
    await loadScenarioFile(eventTargetValue(event));
  });
  $select("policySelect").addEventListener("change", (event) => {
    state.activePolicyName = eventTargetValue(event);
    refreshPolicyUI(renderCurrentFrame);
    renderCurrentFrame();
  });
  $("btnRunSim").addEventListener("click", async () => {
    if (!state.baseScenario) return;
    const status = await tryScenario(state.baseScenario);
    if (status === "error") {
      showSimulationError(new Error($("editError").textContent || "Simulation failed"));
    }
  });
}

async function init(): Promise<void> {
  let cameraFrame = 0;
  const redrawCamera = (): void => {
    if (cameraFrame || state.playing || state.activeViewTab !== "3d") return;
    cameraFrame = requestAnimationFrame(() => {
      cameraFrame = 0;
      if (state.sim && state.activeViewTab === "3d") {
        state.renderer3d?.render(state.sim, getActivePolicy(), state.simTimeUs);
      }
    });
  };
  state.renderer3d = new OrbitalRenderer3D($canvas("viewport3d"), redrawCamera, (hit) => {
    $("hudSelection").textContent = hit
      ? `${hit.name} · (${hit.posKm[0].toFixed(0)}, ${hit.posKm[1].toFixed(0)}, ${hit.posKm[2].toFixed(0)}) km`
      : "";
  });

  wireSidebarNavigation();
  wireTopBarControls();
  wirePlaybackControls(renderCurrentFrame);
  wireWorkbenchControls(renderCurrentFrame);
  wireEditorControls({
    tryScenario,
    appendEditAndSimulate,
    onImport: () => {
      activeFile = "imported";
      setPlaying(false);
      state.simTimeUs = 0;
      state.selectedRequestId = null;
      state.renderer3d?.resetCamera();
      $select("focusSelect").value = "system";
    },
  });

  const listResponse = parseScenarioList(await fetchJson("/api/scenarios"));
  const select = $select("scenarioSelect");
  select.replaceChildren();
  const shortNames: Record<string, string> = {
    "orbit_earth_mars.json": "Earth–Mars conjunction",
    "orbit_cislunar.json": "Cislunar gateway",
    "orbit_leo_mesh.json": "LEO–MEO mesh",
  };
  for (const scenario of listResponse) {
    const option = new Option(shortNames[scenario.file] ?? scenario.name, scenario.file);
    option.title = scenario.name;
    select.add(option);
  }

  if (!listResponse.length) throw new Error("No scenarios found.");
  const preferred = listResponse.find(scenario => scenario.file === "orbit_earth_mars.json") ?? listResponse[0];
  if (preferred) {
    select.value = preferred.file;
    await loadScenarioFile(preferred.file);
  }

  // The explorer compares a read from the unedited Earth–Mars workload.
  const read = /^#read-(\d+)$/.exec(location.hash);
  if (read && preferred?.file === "orbit_earth_mars.json") {
    const id = Number(read[1]);
    const row = document.querySelector<HTMLElement>(`#requestListBody tr[data-req-id="${id}"]`);
    if (row) {
      row.click();
      $("wbTabReq").click();
      $("requestDetailPane").scrollIntoView({block:"center"});
    }
  }

  void loadStudy();
  void loadGeometryValidation();
  void loadVerification();

  const redrawCharts = (): void => {
    if (!state.sim) return;
    renderPolicyCharts();
    renderCurrentFrame();
  };

  window.addEventListener("resize", redrawCharts);
  if (typeof ResizeObserver !== "undefined") {
    const observer = new ResizeObserver(redrawCharts);
    observer.observe($("panel3d"));
    observer.observe($canvas("chartCdf"));
  }

  startAnimationLoop(renderCurrentFrame);
}

void init().catch(showSimulationError);
