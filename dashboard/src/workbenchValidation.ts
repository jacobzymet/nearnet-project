import { $ } from "./dom";
import { logClientError, userFacingError } from "./errors";
import { escapeHtml, fetchJson } from "./state";
import { parseGeometryReport, parseVerificationReport } from "./validation";

export async function loadGeometryValidation(): Promise<void> {
  try {
    const geom = parseGeometryReport(await fetchJson("/api/geometry"));
    const badge = $("geomSummaryBadge");
    if (geom.summary.flagged_gt_5pct_count > 0) {
      badge.className = "nn-badge-err";
      badge.textContent = `${geom.summary.total_samples} samples · ${geom.summary.flagged_gt_5pct_count} flagged >5%`;
    } else {
      badge.className = "nn-badge-ok";
      badge.textContent = `${geom.summary.total_samples} samples · All ≤5%`;
    }

    $("geomProvenanceBox").innerHTML = `
      <div><strong>Osculating Elements Epoch:</strong> ${escapeHtml(geom.osculating_elements_epoch)} (JD ${escapeHtml(geom.epoch_jd)}) · <strong>Reference:</strong> ${escapeHtml(geom.reference_frame)} / ${escapeHtml(geom.reference_plane)}</div>
      <div class="nn-mono small mt-1">${escapeHtml(geom.environment.rustc_version)} · ${escapeHtml(geom.environment.python_version)}</div>
      <div class="mt-1">${escapeHtml(geom.summary.notes)}</div>
    `;

    $("geomTableBody").innerHTML = geom.comparisons
      .map(
        (comparison) => `<tr class="${comparison.flag_gt_5pct ? "nn-row-flagged" : ""}">
          <td class="fw-semibold">${escapeHtml(comparison.case)}</td>
          <td class="nn-mono">${escapeHtml(comparison.epoch_label.replace("A.D. ", "").slice(0, 11))}</td>
          <td class="nn-mono text-end">+${escapeHtml(comparison.t_days)}</td>
          <td class="nn-mono text-end">${escapeHtml(
            comparison.horizons_distance_km.toLocaleString(undefined, { maximumFractionDigits: 1 })
          )}</td>
          <td class="nn-mono text-end">${escapeHtml(
            comparison.nearnet_distance_km.toLocaleString(undefined, { maximumFractionDigits: 1 })
          )}</td>
          <td class="nn-mono text-end">${escapeHtml(comparison.horizons_light_s.toFixed(2))} / ${escapeHtml(comparison.nearnet_light_s.toFixed(2))}</td>
          <td class="nn-mono text-end">${escapeHtml(comparison.relative_position_error_pct.toFixed(3))}%</td>
          <td class="nn-mono text-end">${escapeHtml(comparison.relative_distance_error_pct.toFixed(3))}%</td>
          <td>${comparison.flag_gt_5pct ? `<span class="nn-badge-err">FLAG &gt;5%</span>` : `<span class="nn-badge-ok">OK</span>`}</td>
        </tr>`
      )
      .join("");
  } catch (error) {
    logClientError("geometry validation load failed", error);
    $("geomSummaryBadge").textContent = "Unavailable";
    $("geomProvenanceBox").textContent = `Could not load Horizons geometry validation: ${userFacingError(error, "request failed")}`;
  }
}

export async function loadVerification(): Promise<void> {
  const host = $("verifyHost");
  host.innerHTML = `<p class="text-muted mb-0">Running verification suite…</p>`;
  try {
    const report = parseVerificationReport(await fetchJson("/api/verify"));
    const summaryBanner = `
      <div class="nn-verify-item">
        <div class="mb-1"><span class="${report.passed ? "nn-badge-ok" : "nn-badge-err"}">${report.passed ? "ALL CHECKS PASSED" : "FAILED"}</span></div>
        <div class="nn-mono small fw-semibold">${escapeHtml(report.exhaustive_graphs_tested)} graphs · ${escapeHtml(report.exhaustive_queries_tested)} exhaustive queries</div>
        <div class="small text-muted mt-1">${escapeHtml(report.analytic_checks_passed)} exact 1-tick analytic checks verified against nearnet::arrival_us.</div>
      </div>
    `;
    const names: Record<string, string> = {
      analytic_single_hop_1tick: "Single hop timing",
      analytic_finite_rate_queue_1tick: "Finite-rate queue timing",
      exhaustive_small_routing_direct_vs_bruteforce: "Direct Live vs. exhaustive search",
      exhaustive_small_routing_cgr_vs_bruteforce: "Contact Routing vs. exhaustive search",
    };
    const items = report.checks
      .map(
        (check) => `<div class="nn-verify-item">
          <div class="d-flex justify-content-between align-items-center gap-2 mb-1">
            <span class="fw-semibold" title="${escapeHtml(check.name)}">${escapeHtml(names[check.name] ?? check.name.replace(/_/g, " "))}</span>
            <span class="${check.passed ? "nn-badge-ok" : "nn-badge-err"}">${check.passed ? "PASS" : "FAIL"}</span>
          </div>
          <div class="small text-muted">${escapeHtml(check.detail)}</div>
        </div>`
      )
      .join("");
    host.innerHTML = summaryBanner + items;
  } catch (error) {
    logClientError("verification load failed", error);
    host.textContent = `Could not load verification report: ${userFacingError(error, "request failed")}`;
  }
}
