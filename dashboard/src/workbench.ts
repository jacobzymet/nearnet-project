import { $, $select } from "./dom";
import { getActivePolicy } from "./state";
import { wireTabList } from "./tabs";
import { renderEventStream } from "./workbenchEvents";
import { renderRequestList } from "./workbenchRequests";
import { loadVerification } from "./workbenchValidation";

export { refreshPolicyUI, renderPolicyCharts } from "./workbenchPolicies";
export { renderEventStream } from "./workbenchEvents";
export { loadGeometryValidation, loadVerification } from "./workbenchValidation";

const WORKBENCH_PANES: Record<string, string> = {
  requests: "wbPaneRequests",
  events: "wbPaneEvents",
  geometry: "wbPaneGeometry",
  verify: "wbPaneVerify",
  study: "wbPaneStudy",
};

export function wireWorkbenchControls(onRender: () => void): void {
  const tabButtons = Array.from(
    document.querySelectorAll<HTMLButtonElement>("#workbenchTabs button[data-wb-tab]")
  );

  const activateTab = (button: HTMLButtonElement): void => {
    const target = button.dataset.wbTab ?? "requests";
    tabButtons.forEach((candidate) => {
      const isSelected = candidate === button;
      candidate.classList.toggle("active", isSelected);
      candidate.setAttribute("aria-selected", String(isSelected));
      candidate.tabIndex = isSelected ? 0 : -1;
    });
    for (const [key, paneId] of Object.entries(WORKBENCH_PANES)) {
      $(paneId).classList.toggle("d-none", key !== target);
    }
    if (target === "events") {
      renderEventStream(getActivePolicy(), onRender);
    }
    if (button.id) {
      document.querySelectorAll<HTMLAnchorElement>(".nn-rail-link").forEach((link) => {
        const active = link.dataset.jumpWb === button.id;
        link.classList.toggle("is-active", active);
        if (active) link.setAttribute("aria-current", "location");
        else link.removeAttribute("aria-current");
      });
    }
  };

  wireTabList(tabButtons, activateTab);
  tabButtons.forEach((button) => {
    button.tabIndex = button.getAttribute("aria-selected") === "true" ? 0 : -1;
  });

  $select("reqFilterStatus").addEventListener("change", () => {
    renderRequestList(onRender);
  });

  $("btnRunVerify").addEventListener("click", () => {
    void loadVerification();
  });
}
