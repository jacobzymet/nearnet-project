import { POLICY_LABELS, renderCdfChart } from "./charts";
import {
  $,
  $canvas,
  $select,
  $tbody,
  rowSelection,
  el,
  optionalElement,
} from "./dom";
import { policyColorClass } from "./palette";
import { fmtBytes, fmtSec, getActivePolicy, state } from "./state";
import { renderRequestList } from "./workbenchRequests";

const bindSelection = rowSelection("tr[data-pol]");


function buildPolicyRow(
  policyName: string,
  colorClass: string,
  values: {
    label: string;
    deliveryRate: number;
    within60sRate: number;
    within3600sRate: number;
    cacheHits: number;
    p50: string;
    linkMb: number;
    peakBacklog: string;
  },
  isSelected: boolean
): HTMLTableRowElement {
  const row = el("tr", {
    className: isSelected ? "is-selected" : undefined,
    attrs: { tabindex: "0" },
  });
  row.dataset.pol = policyName;
  if (isSelected) row.setAttribute("aria-current", "true");

  const policyCell = el("td");
  const tag = el("span", { className: "nn-policy-tag" });
  tag.append(
    el("i", { className: `nn-policy-dot ${colorClass}` }),
    values.label
  );
  policyCell.append(tag);
  row.append(
    policyCell,
    el("td", { className: "nn-mono text-end", text: `${(values.deliveryRate * 100).toFixed(1)}%` }),
    el("td", { className: "nn-mono text-end", text: `${(values.within60sRate * 100).toFixed(1)}%` }),
    el("td", { className: "nn-mono text-end", text: `${(values.within3600sRate * 100).toFixed(1)}%` }),
    el("td", { className: "nn-mono text-end", text: String(values.cacheHits) }),
    el("td", { className: "nn-mono text-end", text: values.p50 }),
    el("td", { className: "nn-mono text-end", text: values.linkMb.toFixed(1) }),
    el("td", { className: "nn-mono text-end", text: values.peakBacklog })
  );
  return row;
}

export function renderPolicyCharts(): void {
  if (!state.sim) return;
  renderCdfChart($canvas("chartCdf"), state.sim.policies, state.activePolicyName);
  updateChartSummaries();
}

export function refreshPolicyUI(onRender: () => void): void {
  if (!state.sim) return;
  const active = getActivePolicy();
  const scenario = state.sim.scenario;
  const editsLength = state.baseScenario?.edits.length ?? 0;

  $("scenarioName").textContent = scenario.name;
  $("scenarioMetaBanner").textContent =
    `${POLICY_LABELS[state.activePolicyName] ?? state.activePolicyName} · Epoch ${scenario.epoch_iso.slice(0, 10)} · ` +
    `${state.sim.contacts.length} contacts${editsLength > 0 ? ` · ${editsLength} schedule edits` : ""}`;
  const railContacts = optionalElement("railContacts");
  const railMeta = optionalElement("railScenarioMeta");
  if (railContacts) railContacts.textContent = String(state.sim.contacts.length);
  if (railMeta) {
    railMeta.textContent =
      `${scenario.epoch_iso.slice(0, 10)} · Seed ${scenario.seed}` +
      `${editsLength > 0 ? ` · ${editsLength} edits` : ""}`;
  }
  $("workloadSummaryLine").textContent =
    `${POLICY_LABELS[state.activePolicyName] ?? state.activePolicyName} · ${active?.summary.total_requests ?? 0} requests across ${scenario.populations.length} ` +
    `population${scenario.populations.length === 1 ? "" : "s"} · Seed ${scenario.seed}`;
  $("queueChartPolicyLabel").textContent =
    POLICY_LABELS[state.activePolicyName] ?? state.activePolicyName;
  $("eventCountBadge").textContent = String(active?.events.length ?? 0);

  if (active) {
    const summary = active.summary;
    $("statDelivery").textContent = `${(summary.delivery_rate * 100).toFixed(1)}%`;
    $("statP50").textContent = fmtSec(summary.conditional_p50_s);
    $("statCacheHits").textContent = String(summary.cache_hits);
    $("statBytes").textContent = fmtBytes(summary.total_link_bytes);
  }

  const tbody = $tbody("policyTableBody");
  bindSelection(tbody, (row) => {
    const hadFocus = document.activeElement === row;
    const policies = state.sim?.policies ?? [];
    const policyName = row.dataset.pol ?? policies[0]?.policy ?? state.activePolicyName;
    state.activePolicyName = policyName;
    $select("policySelect").value = state.activePolicyName;
    refreshPolicyUI(onRender);
    if (hadFocus) {
      const rows = Array.from(
        tbody.querySelectorAll<HTMLTableRowElement>("tr[data-pol]")
      );
      const selected = rows.find((candidate) => candidate.dataset.pol === state.activePolicyName);
      selected?.focus();
    }
    onRender();
  });
  const rows = state.sim.policies.map((policy) => {
    const summary = policy.summary;
    return buildPolicyRow(
      policy.policy,
      policyColorClass(policy.policy),
      {
        label: POLICY_LABELS[policy.policy] ?? policy.policy,
        deliveryRate: summary.delivery_rate,
        within60sRate: summary.within_60s_rate,
        within3600sRate: summary.within_3600s_rate,
        cacheHits: summary.cache_hits,
        p50: fmtSec(summary.conditional_p50_s),
        linkMb: summary.total_link_bytes / (1000 * 1000),
        peakBacklog: fmtSec(summary.max_queue_backlog_s),
      },
      policy.policy === state.activePolicyName
    );
  });
  tbody.replaceChildren(...rows);

  renderPolicyCharts();
  renderRequestList(onRender);
}

function updateChartSummaries(): void {
  if (!state.sim) return;
  const cdfSummary = optionalElement("cdfSummary");
  if (cdfSummary) {
    const parts = state.sim.policies.map((policy) => {
      const summary = policy.summary;
      const label = POLICY_LABELS[policy.policy] ?? policy.policy;
      return `${label} ${(summary.within_1s_rate * 100).toFixed(1)}% / ${(summary.within_60s_rate * 100).toFixed(1)}% / ${(summary.within_3600s_rate * 100).toFixed(1)}%`;
    });
    cdfSummary.textContent = `Completion by 1 s / 60 s / 1 h: ${parts.join("; ")}.`;
  }

  const active = getActivePolicy();
  const queueSummary = optionalElement("queueSummary");
  if (queueSummary) {
    if (active) {
      const label = POLICY_LABELS[active.policy] ?? active.policy;
      queueSummary.textContent =
        `${label}: mean contact wait ${fmtSec(active.summary.mean_contact_wait_s)}, ` +
        `mean queue wait ${fmtSec(active.summary.mean_queue_wait_s)}, ` +
        `peak transmitter backlog ${fmtSec(active.summary.max_queue_backlog_s)}.`;
    } else {
      queueSummary.textContent = "";
    }
  }

  const queueCanvas = optionalElement("chartQueue");
  if (queueCanvas && active) {
    const label = POLICY_LABELS[active.policy] ?? active.policy;
    queueCanvas.setAttribute(
      "aria-label",
      `Finite-rate link queue backlog over time for ${label}`
    );
  }
}
