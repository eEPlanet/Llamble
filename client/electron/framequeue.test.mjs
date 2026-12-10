// node --experimental-strip-types --test electron/framequeue.test.mjs
// What the app holds for a game until it says hello (src/framequeue.ts): a full snap is never
// dropped, and a game that just said hello starts from a full snap.
import test from "node:test";
import assert from "node:assert";
import { forFreshGame, hold, HOLD_MAX } from "../src/framequeue.ts";

const snap = (tick, full = false, stream = 0) => ({ op: "rt_snap", session: "s", tick, full, stream, d: {} });
const bin = (tick, full = false, stream = 0) => ({ rt: new ArrayBuffer(4), stream, reliable: false, full, from: 255, tick, session: "s" });

test("a full snap held for a game that's still loading is never dropped, however many come after it", () => {
  let q = [];
  q = hold(q, { op: "lobby", lobby: { id: "l" } });
  q = hold(q, { op: "start", session: "s" });
  q = hold(q, snap(1, true));
  for (let t = 2; t < 2000; t++) q = hold(q, snap(t));
  assert.ok(q.length <= HOLD_MAX);
  assert.ok(q.some((m) => m.op === "rt_snap" && m.full && m.tick === 1), "the full snap is still there");
  assert.deepStrictEqual(q.slice(0, 2).map((m) => m.op), ["lobby", "start"], "lobby events and start are kept");
  // binary snaps too
  let b = [bin(1, true)];
  for (let t = 2; t < 1000; t++) b = hold(b, bin(t));
  assert.ok(b.some((m) => m.full && m.tick === 1));
});

test("a newer full snap replaces the snaps before it on its stream only", () => {
  let q = [];
  for (let t = 1; t <= 5; t++) q = hold(q, snap(t));
  q = hold(q, snap(9, false, 1));
  q = hold(q, snap(6, true));
  assert.deepStrictEqual(q.map((m) => [m.stream, m.tick]), [[1, 9], [0, 6]]);
});

test("a game that says hello gets only usable snaps: from the newest full on, per stream", () => {
  const q = [{ op: "lobby" }, snap(1), snap(2), { op: "start", session: "s" }, snap(3, true), snap(4), { op: "rt_msg", d: {} }, snap(5, false, 2)];
  assert.deepStrictEqual(
    forFreshGame(q).map((m) => m.op + (m.tick ? m.tick : "")),
    ["lobby", "start", "rt_snap3", "rt_snap4", "rt_msg"],
    "snaps before any full one (and a stream with no full yet) are no use to a game that has nothing",
  );
});
