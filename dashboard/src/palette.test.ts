import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import process from "node:process";
import test from "node:test";
import {
  PALETTE,
  PALETTE_TOKENS,
  bodyColor,
  policyColor,
  policyColorClass,
  roleColor,
  withAlpha,
} from "./palette";

test("withAlpha formats rgba values from six-digit hex colors", () => {
  assert.equal(withAlpha("#b64628", 0.78), "rgba(182, 70, 40, 0.78)");
  assert.equal(withAlpha("#0c1017", 0), "rgba(12, 16, 23, 0)");
  assert.throws(() => withAlpha("red", 0.5), /six-digit hex/);
  assert.throws(() => withAlpha("#ffffff", 1.5), /Alpha/);
});

test("policy and body palette lookups fall back safely", () => {
  assert.equal(policyColor("direct"), PALETTE.policyDirect);
  assert.equal(policyColor("unknown"), PALETTE.ink);
  assert.equal(policyColorClass("cache_cgr"), "nn-policy-fill-cache-cgr");
  assert.equal(policyColorClass("unknown"), "nn-policy-fill-other");
  assert.equal(bodyColor("mars"), PALETTE.bodyMars);
  assert.equal(bodyColor("phobos"), PALETTE.bodyMoon);
  assert.equal(roleColor("authority"), PALETTE.linkUp);
  assert.equal(roleColor("client"), PALETTE.roleClient);
  assert.equal(roleColor(null), PALETTE.roleRelay);
});

test("palette values stay in sync with styles/tokens.css", () => {
  const dashboardDir = process.env.NN_DASHBOARD_DIR ?? process.cwd();
  const css = readFileSync(resolve(dashboardDir, "src", "styles", "tokens.css"), "utf8");
  const cssTokens = new Map<string, string>();
  for (const match of css.matchAll(/(--nn-[a-z0-9-]+)\s*:\s*([^;]+);/g)) {
    const name = match[1];
    const value = match[2];
    if (name && value) cssTokens.set(name.trim(), value.trim().toLowerCase());
  }
  const paletteValues = new Map(Object.entries(PALETTE));
  for (const [key, tokenName] of Object.entries(PALETTE_TOKENS)) {
    const expected = paletteValues.get(key);
    assert.ok(expected, `Unknown palette key ${key}`);
    assert.ok(cssTokens.has(tokenName), `Missing CSS token ${tokenName}`);
    assert.equal(cssTokens.get(tokenName), expected);
  }
});
