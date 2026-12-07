// node --experimental-strip-types --test electron/backoff.test.mjs
// When dropped connections try again (src/backoff.ts): random, growing, capped, and never all at once.
import test from "node:test";
import assert from "node:assert";
import { Backoff } from "../src/backoff.ts";

const fixed = (r) => new Backoff({ random: () => r });

test("the first try is a random moment in 1-5 s, never instant", () => {
  assert.strictEqual(fixed(0).next(), 1000);
  assert.strictEqual(fixed(0.999999).next(), 5000);
  for (let i = 0; i < 500; i++) {
    const d = new Backoff().next();
    assert.ok(d >= 1000 && d <= 5000, d);
  }
});

test("each failed try can wait longer (full jitter), up to about a minute", () => {
  const b = fixed(0.999999);
  const waits = Array.from({ length: 10 }, () => b.next());
  assert.deepStrictEqual(waits, [5000, 10000, 20000, 40000, 60000, 60000, 60000, 60000, 60000, 60000]);
  // full jitter: the low end stays at 1 s however many tries
  const low = fixed(0);
  for (let i = 0; i < 10; i++) assert.strictEqual(low.next(), 1000);
  assert.strictEqual(new Backoff().ceiling(50), 60000, "huge try counts stay capped");
  for (let i = 0; i < 200; i++) {
    const r = new Backoff();
    for (let n = 0; n < 12; n++) {
      const d = r.next();
      assert.ok(d >= 1000 && d <= 60000, d);
    }
  }
});

test("a thousand clients dropped in the same second come back spread out", () => {
  const firsts = Array.from({ length: 1000 }, () => new Backoff().next());
  const perSecond = new Map();
  for (const d of firsts) perSecond.set(Math.floor(d / 1000), (perSecond.get(Math.floor(d / 1000)) || 0) + 1);
  assert.ok(perSecond.size >= 4, "spread over at least four seconds");
  assert.ok(Math.max(...perSecond.values()) < 400, "no second gets most of them");
  const restarts = Array.from({ length: 1000 }, () => new Backoff().restarting());
  const buckets = new Set(restarts.map((d) => Math.floor(d / 1000)));
  assert.ok(buckets.size >= 12, "a restart spreads over 2-15 s");
});

test("the server restarting: a random 2-15 s, or the moment it picked when that's in range", () => {
  assert.strictEqual(fixed(0).restarting(), 2000);
  assert.strictEqual(fixed(0.999999).restarting(), 15000);
  assert.strictEqual(fixed(0).restarting(7321), 7321);
  assert.strictEqual(fixed(0).restarting(500), 2000, "too soon: ours instead");
  assert.strictEqual(fixed(0).restarting(40000), 2000, "too late: ours instead");
  assert.strictEqual(fixed(0).restarting(NaN), 2000);
  // and if it isn't back by then, the tries after it keep growing
  const b = fixed(0.999999);
  b.restarting();
  assert.strictEqual(b.next(), 10000);
  assert.strictEqual(b.next(), 20000);
});

test("network back or app on screen: soon (0-2 s), without touching the count", () => {
  const b = fixed(0.999999);
  b.next();
  b.next();
  assert.strictEqual(b.soon(), 2000);
  assert.strictEqual(fixed(0).soon(), 0);
  assert.strictEqual(b.attempt, 2);
  for (let i = 0; i < 200; i++) {
    const d = new Backoff().soon();
    assert.ok(d >= 0 && d <= 2000, d);
  }
});

test("a stable connection starts the count over; one that drops right away doesn't", () => {
  const b = fixed(0.999999);
  b.next();
  b.next();
  b.next();
  assert.strictEqual(b.attempt, 3);
  // up for 5 s, then dropped: still backing off
  b.opened(1_000_000);
  b.closed(1_005_000);
  assert.strictEqual(b.attempt, 3);
  assert.strictEqual(b.next(), 40000);
  // up for a minute: the next drop is a fresh first try
  b.opened(2_000_000);
  b.closed(2_060_000);
  assert.strictEqual(b.attempt, 0);
  assert.strictEqual(b.next(), 5000);
  b.reset();
  assert.strictEqual(b.attempt, 0);
});

test("callers counting their own tries (voice's LiveKit reconnects) get the same timing", () => {
  const b = fixed(0.999999);
  assert.deepStrictEqual([0, 1, 2, 3, 4, 9].map((n) => b.delayFor(n)), [5000, 10000, 20000, 40000, 60000, 60000]);
  assert.strictEqual(fixed(0).delayFor(3), 1000);
});
