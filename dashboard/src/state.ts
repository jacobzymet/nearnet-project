import { $, optionalElement } from "./dom";
import type { OrbitalRenderer3D } from "./render3d";
import type { PolicyRunResult, Scenario, SimulationOutput } from "./types";
import { isRecord } from "./validation";

export type ViewTab = "3d" | "2d";

export interface AppState {
  baseScenario: Scenario | null;
  sim: SimulationOutput | null;
  activePolicyName: string;
  selectedRequestId: number | null;
  playing: boolean;
  simTimeUs: number;
  speedMultiplier: number;
  activeViewTab: ViewTab;
  editCounter: number;
  renderer3d: OrbitalRenderer3D | null;
}

export const state: AppState = {
  baseScenario: null,
  sim: null,
  activePolicyName: "cache_cgr",
  selectedRequestId: null,
  playing: false,
  simTimeUs: 0,
  speedMultiplier: 1800,
  activeViewTab: "3d",
  editCounter: 0,
  renderer3d: null,
};

export class ApiRequestError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = "ApiRequestError";
    this.status = status;
  }
}

export function escapeHtml(value: unknown): string {
  return String(value ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

export function getActivePolicy(): PolicyRunResult | null {
  if (!state.sim) return null;
  return (
    state.sim.policies.find((policy) => policy.policy === state.activePolicyName) ??
    state.sim.policies[0] ??
    null
  );
}

export function fmtSec(s: number | null | undefined): string {
  if (s === null || s === undefined || !Number.isFinite(s)) return "∞";
  if (s > 0 && s < .001) return Math.round(s * 1e6) + " µs";
  if (s < 1) return `${(s * 1000).toFixed(1)} ms`;
  if (s < 60) return `${s.toFixed(1)} s`;
  if (s < 3600) return `${(s / 60).toFixed(1)} min`;
  return `${(s / 3600).toFixed(2)} h`;
}

export function fmtBytes(b: number): string {
  if (b < 1000) return `${b} B`;
  if (b < 1000 * 1000) return `${(b / 1000).toFixed(1)} KB`;
  return `${(b / (1000 * 1000)).toFixed(2)} MB`;
}

function errorMessageFromBody(text: string): string {
  try {
    const parsed: unknown = JSON.parse(text);
    if (isRecord(parsed) && typeof parsed.error === "string" && parsed.error.trim()) {
      return parsed.error.trim();
    }
  } catch {
    // Non-JSON bodies fall back to the raw (trimmed) response text.
  }
  const trimmed = text.trim();
  return trimmed || "Request failed";
}

export async function fetchJson(url: string, init?: RequestInit): Promise<unknown> {
  const response = await fetch(url, init);
  if (!response.ok) {
    const text = await response.text();
    throw new ApiRequestError(response.status, errorMessageFromBody(text));
  }
  const payload: unknown = await response.json();
  return payload;
}

export function stationLabel(id: string): string {
  const stations = state.sim?.scenario.stations ?? state.baseScenario?.stations;
  const match = stations?.find((station) => station.id === id);
  if (match?.name) return match.name;
  return id.replace(/_/g, " ");
}

export function shortStationLabel(id: string): string {
  const full = stationLabel(id);
  const paren = /\(([^)]+)\)/.exec(full);
  if (paren?.[1]) return paren[1];
  return full
    .replace(/^Sun-Earth\s+/i, "")
    .replace(/\s+Optical\s+Relay$/i, " Relay")
    .replace(/\s+Relay\s+Orbiter$/i, " Relay")
    .replace(/^DSN\s+/i, "");
}

export function humanizeStationIds(text: string): string {
  const stations = state.sim?.scenario.stations ?? state.baseScenario?.stations;
  if (!stations?.length) return text;
  let result = text;
  for (const station of stations) {
    if (!station.name || station.name === station.id) continue;
    const escaped = station.id.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    result = result.replace(new RegExp(`\\b${escaped}\\b`, "g"), station.name);
  }
  return result;
}

export function setBackendState(ready: boolean, summary: string): void {
  const dot = $("backendDot");
  dot.classList.toggle("is-ready", ready);
  dot.classList.toggle("is-loading", !ready);
  dot.title = summary;
  dot.setAttribute("aria-label", `Simulation status: ${summary}`);
  const statusText = optionalElement("backendStatusText");
  if (statusText) statusText.textContent = summary;
}
