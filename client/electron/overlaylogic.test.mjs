// node --experimental-strip-types --test electron/overlaylogic.test.mjs
// The overlay's window-free rules (src/overlaylogic.ts): layouts per game, hotkeys, and what a
// full-screen game that draws the overlay itself is sent.
import test from "node:test";
import assert from "node:assert";
import * as L from "../src/overlaylogic.ts";

const base = {
  scale: 1,
  opacity: 0.9,
  widgets: { voice: { on: true, x: 0.01, y: 0.03 }, chat: { on: true, x: 0.01, y: 0.6 }, alerts: { on: true, x: 0.8, y: 0.03 } },
};

test("per-game layouts: off by default uses the default; a game's own layout only when on", () => {
  const game = "exe:eldenring";
  const own = { ...base, scale: 1.4, widgets: { ...base.widgets, chat: { on: false, x: 0.5, y: 0.5 } } };
  assert.deepStrictEqual(L.effectiveLayout(base, { [game]: own }, false, game), base);
  assert.deepStrictEqual(L.effectiveLayout(base, { [game]: own }, true, game), own);
  assert.deepStrictEqual(L.effectiveLayout(base, { [game]: own }, true, "exe:other"), base, "a game without one falls back");
  assert.deepStrictEqual(L.effectiveLayout(base, {}, true, null), base);
});

test("an edit goes to the game's layout (made from the default) and leaves the default alone", () => {
  const r = L.editLayout(base, {}, L.editTarget(true, "pkg:golf"), { widget: "voice", pos: { x: 0.4 } });
  assert.deepStrictEqual(r.base, base);
  assert.strictEqual(r.layouts["pkg:golf"].widgets.voice.x, 0.4);
  assert.strictEqual(r.layouts["pkg:golf"].widgets.voice.on, true);
  assert.strictEqual(r.layouts["pkg:golf"].widgets.chat.y, 0.6);
  // per-game off: edits change the default
  const d = L.editLayout(base, r.layouts, L.editTarget(false, "pkg:golf"), { opacity: 0.5 });
  assert.strictEqual(d.base.opacity, 0.5);
  assert.strictEqual(d.layouts["pkg:golf"].opacity, 0.9);
});

test("the game a layout is for: an open Llamble game first, else the detected PC game", () => {
  assert.deepStrictEqual(L.gameRef({ package: "golf", name: "Golf" }, { exe: "EldenRing", name: "ELDEN RING" }), { key: "pkg:golf", name: "Golf" });
  assert.deepStrictEqual(L.gameRef(null, { exe: "EldenRing", name: "ELDEN RING" }), { key: "exe:eldenring", name: "ELDEN RING" });
  assert.strictEqual(L.gameRef(null, undefined), null);
});

test("recording keys", () => {
  const ev = (code, m = {}) => ({ code, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, ...m });
  assert.strictEqual(L.acceleratorFromEvent(ev("KeyH", { ctrlKey: true, shiftKey: true })), "CommandOrControl+Shift+H");
  assert.strictEqual(L.acceleratorFromEvent(ev("F10", { altKey: true })), "Alt+F10");
  assert.strictEqual(L.acceleratorFromEvent(ev("F9")), "F9", "F keys may be on their own");
  assert.strictEqual(L.acceleratorFromEvent(ev("KeyH")), null, "a plain letter would go off while typing");
  assert.strictEqual(L.acceleratorFromEvent(ev("KeyH", { shiftKey: true })), null);
  assert.strictEqual(L.acceleratorFromEvent(ev("ShiftLeft", { shiftKey: true })), null, "only modifiers so far");
  assert.strictEqual(L.acceleratorFromEvent(ev("Numpad5", { ctrlKey: true })), "CommandOrControl+num5");
  assert.strictEqual(L.keyLabel("CommandOrControl+Shift+H"), "Ctrl+Shift+H");
  assert.strictEqual(L.keyLabel("CommandOrControl+num5"), "Ctrl+Num 5");
  assert.strictEqual(L.keyLabel(""), "No key");
});

test("clashes between the five keys", () => {
  const keys = { ...L.DEFAULT_KEYS, hide: "Ctrl+Shift+M" };
  const c = L.keyClashes(keys);
  assert.deepStrictEqual(c.hide, ["mute"]);
  assert.deepStrictEqual(c.mute, ["hide"]);
  assert.strictEqual(c.edit, undefined);
  assert.deepStrictEqual(L.keyClashes({ ...L.DEFAULT_KEYS, edit: "", hide: "" }), {}, "no key isn't a clash");
});

test("overlay data goes only to a native build running in its own full-screen window that has the layer", () => {
  const running = { native: { status: "running", standalone: true } };
  assert.strictEqual(L.gameOverlayWanted(running, true), true);
  assert.strictEqual(L.gameOverlayWanted(running, false), false, "the game didn't add the layer");
  assert.strictEqual(L.gameOverlayWanted({ native: { status: "running", standalone: false } }, true), false, "in Llamble's window");
  assert.strictEqual(L.gameOverlayWanted({ native: { status: "preparing", standalone: true } }, true), false);
  assert.strictEqual(L.gameOverlayWanted({}, true), false, "a web build");
  assert.strictEqual(L.gameOverlayWanted(null, true), false);
});

test("what the game gets", () => {
  const prefs = { enabled: true, when: "voice", voiceMode: "speaking", chatFade: 20, alertsFade: 8, keys: L.DEFAULT_KEYS };
  const m = L.gameOverlayPrefs(prefs, base, { hidden: true, editing: false, inVoice: false });
  assert.strictEqual(m.op, "overlay_prefs");
  assert.strictEqual(m.show, false, "voice only, not in voice");
  assert.strictEqual(m.hidden, true);
  assert.deepStrictEqual(m.keys, { hide: "Ctrl+Shift+H", edit: "Ctrl+Shift+O" });
  assert.deepStrictEqual(m.widgets.chat, { on: true, x: 0.01, y: 0.6 });
  assert.strictEqual(L.gameOverlayPrefs({ ...prefs, when: "always" }, base, { hidden: false, editing: true, inVoice: false }).show, true);

  const snap = {
    inVoice: true, channelName: "Hangout", muted: false, deafened: false, now: 10_000,
    people: [{ id: "1", name: "Maya", avatar: "/x.png", speaking: true, muted: false, deafened: false, screen: false, me: false }],
    chat: [{ id: "m1", author: "Kai", avatar: "/k.png", text: "gg", where: "#general", ts: 7_000 }],
    alerts: [],
  };
  const s = L.gameOverlaySnap(snap);
  assert.strictEqual(s.op, "overlay_snap");
  assert.strictEqual(s.chat[0].age_ms, 3000);
  assert.ok(!("avatar" in s.people[0]) && !("ts" in s.chat[0]), "no pictures or clock times");
  // only older: nothing new to send; a new line: send
  assert.ok(L.sameSnap(s, L.gameOverlaySnap({ ...snap, now: 12_000 })));
  assert.ok(!L.sameSnap(s, L.gameOverlaySnap({ ...snap, chat: [...snap.chat, { ...snap.chat[0], id: "m2" }] })));
  assert.ok(!L.sameSnap(null, s));
});
