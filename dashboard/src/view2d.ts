import { paths } from "./orbitPaths";
import { closestElement, isSvg, setCssPosition, setSvgAttrs, svgEl } from "./dom";
import { evaluateLinkStatus, partitionLinkDowntime } from "./linkState";
import { computeVisualPositions, placeLabelsWithoutOverlap } from "./sceneGeometry";
import { fmtSec, shortStationLabel, stationLabel } from "./state";
import type { LinkStatus } from "./linkState";
import type { SimulationOutput, TrajectorySeries } from "./types";

const SVG_WIDTH = 480;
const SVG_HEIGHT = 320;

interface LinkRowView {
  id: string;
  from: string;
  to: string;
  status: string;
  lightStr: string;
  rateStr: string;
  isUp: boolean;
  isOutage: boolean;
}

interface SvgNodeView {
  group: SVGGElement;
  leader: SVGLineElement;
  shape: SVGCircleElement | SVGRectElement;
  labelBg: SVGRectElement;
  labelText: SVGTextElement;
  isBody: boolean;
}

interface SvgSceneState {
  sim: SimulationOutput;
  svg: SVGSVGElement;
  links: Map<string, SVGLineElement>;
  mask: SVGCircleElement;
  orbits: Map<string,SVGPolylineElement>;
  nodes: Map<string, SvgNodeView>;
  selectedId?: string;
}

const svgStates = new WeakMap<HTMLElement, SvgSceneState>();
const svgListenerHosts = new WeakSet<HTMLElement>();

interface GanttState {
  sim: SimulationOutput;
  cursors: HTMLDivElement[];
}

const ganttStates = new WeakMap<HTMLElement, GanttState>();

interface LinkTableRowState {
  badge: HTMLSpanElement;
  light: HTMLTableCellElement;
  rate: HTMLTableCellElement;
  lastKey: string;
}

interface LinkTableState {
  sim: SimulationOutput;
  rows: Map<string, LinkTableRowState>;
}

const linkTableStates = new WeakMap<HTMLElement, LinkTableState>();

export function formatDurationUs(us: number): string {
  const totalSec = Math.max(0, Math.floor(us / 1_000_000));
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

function svgFillClass(trajectory: TrajectorySeries): string {
  if (trajectory.entity_type === "body") {
    switch (trajectory.id) {
      case "sun":
        return "nn-svg-fill-sun";
      case "earth":
        return "nn-svg-fill-earth";
      case "mars":
        return "nn-svg-fill-mars";
      default:
        return trajectory.id === "moon" ? "nn-svg-fill-moon" : "nn-svg-fill-body";
    }
  }
  if (trajectory.role === "authority") return "nn-svg-fill-authority";
  if (trajectory.role === "client") return "nn-svg-fill-client";
  return "nn-svg-fill-relay";
}

function linkBadgeClass(row: LinkRowView): string {
  if (row.isUp) return "nn-badge-ok";
  if (row.isOutage) return "nn-badge-err";
  return "nn-badge-warn";
}

function linkStrokeClass(row: LinkRowView): string {
  if (row.isUp) return "nn-svg-link-up";
  if (row.isOutage) return "nn-svg-link-outage";
  return "nn-svg-link-occluded";
}

function formatLinkReason(reason: string, isOutage: boolean): string {
  if (isOutage) {
    const detail = reason.startsWith("outage:") ? reason.slice(7).replace(/_/g, " ") : reason;
    return `Outage (${detail})`;
  }
  const sep = reason.indexOf(":");
  if (sep > 0) {
    const kind = reason.slice(0, sep);
    const body = reason.slice(sep + 1).replace(/_/g, " ");
    const capBody = body ? body[0]!.toUpperCase() + body.slice(1) : body;
    if (kind === "horizon") return `Horizon (${capBody})`;
    if (kind === "occluded") return `Occluded (${capBody})`;
    if (kind === "range") return `Out of range`;
  }
  return reason.replace(/_/g, " ");
}

function computeLinkRows(
  sim: SimulationOutput,
  statuses: Map<string, LinkStatus>
): LinkRowView[] {
  const rows: LinkRowView[] = [];
  for (const link of sim.scenario.links) {
    const status = statuses.get(link.id);
    if (status?.state === "up" && status.contact) {
      const contact = status.contact;
      rows.push({
        id: link.id,
        from: link.from,
        to: link.to,
        status: "Connected",
        lightStr: fmtSec(contact.light_us_mid / 1e6),
        rateStr: `${(contact.bps / 1e6).toFixed(2)} Mbps`,
        isUp: true,
        isOutage: false,
      });
    } else {
      const reason = status?.reason ?? "down";
      const isOutage = status?.state === "outage";
      rows.push({
        id: link.id,
        from: link.from,
        to: link.to,
        status: formatLinkReason(reason, isOutage),
        lightStr: "—",
        rateStr: "—",
        isUp: false,
        isOutage,
      });
    }
  }
  return rows;
}

function ensureSelectionListeners(host: HTMLElement, selectionBox: HTMLElement): void {
  if (svgListenerHosts.has(host)) return;
  svgListenerHosts.add(host);

  const showSelection = (node: Element): void => {
    const id = node.getAttribute("data-node-id") ?? "";
    const scene = svgStates.get(host);
    if (!scene) return;
    scene.selectedId = id;
    selectionBox.textContent = node.getAttribute("aria-label");
  };

  host.addEventListener("click", (event) => {
    const node = closestElement(event.target, ".nn-svg-node", isSvg);
    if (node) showSelection(node);
  });
  host.addEventListener("keydown", (event) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    const node = closestElement(event.target, ".nn-svg-node", isSvg);
    if (!node) return;
    event.preventDefault();
    showSelection(node);
  });
}

