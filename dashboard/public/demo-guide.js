// The .test sites only resolve in the disposable Firefox profile created by make demo.
const trigger = document.getElementById("browser-demo");
const guide = document.createElement("dialog");
guide.id = "demo-guide";
guide.setAttribute("aria-labelledby", "demo-title");
guide.innerHTML = `
  <form method="dialog"><button aria-label="Close">×</button></form>
  <h2 id="demo-title">Mars Field Browser</h2>
  <p>Open Mars Encyclopedia, disconnect the Earth link, then reload the page to see what Mars saved.</p>
  <img alt="Mars Field Browser home screen with simulated sites">
  <p>In a second terminal, run this command from the Nearnet folder.</p>
  <div><code>make demo</code><button type="button" id="copy-demo">Copy</button></div>
  <p>The demo opens in its own Firefox window. If it’s already running, switch to that window. The dashboard and demo run separate simulations.</p>
`;
// Keep the dialog inside the mobile sidebar's focus boundary.
trigger.after(guide);
// Escape dismisses only the topmost layer, leaving the mobile menu open.
guide.addEventListener("keydown", (event) => {
  if (event.key === "Escape") event.stopPropagation();
});
const copy = guide.querySelector("#copy-demo");
trigger.addEventListener("click", () => {
  const preview = guide.querySelector("img");
  if (!preview.src) preview.src = "/demo-preview.png";
  copy.textContent = "Copy";
  guide.showModal();
});
copy.addEventListener("click", async () => {
  const command = guide.querySelector("code");
  try {
    await navigator.clipboard.writeText(command.textContent);
    copy.textContent = "Copied";
  } catch {
    window.getSelection().selectAllChildren(command);
    copy.textContent = "Copy manually";
  }
});
