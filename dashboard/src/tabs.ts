export function wireTabList(
  tabButtons: HTMLButtonElement[],
  onActivate: (tab: HTMLButtonElement) => void
): void {
  if (tabButtons.length === 0) return;

  tabButtons.forEach((tab, index) => {
    tab.addEventListener("click", () => onActivate(tab));
    tab.addEventListener("keydown", (event) => {
      let nextIndex: number | null = null;
      if (event.key === "ArrowRight" || event.key === "ArrowDown") {
        nextIndex = (index + 1) % tabButtons.length;
      } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
        nextIndex = (index - 1 + tabButtons.length) % tabButtons.length;
      } else if (event.key === "Home") {
        nextIndex = 0;
      } else if (event.key === "End") {
        nextIndex = tabButtons.length - 1;
      }
      if (nextIndex === null) return;
      event.preventDefault();
      const nextTab = tabButtons[nextIndex];
      if (!nextTab) return;
      nextTab.focus();
      onActivate(nextTab);
    });
  });
}