function buildSvgScene(host: HTMLElement, sim: SimulationOutput): SvgSceneState {
  const svg = svgEl("svg", {
    viewBox: `0 0 ${SVG_WIDTH} ${SVG_HEIGHT}`,
    width: "100%",
    height: "305",
    role: "group",
  });
  const title = svgEl("title");
  title.textContent = `2D Ecliptic Map: ${sim.scenario.name}`;
  const desc = svgEl("desc");
  desc.textContent =
    "Keyboard-accessible 2D orbital map showing bodies, stations, and live links.";
  svg.append(title,desc);
  const orbits = new Map<string,SVGPolylineElement>();
  for (const [id, points] of paths(sim, true)) {
    const line = svgEl("polyline",{
      class:"nn-svg-ring", points:points.map(([x,y])=>x+","+(-y)).join(" "),
      "vector-effect":"non-scaling-stroke"
    });
    orbits.set(id,line);
    svg.append(line);
  }
  const mask = svgEl("circle",{r:0,fill:"black"});
  const defs = svgEl("mask",{id:"solarGap",maskUnits:"userSpaceOnUse",x:0,y:0,width:SVG_WIDTH,height:SVG_HEIGHT});
  defs.append(svgEl("rect",{width:SVG_WIDTH,height:SVG_HEIGHT,fill:"white"}),mask);
  const network = svgEl("g",{mask:"url(#solarGap)"});
  svg.append(defs,network);

  const links = new Map<string, SVGLineElement>();
  for (const link of sim.scenario.links) {
    const line = svgEl("line", { class: "nn-svg-link is-hidden" });
    links.set(link.id, line);
    network.append(line);
  }

  const nodes = new Map<string, SvgNodeView>();
  for (const trajectory of sim.trajectories) {
    const group = svgEl("g", {
      class: "nn-svg-node",
      tabindex: "0",
      role: "button",
    });
    group.setAttribute("data-node-id", trajectory.id);
    const leader = svgEl("line", { class: "nn-svg-leader is-hidden" });
    const fillClass = svgFillClass(trajectory);
    const isBody = trajectory.entity_type === "body";
    const shape: SVGCircleElement | SVGRectElement = isBody
      ? svgEl("circle", { class: `nn-svg-node-outline ${fillClass}` })
      : svgEl("rect", { class: `nn-svg-node-outline ${fillClass}` });
    const labelBg = svgEl("rect", {
      class: "nn-svg-label-bg is-hidden",
      rx: "2.5",
      height: "16",
    });
    const labelText = svgEl("text", { class: "nn-svg-label-text is-hidden" });
    labelText.textContent = trajectory.name;
    group.append(leader, shape, labelBg, labelText);
    nodes.set(trajectory.id, { group, leader, shape, labelBg, labelText, isBody });
    svg.append(group);
  }

  host.replaceChildren(svg);
  return { sim, svg, links, nodes, mask, orbits };
}

