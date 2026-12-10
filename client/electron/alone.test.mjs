import test from "node:test";
import assert from "node:assert/strict";
import { ALONE_MS, NOT_ALONE, aloneStay, aloneStep } from "../src/alone.ts";

const M = 60_000;
// a real clock is never at 0 (since: 0 means "someone else is here")
const T = 1_700_000_000_000;

test("the notice goes up after five minutes alone and stays up", () => {
  let a = aloneStep(NOT_ALONE, "r1", 0, T + 0);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 0, T + ALONE_MS - 1);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 0, T + ALONE_MS);
  assert.equal(a.show, true);
  // hours later it's still there: nothing takes it down or leaves for them
  a = aloneStep(a, "r1", 0, T + 300 * M);
  assert.equal(a.show, true);
  assert.equal(a.room, "r1");
});

test("the wait starts when the last other person leaves", () => {
  let a = aloneStep(NOT_ALONE, "r1", 2, T + 0);
  a = aloneStep(a, "r1", 2, T + 30 * M);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 0, T + 30 * M);
  a = aloneStep(a, "r1", 0, T + 34 * M);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 0, T + 35 * M);
  assert.equal(a.show, true);
});

test("someone coming in takes the notice down, and being alone again starts over", () => {
  let a = aloneStep(aloneStep(NOT_ALONE, "r1", 0, T + 0), "r1", 0, T + 5 * M);
  assert.equal(a.show, true);
  a = aloneStep(a, "r1", 1, T + 6 * M);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 0, T + 7 * M);
  a = aloneStep(a, "r1", 0, T + 11 * M);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 0, T + 12 * M);
  assert.equal(a.show, true);
});

test("Stay: not asked again in this room, asked again in another", () => {
  let a = aloneStep(aloneStep(NOT_ALONE, "r1", 0, T + 0), "r1", 0, T + 5 * M);
  a = aloneStay(a);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 0, T + 60 * M);
  assert.equal(a.show, false);
  a = aloneStep(a, "r1", 1, T + 61 * M);
  a = aloneStep(a, "r1", 0, T + 62 * M);
  a = aloneStep(a, "r1", 0, T + 120 * M);
  assert.equal(a.show, false);
  a = aloneStep(a, "r2", 0, T + 120 * M);
  a = aloneStep(a, "r2", 0, T + 125 * M);
  assert.equal(a.show, true);
});

test("leaving the room clears it; DM and party calls (no room) never show it", () => {
  let a = aloneStep(aloneStep(NOT_ALONE, "r1", 0, T + 0), "r1", 0, T + 5 * M);
  a = aloneStep(a, null, 0, T + 6 * M);
  assert.deepEqual(a, NOT_ALONE);
  a = aloneStep(a, null, 0, T + 600 * M);
  assert.equal(a.show, false);
});

test("nothing changes, same object (no needless redraws)", () => {
  const a = aloneStep(NOT_ALONE, "r1", 3, T + 0);
  assert.equal(aloneStep(a, "r1", 3, T + M), a);
  const b = aloneStep(a, "r1", 0, T + M);
  assert.equal(aloneStep(b, "r1", 0, T + 2 * M), b);
});
