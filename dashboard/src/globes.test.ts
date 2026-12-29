import assert from "node:assert/strict";
import test from "node:test";
import { LruCache, eclipticNormalToBodyLatLon } from "./globes";

test("eclipticNormalToBodyLatLon is the exact inverse of Rust R_x(-ob) obliquity", () => {
  const ob = (23.44 * Math.PI) / 180;
  // Earth north pole in ecliptic J2000 is (0, +sin(ob), +cos(ob)) -> maps to +90 deg latitude.
  const north = eclipticNormalToBodyLatLon(0, Math.sin(ob), Math.cos(ob), 0, Math.cos(ob), Math.sin(ob));
  assert.ok(Math.abs(north.latRad - Math.PI / 2) < 1e-12);

  // Equatorial point at lon=90 deg is (0, +cos(ob), -sin(ob)) in ecliptic J2000 -> lat=0, lonUnit=0.75.
  const eq90 = eclipticNormalToBodyLatLon(0, Math.cos(ob), -Math.sin(ob), 0, Math.cos(ob), Math.sin(ob));
  assert.ok(Math.abs(eq90.latRad) < 1e-12);
  assert.ok(Math.abs(eq90.lonUnit - 0.75) < 1e-12);
});

test("LruCache retains active working set beyond 16 entries without full-cache thrash", () => {
  const cache = new LruCache<string, number>(32);
  for (let i = 0; i < 20; i++) {
    cache.set(`body:${i}`, i);
  }
  assert.equal(cache.size, 20);
  // Repeated traversal of 17 distinct keys never evicts any of them.
  for (let round = 0; round < 3; round++) {
    for (let i = 0; i < 17; i++) {
      assert.equal(cache.get(`body:${i}`), i);
    }
  }
  // Overflow evicts only the single least-recently-used key.
  const small = new LruCache<string, number>(2);
  small.set("a", 1);
  small.set("b", 2);
  assert.equal(small.get("a"), 1); // refresh 'a' so 'b' is LRU
  small.set("c", 3);
  assert.equal(small.get("a"), 1);
  assert.equal(small.get("b"), undefined);
  assert.equal(small.get("c"), 3);
});