function buildGantt(host: HTMLElement, sim: SimulationOutput): GanttState {
  const duration = Math.max(1, sim.duration_us);
  host.replaceChildren();
  const cursors: HTMLDivElement[] = [];

  for (const link of sim.scenario.links) {
    const row = document.createElement("div");
    row.className = "nn-gantt-row";

    const linkName = `${stationLabel(link.from)} ${link.bidirectional ? "↔" : "→"} ${stationLabel(link.to)}`;
    const shortName = `${shortStationLabel(link.from)} ${link.bidirectional ? "↔" : "→"} ${shortStationLabel(link.to)}`;
    const label = document.createElement("span");
    label.className = "small text-truncate";
    label.title = `${linkName} (${link.id})`;
    label.textContent = shortName;

    const track = document.createElement("div");
    track.className = "nn-waterfall-track";
    track.setAttribute("role", "img");

    const upSegs = sim.contacts.filter(
      (contact) => contact.link_id === link.id && contact.from === link.from
    );
    const downtime = partitionLinkDowntime(sim.down_intervals, link.id, link.from);
    for (const contact of upSegs) {
      const left = (contact.start_us / duration) * 100;
      const width = ((contact.end_us - contact.start_us) / duration) * 100;
      const segment = document.createElement("div");
      segment.className = "nn-wf-seg nn-wf-seg-up";
      setCssPosition(segment, "--nn-left", `${left.toFixed(6)}%`);
      setCssPosition(segment, "--nn-width", `${width.toFixed(6)}%`);
      segment.title = `UP ${formatDurationUs(contact.start_us)}–${formatDurationUs(contact.end_us)} (light ${fmtSec(contact.light_us_mid / 1e6)})`;
      track.append(segment);
    }
    for (const outage of downtime.outageOnly) {
      const left = (outage.start_us / duration) * 100;
      const width = ((outage.end_us - outage.start_us) / duration) * 100;
      const segment = document.createElement("div");
      segment.className = "nn-wf-seg nn-wf-seg-outage";
      setCssPosition(segment, "--nn-left", `${left.toFixed(6)}%`);
      setCssPosition(segment, "--nn-width", `${width.toFixed(6)}%`);
      segment.title = `Outage only ${formatDurationUs(outage.start_us)}–${formatDurationUs(outage.end_us)}`;
      track.append(segment);
    }
    for (const overlap of downtime.outageOverlap) {
      const left = (overlap.start_us / duration) * 100;
      const width = ((overlap.end_us - overlap.start_us) / duration) * 100;
      const segment = document.createElement("div");
      segment.className = "nn-wf-seg nn-wf-seg-outage-overlap";
      setCssPosition(segment, "--nn-left", `${left.toFixed(6)}%`);
      setCssPosition(segment, "--nn-width", `${width.toFixed(6)}%`);
      segment.title = `Outage overlapping geometric block ${formatDurationUs(overlap.start_us)}–${formatDurationUs(overlap.end_us)}`;
      track.append(segment);
    }

    track.setAttribute("aria-label", [link.id, ...Array.from(track.children, seg => seg.getAttribute("title"))].join(", "));
    const cursor = document.createElement("div");
    cursor.className = "nn-gantt-cursor";
    track.append(cursor);
    cursors.push(cursor);

    row.append(label, track);
    host.append(row);
  }
  const axis = document.createElement("div");
  axis.className = "nn-gantt-row";
  const ticks = document.createElement("div");
  ticks.className = "nn-time-axis";
  for (const fraction of [0, 0.5, 1]) {
    const tick = document.createElement("span");
    tick.textContent = formatDurationUs(duration * fraction);
    ticks.append(tick);
  }
  axis.append(document.createElement("span"), ticks);
  host.append(axis);
  return { sim, cursors };
}

