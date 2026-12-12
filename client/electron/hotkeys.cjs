// The Windows app's hotkeys (Settings → Overlay & replay): move widgets, hide the overlay, mute,
// deafen, save a replay, and the Llamble panel over a full-screen game. They work while other apps (games) have the keyboard. The page sends
// all of them at once whenever one changes; they're set again live, and the page is told which
// couldn't be set (another program has that key, or two actions share one: the first keeps it).
// While a key is being recorded in Settings they're all off, so pressing one doesn't set it off.
//
// Plain Node with the shortcut API handed in, so it can be tested with
// `node --test electron/hotkeys.test.cjs`.

const ACTIONS = ["edit", "hide", "mute", "deafen", "replay", "llamble"];
const DEFAULTS = {
  edit: "CommandOrControl+Shift+O",
  hide: "CommandOrControl+Shift+H",
  mute: "CommandOrControl+Shift+M",
  deafen: "CommandOrControl+Shift+D",
  replay: "Alt+F10",
  // back to Llamble from a full-screen game (only taken while the window is full screen)
  llamble: "Shift+F1",
};

/** The same key however it's written (Ctrl and CommandOrControl are one key off a Mac). */
function normalize(acc, mac = process.platform === "darwin") {
  if (!acc) return "";
  const parts = String(acc).split("+").map((p) => p.toLowerCase());
  const key = parts.pop();
  const mods = new Set(parts.map((p) => {
    if (p === "commandorcontrol" || p === "cmdorctrl") return mac ? "cmd" : "ctrl";
    if (p === "control") return "ctrl";
    if (p === "command" || p === "cmd" || p === "meta" || p === "super") return mac ? "cmd" : "super";
    if (p === "option") return "alt";
    return p;
  }));
  return [...["ctrl", "cmd", "super", "alt", "shift"].filter((m) => mods.has(m)), key].join("+");
}

/** Only things that look like accelerators get near the system ("" = no key). */
function clean(acc) {
  const s = String(acc == null ? "" : acc).trim();
  if (!s) return "";
  if (s.length > 60 || !/^[A-Za-z0-9+\-=[\]\\;',./`]+$/.test(s)) return null;
  return s;
}

/**
 * shortcuts   Electron's globalShortcut (register / unregister)
 * handlers    action -> function
 * isOn        action -> whether it's wanted now (save a replay: only while replay is on)
 */
function create(shortcuts, handlers, isOn = () => true) {
  let keys = { ...DEFAULTS };
  let paused = false;
  let held = {}; // action -> accelerator registered
  let failed = [];

  function release() {
    for (const acc of Object.values(held)) {
      try { shortcuts.unregister(acc); } catch {}
    }
    held = {};
  }

  function apply() {
    release();
    failed = [];
    if (paused) return failed;
    const taken = new Set();
    for (const a of ACTIONS) {
      const acc = keys[a];
      if (!acc || !isOn(a)) continue;
      const n = normalize(acc);
      let ok = false;
      if (!taken.has(n)) {
        try { ok = !!shortcuts.register(acc, () => { const h = handlers[a]; if (h) h(); }); } catch { ok = false; }
      }
      if (ok) { held[a] = acc; taken.add(n); } else failed.push(a);
    }
    return failed;
  }

  return {
    /** all keys at once ({action: accelerator}); returns the actions that couldn't be set */
    set(k) {
      const next = { ...DEFAULTS };
      for (const a of ACTIONS) {
        if (k && Object.prototype.hasOwnProperty.call(k, a)) {
          const c = clean(k[a]);
          next[a] = c === null ? DEFAULTS[a] : c;
        }
      }
      keys = next;
      return apply();
    },
    pause(on) {
      paused = !!on;
      apply();
    },
    /** set them again (an action turned on or off, like replay) */
    refresh: apply,
    keys: () => ({ ...keys }),
    failed: () => failed.slice(),
    label(a) {
      const acc = keys[a];
      if (!acc) return "";
      return acc.split("+").map((p) => {
        const l = p.toLowerCase();
        if (l === "commandorcontrol" || l === "cmdorctrl") return process.platform === "darwin" ? "Cmd" : "Ctrl";
        if (l === "control") return "Ctrl";
        if (l === "super") return "Win";
        return p.length === 1 ? p.toUpperCase() : p;
      }).join("+");
    },
  };
}

module.exports = { create, normalize, clean, ACTIONS, DEFAULTS };
