# Explore the architecture

Run `make dashboard` after [setup](../README.md#setup-and-command-reference). Choose **Architecture explorer** in the dashboard sidebar or open [the local explorer](http://127.0.0.1:8765/architecture). If an older server is already using that port, start `.venv/bin/python dashboard/server.py --port 8766` and open [the alternate address](http://127.0.0.1:8766/architecture).

## Try a question

| Choose | Watch for | Try next |
|---|---|---|
| Browsing | Follow a first visit to Earth, then select the repeat visit from the question menu. Where does the second trip end? | [Try the same page in Firefox](demo.md) |
| Archives | Choose the offline withdrawal. Step forward until the dashed link closes the path to Mars. Step back and see what the vault knew before reconnection. | [Inspect the trust checks](carriage.md) |
| Checkout | Follow an acknowledgment that never reaches the buyer. Earth can have a committed order while Mars still reports uncertainty. | [Read about lost acknowledgments](demo.md#lost-acknowledgments) |
| Routing | Follow a scheduled contact, then choose **Run a local comparison**. Compare the same read under four policies. | [Inspect a request timeline](follow-a-request.md#3-where-did-the-time-go) |
| Research | Trace a controlled input through a simulator to a result, table or paper figure. | [Find the recorded runs](../results/README.md) |

![Browsing map and component guide](../output/architecture/overview.png)

**Play** advances one step at a time. Choose a segment to jump, use the arrow buttons to go back or forward, or restart with ↺. Keyboard users can Tab to controls and activate buttons with Enter or Space. The speed setting changes reading time. Reduced motion keeps the highlighted path and omits moving markers.

Select any component to pause and highlight its connections. Use **Receives from** or **Sends to** to follow a neighbor. **Details** explains mechanisms and failure modes. **Source** links to code, documentation and verification on GitHub and identifies relevant functions where applicable. Those links need internet access and point to the main branch. The maps, playback and simulation work locally.

## What the explorer shows

- Each perspective has a distinct spatial structure: **Browsing**, **Archives**, and **Checkout** group components across **Mars**, **Relay**, and **Earth**; **Routing** pairs the orbital contact-window ribbon with the route solver; and **Research** lays out the reproducible experiment pipeline from inputs to outputs.
- The diagrams group related responsibilities. A node can be a process, an internal module or a data artifact. For example, carriage embeds peer networking and vault checks. The separate peer executable is also used in validation.
- Each question is an illustrative sequence. Arrows describe logical transfers or dependencies. The moving marker gives direction, not measured packet position. A dashed red connection indicates a blocked transfer or lost reply. The explorer never sends an order or changes the Firefox demo.
- **Run a local comparison** requests the bundled Earth–Mars scenario and runs the Rust orbital simulator using the dashboard API. It selects a cacheable read served locally under Cache + Contact Routing and matches its ID across the four outputs. Select **Inspect read** below the comparison to open the same request in the dashboard and inspect each hop. The numbers are simulation results. The comparison uses the original scenario independently of editor changes.
- Choose **Browser demo** in the header for a preview and the `make demo` command. Its network indicators use live timing events from the gateways and signed transfer links. The orbital model and the browser run separately.

## Maintain the explorer

1. Edit [architecture-data.js](../dashboard/public/architecture-data.js). A node has a stable ID, descriptions, a failure case and repository paths. Add an entry in `symbols` for a useful code entry point.
2. Add the ID exactly once to the appropriate wide and narrow grid layouts. A dot marks an empty cell. Keep connected nodes adjacent so an arrow never passes through a third component.
3. Give each directed relationship a stable key. A step uses that key, a description, optional state updates and an optional blocked flag. State is reconstructed through the selected step on every seek. Include at least one example for each relationship.
4. [The player](../dashboard/public/architecture.js) measures the laid-out buttons and draws the connectors. [Styles](../dashboard/public/architecture.css) control breakpoints and focus. No arbitrary file access is needed. The server exposes only the listed assets.
5. Run `make dashboard-test`. [Data checks](../dashboard/architecture_test.mjs) verify references, symbols, relationship coverage and state. [Firefox checks](../dashboard/smoke_test.py) traverse each scenario, exercise the local comparison and verify layouts. Review the resulting map visually as well.