function updateGantt(host: HTMLElement, sim: SimulationOutput, tUs: number): void {
  let state = ganttStates.get(host);
  if (!state || state.sim !== sim) {
    state = buildGantt(host, sim);
    ganttStates.set(host, state);
  }
  const duration = Math.max(1, sim.duration_us);
  const cursorPct = Math.min(100, Math.max(0, (tUs / duration) * 100));
  const cursorValue = `${cursorPct.toFixed(2)}%`;
  for (const cursor of state.cursors) {
    setCssPosition(cursor, "--nn-left", cursorValue);
  }
}

function updateLinkTable(host: HTMLElement, sim: SimulationOutput, rows: LinkRowView[]): void {
  let state = linkTableStates.get(host);
  if (!state || state.sim !== sim) {
    host.replaceChildren();
    const rowStates = new Map<string, LinkTableRowState>();
    for (const link of sim.scenario.links) {
      const tr = document.createElement("tr");
      const idCell = document.createElement("td");
      idCell.title = link.id;
      idCell.textContent = `${stationLabel(link.from)} ${link.bidirectional ? "↔" : "→"} ${stationLabel(link.to)}`;
      const stateCell = document.createElement("td");
      const badge = document.createElement("span");
      badge.className = "nn-badge-neutral";
      stateCell.append(badge);
      const lightCell = document.createElement("td");
      lightCell.className = "nn-mono text-end";
      const rateCell = document.createElement("td");
      rateCell.className = "nn-mono text-end";
      tr.append(idCell, stateCell, lightCell, rateCell);
      host.append(tr);
      rowStates.set(link.id, { badge, light: lightCell, rate: rateCell, lastKey: "" });
    }
    state = { sim, rows: rowStates };
    linkTableStates.set(host, state);
  }

  for (const row of rows) {
    const rowState = state.rows.get(row.id);
    if (!rowState) continue;
    const key = `${row.isUp}|${row.isOutage}|${row.status}|${row.lightStr}|${row.rateStr}`;
    if (rowState.lastKey === key) continue;
    rowState.lastKey = key;
    rowState.badge.className = linkBadgeClass(row);
    rowState.badge.textContent = row.status;
    rowState.light.textContent = row.lightStr;
    rowState.rate.textContent = row.rateStr;
  }
}

