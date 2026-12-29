import {
  $,
  $button,
  $input,
  $select,
  eventTargetValue,
  optionalElement,
} from "./dom";
import { state, type ViewTab } from "./state";
import { wireTabList } from "./tabs";
import type { Scenario, SimulationOutput } from "./types";
import { formatDurationUs } from "./view2d";

export interface FrameStats {
  activeLinks: number;
  downLinks: number;
  inFlight: number;
}

const MIN_STEP_US = 60_000_000;
const STEP_DIVISIONS = 48;

export function stepSizeUs(sim: SimulationOutput): number {
  return Math.max(MIN_STEP_US, Math.floor(sim.duration_us / STEP_DIVISIONS));
}

let kickAnimation: (() => void) | null = null;

export function populateFocusDropdown(scenario: Scenario): void {
  const focusSel = $select("focusSelect");
  const previousFocus = focusSel.value || "system";
  focusSel.replaceChildren();
  focusSel.add(new Option("Focus: System", "system"));
  for (const body of scenario.bodies) focusSel.add(new Option(body.name, body.id));
  for (const station of scenario.stations) {
    focusSel.add(new Option(station.name, station.id));
  }
  if (Array.from(focusSel.options).some((option) => option.value === previousFocus)) {
    focusSel.value = previousFocus;
  }
}

export function syncScrubberBounds(sim: SimulationOutput): void {
  const scrubber = $input("timeScrubber");
  scrubber.max = String(Math.max(1, Math.floor(sim.duration_us / 1_000_000)));
  scrubber.value = String(Math.floor(state.simTimeUs / 1_000_000));
}

export function updateHudAndReadout(sim: SimulationOutput, stats: FrameStats): void {
  $("hudClock").textContent = `T+${formatDurationUs(state.simTimeUs)}`;
  $("hudActiveLinks").textContent = String(stats.activeLinks);
  $("hudDownLinks").textContent = String(stats.downLinks);
  $("hudInFlight").textContent = String(stats.inFlight);

  const railActive = optionalElement("railActiveLinks");
  const railDown = optionalElement("railDownLinks");
  const railFlight = optionalElement("railInFlight");
  if (railActive) railActive.textContent = String(stats.activeLinks);
  if (railDown) railDown.textContent = String(stats.downLinks);
  if (railFlight) railFlight.textContent = String(stats.inFlight);

  $("timeReadout").textContent =
    `${formatDurationUs(state.simTimeUs)} / ${formatDurationUs(sim.duration_us)}`;
  $input("timeScrubber").value = String(Math.floor(state.simTimeUs / 1_000_000));
}

export function setPlaying(nextPlaying: boolean): void {
  const changed = state.playing !== nextPlaying;
  state.playing = nextPlaying;
  const button = $button("btnPlayPause");
  button.textContent = nextPlaying ? "Pause" : "Play";
  button.setAttribute("aria-pressed", String(nextPlaying));
  if (nextPlaying && changed) kickAnimation?.();
}

function setActiveViewTab(tab: ViewTab, onRender: () => void): void {
  state.activeViewTab = tab;
  const tab3d = $button("tabBtn3d");
  const tab2d = $button("tabBtn2d");
  const panel3d = $("panel3d");
  const panel2d = $("panel2d");
  const is3d = tab === "3d";

  tab3d.classList.toggle("is-active", is3d);
  tab3d.setAttribute("aria-selected", String(is3d));
  tab3d.tabIndex = is3d ? 0 : -1;
  tab2d.classList.toggle("is-active", !is3d);
  tab2d.setAttribute("aria-selected", String(!is3d));
  tab2d.tabIndex = is3d ? -1 : 0;
  panel3d.classList.toggle("d-none", !is3d);
  panel2d.classList.toggle("d-none", is3d);
  onRender();
}

