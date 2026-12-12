// node --test electron/hotkeys.test.cjs
const test = require("node:test");
const assert = require("node:assert");
const hk = require("./hotkeys.cjs");

/** A stand-in for Electron's globalShortcut: some keys belong to another program. */
function fakeShortcuts(taken = []) {
  const held = new Map();
  return {
    held,
    register(acc, fn) {
      if (taken.includes(acc) || held.has(acc)) return false;
      held.set(acc, fn);
      return true;
    },
    unregister(acc) {
      held.delete(acc);
    },
    press(acc) {
      held.get(acc)?.();
    },
  };
}

test("the defaults are set, and each key does its job", () => {
  const sc = fakeShortcuts();
  const did = [];
  const h = hk.create(sc, { edit: () => did.push("edit"), hide: () => did.push("hide"), mute: () => did.push("mute"), deafen: () => did.push("deafen"), replay: () => did.push("replay") });
  assert.deepStrictEqual(h.refresh(), []);
  assert.deepStrictEqual([...sc.held.keys()].sort(), ["Alt+F10", "CommandOrControl+Shift+D", "CommandOrControl+Shift+H", "CommandOrControl+Shift+M", "CommandOrControl+Shift+O", "Shift+F1"]);
  sc.press("CommandOrControl+Shift+H");
  sc.press("Alt+F10");
  assert.deepStrictEqual(did, ["hide", "replay"]);
});

test("new keys replace the old ones live; missing ones go back to the default", () => {
  const sc = fakeShortcuts();
  const did = [];
  const h = hk.create(sc, { hide: () => did.push("hide"), mute: () => did.push("mute") });
  h.refresh();
  assert.deepStrictEqual(h.set({ hide: "Ctrl+Alt+H", mute: "F9", deafen: "" }), []);
  assert.ok(!sc.held.has("CommandOrControl+Shift+H"));
  assert.ok(sc.held.has("Ctrl+Alt+H") && sc.held.has("F9") && sc.held.has("CommandOrControl+Shift+O"));
  assert.ok(!sc.held.has("CommandOrControl+Shift+D"), "no key for deafen");
  sc.press("Ctrl+Alt+H");
  sc.press("F9");
  assert.deepStrictEqual(did, ["hide", "mute"]);
  assert.strictEqual(h.label("hide"), "Ctrl+Alt+H");
});

test("a key another program has, and two actions on one key, are reported", () => {
  const sc = fakeShortcuts(["Ctrl+Alt+X"]);
  const h = hk.create(sc, {});
  // Ctrl and CommandOrControl are the same key (off a Mac): the first action keeps it
  const failed = h.set({ edit: "Ctrl+Alt+X", hide: "CommandOrControl+Shift+M", mute: "Ctrl+Shift+M" });
  assert.ok(failed.includes("edit"), failed);
  assert.ok(failed.includes("mute"), failed);
  assert.ok(!failed.includes("hide"), failed);
  assert.deepStrictEqual(h.failed().sort(), failed.sort());
});

test("save a replay only while replay is on; paused while a key is recorded", () => {
  const sc = fakeShortcuts();
  let replayOn = false;
  const h = hk.create(sc, {}, (a) => a !== "replay" || replayOn);
  h.refresh();
  assert.ok(!sc.held.has("Alt+F10"));
  replayOn = true;
  h.refresh();
  assert.ok(sc.held.has("Alt+F10"));
  h.pause(true);
  assert.strictEqual(sc.held.size, 0);
  h.pause(false);
  assert.strictEqual(sc.held.size, 6);
});

test("the Llamble key is only taken while a game is full screen", () => {
  const sc = fakeShortcuts();
  let full = false;
  let opened = 0;
  const h = hk.create(sc, { llamble: () => opened++ }, (a) => a !== "llamble" || full);
  h.refresh();
  assert.ok(!sc.held.has("Shift+F1"), "free for other programs while nothing is full screen");
  full = true;
  h.refresh();
  sc.press("Shift+F1");
  assert.strictEqual(opened, 1);
  assert.strictEqual(h.label("llamble"), "Shift+F1");
  full = false;
  h.refresh();
  assert.ok(!sc.held.has("Shift+F1"));
});

test("only accelerator-looking strings get through", () => {
  assert.strictEqual(hk.clean("Ctrl+Shift+H"), "Ctrl+Shift+H");
  assert.strictEqual(hk.clean(""), "");
  assert.strictEqual(hk.clean("Ctrl+<script>"), null);
  assert.strictEqual(hk.normalize("CommandOrControl+Shift+H", false), hk.normalize("Shift+Control+h", false));
  const sc = fakeShortcuts();
  const h = hk.create(sc, {});
  h.set({ hide: "x".repeat(200) });
  assert.strictEqual(h.keys().hide, hk.DEFAULTS.hide);
});