export function renderAccessible2DView(
  sim: SimulationOutput,
  tUs: number,
  svgHost: HTMLElement,
  ganttHost: HTMLElement,
  linkTableBody: HTMLElement,
  selectionBox: HTMLElement
): void {
  ensureSelectionListeners(svgHost, selectionBox);
  let scene = svgStates.get(svgHost);
  if (!scene || scene.sim !== sim) {
    scene = buildSvgScene(svgHost, sim);
    svgStates.set(svgHost, scene);
    selectionBox.textContent = "Select a body or station to inspect its coordinates.";
  }

  scene.svg.setAttribute(
    "aria-label",
    `2D top-down ecliptic projection of ${sim.scenario.name} at T+${formatDurationUs(tUs)}`
  );

  const visPos = computeVisualPositions(sim, tUs, true);
  const rawPos = computeVisualPositions(sim, tUs, false);

  let maxR = 1e-6;
  for (const position of visPos.values()) {
    maxR = Math.max(maxR, Math.hypot(position[0], position[1]));
  }
  const cx = SVG_WIDTH / 2;
  const cy = SVG_HEIGHT / 2;
  const scale = (Math.min(SVG_WIDTH, SVG_HEIGHT) * 0.36) / maxR;
  const to2D = (position: [number, number, number]): [number, number] => [
    cx + position[0] * scale,
    cy - position[1] * scale,
  ];

  const statuses = evaluateLinkStatus(sim, tUs);
  const linkRows = computeLinkRows(sim, statuses);

  const nodeCoords = new Map<string, [number, number]>();
  const labelCandidates = sim.trajectories
    .map((trajectory) => {
      const visible = visPos.get(trajectory.id);
      if (!visible) return null;
      const [x, y] = to2D(visible);
      nodeCoords.set(trajectory.id, [x, y]);
      const radius =
        trajectory.entity_type === "body" ? (trajectory.id === "sun" ? 8 : 5.5) : 4.2;
      return {
        id: trajectory.id,
        text: trajectory.name,
        x,
        y,
        markerRadius: radius,
        priority: trajectory.entity_type === "body" ? 80 : 50,
        isBody: trajectory.entity_type === "body",
        isSelected: false,
        color: "",
      };
    })
    .filter((candidate): candidate is NonNullable<typeof candidate> => candidate !== null);

  const sun = nodeCoords.get("sun");
  if (sun) setSvgAttrs(scene.mask,{cx:String(sun[0]),cy:String(sun[1]),r:"14"});
  for (const t of sim.trajectories) {
    const line = scene.orbits.get(t.id);
    const parent = nodeCoords.get(t.parent ?? "");
    if(line && parent) line.setAttribute("transform","translate("+parent.join(" ")+") scale("+scale+")");
  }

  const placed = placeLabelsWithoutOverlap(
    labelCandidates,
    (text) => text.length * 5.8 + 4,
    { minX: 8, maxX: SVG_WIDTH - 8, minY: 10, maxY: SVG_HEIGHT - 10 }
  );
  const placedMap = new Map(placed.map((entry) => [entry.cand.id, entry]));

  for (const row of linkRows) {
    const line = scene.links.get(row.id);
    if (!line) continue;
    const start = nodeCoords.get(row.from);
    const end = nodeCoords.get(row.to);
    if (!start || !end) {
      line.classList.add("is-hidden");
      continue;
    }
    line.classList.remove("is-hidden");
    setSvgAttrs(line, {
      class: `nn-svg-link ${linkStrokeClass(row)}`,
      x1: start[0].toFixed(1),
      y1: start[1].toFixed(1),
      x2: end[0].toFixed(1),
      y2: end[1].toFixed(1),
    });
  }

  for (const trajectory of sim.trajectories) {
    const node = scene.nodes.get(trajectory.id);
    const coord = nodeCoords.get(trajectory.id);
    if (!node || !coord) {
      if (node) node.group.classList.add("is-hidden");
      continue;
    }
    node.group.classList.remove("is-hidden");
    const [x, y] = coord;
    const rawPosition = rawPos.get(trajectory.id) ?? [0, 0, 0];
    const radius =
      trajectory.entity_type === "body" ? (trajectory.id === "sun" ? 8 : 5.5) : 4.2;
    const placement = placedMap.get(trajectory.id);
    const aria = `${trajectory.name} (${trajectory.entity_type}) at X=${rawPosition[0].toFixed(0)} km, Y=${rawPosition[1].toFixed(0)} km, Z=${rawPosition[2].toFixed(0)} km`;
    if (scene.selectedId === trajectory.id && selectionBox.textContent !== aria) selectionBox.textContent = aria;
    if (node.group.getAttribute("aria-label") !== aria) {
      node.group.setAttribute("aria-label", aria);
    }

    if (placement && placement.displaced) {
      const ax = Math.max(placement.boxX, Math.min(placement.boxX + placement.boxW, x));
      const ay = Math.max(placement.boxY, Math.min(placement.boxY + placement.boxH, y));
      node.leader.classList.remove("is-hidden");
      setSvgAttrs(node.leader, {
        x1: x.toFixed(1),
        y1: y.toFixed(1),
        x2: ax.toFixed(1),
        y2: ay.toFixed(1),
      });
    } else {
      node.leader.classList.add("is-hidden");
    }

    if (node.isBody) {
      setSvgAttrs(node.shape, {
        cx: x.toFixed(1),
        cy: y.toFixed(1),
        r: radius,
      });
    } else {
      setSvgAttrs(node.shape, {
        x: (x - radius).toFixed(1),
        y: (y - radius).toFixed(1),
        width: (radius * 2).toFixed(1),
        height: (radius * 2).toFixed(1),
      });
    }

    if (placement) {
      node.labelBg.classList.remove("is-hidden");
      node.labelText.classList.remove("is-hidden");
      setSvgAttrs(node.labelBg, {
        x: placement.boxX.toFixed(1),
        y: placement.boxY.toFixed(1),
        width: placement.boxW.toFixed(1),
      });
      setSvgAttrs(node.labelText, {
        x: (placement.boxX + 4).toFixed(1),
        y: (placement.boxY + 11.5).toFixed(1),
      });
    } else {
      node.labelBg.classList.add("is-hidden");
      node.labelText.classList.add("is-hidden");
    }
  }

  updateGantt(ganttHost, sim, tUs);
  updateLinkTable(linkTableBody, sim, linkRows);
}