export function wirePlaybackControls(onRender: () => void): void {
  const viewTabs = [$button("tabBtn3d"), $button("tabBtn2d")];
  wireTabList(viewTabs, (tab) => setActiveViewTab(tab.id === "tabBtn2d" ? "2d" : "3d", onRender));
  viewTabs.forEach((tab) => {
    tab.tabIndex = tab.getAttribute("aria-selected") === "true" ? 0 : -1;
  });

  $select("focusSelect").addEventListener("change", (event) => {
    state.renderer3d?.setFocus(eventTargetValue(event));
    onRender();
  });
  $("solarSection").addEventListener("click", () => {
    setPlaying(false);
    onRender();
    ($("solarDetail") as HTMLDialogElement).showModal();
  });
  const expand = $("btnExpand");
  expand.hidden = !document.fullscreenEnabled;
  expand.addEventListener("click", async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await $("secObservatory").requestFullscreen();
    } catch {
      $("hudSelection").textContent = "Full screen is unavailable in this browser.";
    }
  });
  document.addEventListener("fullscreenchange", () => {
    expand.title = document.fullscreenElement ? "Exit full screen" : "Full screen";
    expand.setAttribute("aria-label", expand.title);
    onRender();
  });
  $("btnOverhead").addEventListener("click", () => {
    state.renderer3d?.overhead();
    onRender();
  });
  for (const [id,key] of [["btnLabels","labelsOn"],["btnOrbits","orbitsOn"]] as const) {
    $(id).addEventListener("click", () => {
      const view = state.renderer3d;
      if (!view) return;
      view[key] = !view[key];
      $(id).setAttribute("aria-pressed",String(view[key]));
      onRender();
    });
  }
  $("btnScaleMode").addEventListener("click", () => {
    if (!state.renderer3d) return;
    const isLog = state.renderer3d.toggleScaleMode();
    $("btnScaleMode").textContent = isLog ? "Log Scale" : "Linear km";
    onRender();
  });
  $("btnZoomIn").addEventListener("click", () => {
    state.renderer3d?.adjustZoom(1.25);
    onRender();
  });
  $("btnZoomOut").addEventListener("click", () => {
    state.renderer3d?.adjustZoom(0.8);
    onRender();
  });
  $("btnResetCam").addEventListener("click", () => {
    state.renderer3d?.resetCamera();
    $select("focusSelect").value = "system";
    onRender();
  });

  $("btnPlayPause").addEventListener("click", () => {
    if (!state.playing && state.sim && state.simTimeUs >= state.sim.duration_us) state.simTimeUs = 0;
    setPlaying(!state.playing);
  });
  $("btnReplay").addEventListener("click", () => {
    state.simTimeUs = 0;
    setPlaying(true);
    onRender();
  });
  $("btnStepFwd").addEventListener("click", () => {
    if (!state.sim) return;
    setPlaying(false);
    const stepUs = stepSizeUs(state.sim);
    state.simTimeUs = Math.min(state.sim.duration_us, state.simTimeUs + stepUs);
    onRender();
  });
  $("btnStepBack").addEventListener("click", () => {
    if (!state.sim) return;
    setPlaying(false);
    const stepUs = stepSizeUs(state.sim);
    state.simTimeUs = Math.max(0, state.simTimeUs - stepUs);
    onRender();
  });
  $select("speedSelect").addEventListener("change", (event) => {
    state.speedMultiplier = Number(eventTargetValue(event));
  });
  $input("timeScrubber").addEventListener("input", (event) => {
    setPlaying(false);
    state.simTimeUs = Math.min(state.sim?.duration_us ?? 0, Number(eventTargetValue(event)) * 1_000_000);
    onRender();
  });
}

export function startAnimationLoop(onRender: () => void): void {
  let rafId = 0;
  let lastNow = performance.now();

  const tick = (nowMs: number): void => {
    rafId = 0;
    const dtSec = Math.min(0.1, Math.max(0, nowMs - lastNow) / 1000);
    lastNow = nowMs;

    if (state.playing && state.sim) {
      state.simTimeUs += Math.round(dtSec * state.speedMultiplier * 1_000_000);
      if (state.simTimeUs >= state.sim.duration_us) {
        state.simTimeUs = state.sim.duration_us;
        setPlaying(false);
      }
      onRender();
    }
    // Frames are scheduled only while playback is active; manual stepping and
    // scrubbing render on demand without a permanent animation loop.
    if (state.playing && state.sim) {
      rafId = requestAnimationFrame(tick);
    }
  };

  const kick = (): void => {
    if (rafId !== 0) return;
    lastNow = performance.now();
    rafId = requestAnimationFrame(tick);
  };

  kickAnimation = kick;
  if (state.playing && state.sim) kick();
}
