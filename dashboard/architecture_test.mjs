import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
const root = fileURLToPath(new URL("../", import.meta.url));
const source = readFileSync(
    new URL("./public/architecture-data.js", import.meta.url),
    "utf8",
);
const { nodes, views, scenarios, stateAt, symbols } = await import(
    "data:text/javascript;base64," + Buffer.from(source).toString("base64")
);
for (const [id, n] of Object.entries(nodes)) {
    for (const field of [
        "name",
        "plain",
        "technical",
        "failure",
        "source",
        "doc",
        "test",
    ])
        assert.ok(n[field], id + " " + field);
    for (const field of ["source", "doc", "test"])
        assert.ok(existsSync(resolve(root, n[field])), n[field]);
}
for (const v of Object.values(views))
    for (const [from, to, label] of Object.values(v.edges)) {
        assert.ok(nodes[from] && nodes[to] && label);
    }
for (const s of scenarios) {
    assert.ok(views[s.view]);
    assert.ok(s.steps.length > 1);
    for (const [i, step] of s.steps.entries()) {
        assert.ok(views[s.view].edges[step.edge]);
        assert.ok(step.text);
        assert.deepEqual(
            stateAt(s, i),
            Object.assign({}, ...s.steps.slice(0, i + 1).map((x) => x.state)),
        );
    }
}
const rev = scenarios.find((s) => s.title.includes("revoke"));
assert.equal(stateAt(rev, 3).Queue, "Waiting at Relay");
assert.equal(stateAt(rev, 4).Archive, "Revoked");
assert.equal(stateAt(rev, 0).Archive, "Available");

const covered = new Set();
for (const [name, v] of Object.entries(views)) {
    const ids = new Set(Object.values(v.edges).flatMap(([a, b]) => [a, b]));
    for (const id of ids) covered.add(id);
    for (const rows of [v.rows, v.narrow]) {
        const cells = rows
            .flatMap((row) => row.split(" "))
            .filter((id) => id !== ".");
        assert.equal(cells.length, ids.size, name);
        assert.deepEqual(new Set(cells), ids, name);
    }
    const tours = scenarios.filter((s) => s.view === name);
    assert.deepEqual(
        new Set(tours.flatMap((s) => s.steps.map((t) => t.edge))),
        new Set(Object.keys(v.edges)),
        name,
    );
}
assert.deepEqual(covered, new Set(Object.keys(nodes)));
const order = scenarios.find((s) => s.view === "Checkout");
assert.equal(stateAt(order, 3).Mars, "Uncertain");
assert.equal(stateAt(order, 9).Mars, "Confirmed");
assert.equal(stateAt(order, 3).Earth, "Committed");

for (const [id, symbol] of Object.entries(symbols)) {
    const code = readFileSync(resolve(root, nodes[id].source), "utf8");
    assert.ok(code.includes(symbol), id + " entry point " + symbol);
}
console.log("Architecture data, references and scenario state checks passed");
