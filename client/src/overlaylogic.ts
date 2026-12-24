// The overlay's rules that don't need a window: layouts (one default, optionally one per game),
// the hotkeys (recording, labels, clashes), and what goes to a full-screen game that draws the
// overlay itself (the Llamble Games SDK's LlambleOverlay layer). No imports, so it runs under
// plain Node for its tests (electron/overlaylogic.test.mjs).

export type WidgetId = "voice" | "chat" | "alerts";
export const WIDGETS: WidgetId[] = ["voice", "chat", "alerts"];

export interface WidgetPos {
  on: boolean;
  /** position of the widget's top-left corner, as a fraction of the screen */
  x: number;
  y: number;
}

/** What a layout keeps: where each widget is and whether it's on, its size and see-through. */
export interface Layout {
  widgets: Record<WidgetId, WidgetPos>;
  scale: number;
  opacity: number;
}

// ---------------------------------------------------------------- layouts

/** The game a layout belongs to: a Llamble game (its package) or a detected PC game (its program). */
export interface GameRef {
  key: string;
  name: string;
}

export function gameRef(llamble: { package: string; name?: string } | null | undefined, detected: { exe?: string; name?: string } | null | undefined): GameRef | null {
  if (llamble?.package) return { key: "pkg:" + llamble.package, name: llamble.name || llamble.package };
  if (detected?.exe) return { key: "exe:" + detected.exe.toLowerCase(), name: detected.name || detected.exe };
  return null;
}

/** The layout in use: this game's (when "Remember a layout per game" is on and it has one), else the default. */
export function effectiveLayout(base: Layout, layouts: Record<string, Layout> | undefined, perGame: boolean, game: string | null | undefined): Layout {
  const own = perGame && game ? layouts?.[game] : undefined;
  if (!own) return base;
  return {
    scale: own.scale ?? base.scale,
    opacity: own.opacity ?? base.opacity,
    widgets: { ...base.widgets, ...own.widgets },
  };
}

/** Which layout an edit goes to: this game's when per-game layouts are on and a game is known. */
export function editTarget(perGame: boolean, game: string | null | undefined): string | null {
  return perGame && game ? game : null;
}

/**
 * Apply an edit (a widget's place or on/off, the size or see-through). With a game, the game's
 * layout is made from the layout in use the first time, so the default is left as it was.
 * Returns the new default layout and the new per-game layouts.
 */
export function editLayout(
  base: Layout,
  layouts: Record<string, Layout> | undefined,
  game: string | null,
  patch: { widget?: WidgetId; pos?: Partial<WidgetPos>; scale?: number; opacity?: number },
): { base: Layout; layouts: Record<string, Layout> } {
  const all = { ...(layouts || {}) };
  const cur = game ? effectiveLayout(base, all, true, game) : base;
  const next: Layout = {
    scale: patch.scale ?? cur.scale,
    opacity: patch.opacity ?? cur.opacity,
    widgets: patch.widget ? { ...cur.widgets, [patch.widget]: { ...cur.widgets[patch.widget], ...patch.pos } } : { ...cur.widgets },
  };
  if (game) {
    all[game] = next;
    return { base, layouts: all };
  }
  return { base: next, layouts: all };
}

// ---------------------------------------------------------------- hotkeys

export type KeyAction = "edit" | "hide" | "mute" | "deafen" | "replay" | "llamble";
export const KEY_ACTIONS: KeyAction[] = ["edit", "hide", "mute", "deafen", "replay", "llamble"];
export const KEY_NAMES: Record<KeyAction, string> = {
  edit: "Move widgets (edit the overlay)",
  hide: "Hide or show the overlay",
  mute: "Mute",
  deafen: "Deafen",
  replay: "Save a replay",
  llamble: "Llamble over a full-screen game",
};
/** Electron accelerators. "" means no key. */
export const DEFAULT_KEYS: Record<KeyAction, string> = {
  edit: "CommandOrControl+Shift+O",
  hide: "CommandOrControl+Shift+H",
  mute: "CommandOrControl+Shift+M",
  deafen: "CommandOrControl+Shift+D",
  replay: "Alt+F10",
  llamble: "Shift+F1",
};

export function withDefaultKeys(k: Partial<Record<KeyAction, string>> | undefined): Record<KeyAction, string> {
  const out = { ...DEFAULT_KEYS };
  for (const a of KEY_ACTIONS) if (k && typeof k[a] === "string") out[a] = k[a]!;
  return out;
}

const CODE_KEYS: Record<string, string> = {
  Space: "Space", Tab: "Tab", Backspace: "Backspace", Delete: "Delete", Insert: "Insert", Home: "Home", End: "End",
  PageUp: "PageUp", PageDown: "PageDown", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
  Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Semicolon: ";", Quote: "'",
  Comma: ",", Period: ".", Slash: "/", Backquote: "`", Pause: "Pause", ScrollLock: "Scrolllock", PrintScreen: "PrintScreen",
  NumpadAdd: "numadd", NumpadSubtract: "numsub", NumpadMultiply: "nummult", NumpadDivide: "numdiv", NumpadDecimal: "numdec",
};

/** The key part of an accelerator from KeyboardEvent.code (null for keys that can't be a hotkey). */
export function keyFromCode(code: string): string | null {
  let m = /^Key([A-Z])$/.exec(code);
  if (m) return m[1];
  m = /^Digit([0-9])$/.exec(code);
  if (m) return m[1];
  m = /^F([0-9]{1,2})$/.exec(code);
  if (m && +m[1] >= 1 && +m[1] <= 24) return "F" + m[1];
  m = /^Numpad([0-9])$/.exec(code);
  if (m) return "num" + m[1];
  return CODE_KEYS[code] ?? null;
}

/**
 * Record a key from a keydown. Returns the accelerator, or null while only modifiers are down or
 * for a key that can't be a hotkey. Plain keys need Ctrl, Alt or Win (else typing would set them
 * off); F1–F24 and Pause may be on their own.
 */
export function acceleratorFromEvent(e: { code: string; ctrlKey: boolean; shiftKey: boolean; altKey: boolean; metaKey: boolean }, mac = false): string | null {
  const key = keyFromCode(e.code);
  if (!key) return null;
  const mods: string[] = [];
  if (mac ? e.metaKey : e.ctrlKey) mods.push("CommandOrControl");
  if (mac && e.ctrlKey) mods.push("Control");
  if (!mac && e.metaKey) mods.push("Super");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");
  const strong = mods.some((m) => m !== "Shift");
  if (!strong && !/^F[0-9]+$/.test(key) && key !== "Pause") return null;
  return [...mods, key].join("+");
}

/** For showing: "CommandOrControl+Shift+H" → "Ctrl+Shift+H" ("Cmd" on a Mac). */
export function keyLabel(acc: string, mac = false): string {
  if (!acc) return "No key";
  return acc
    .split("+")
    .map((p) => {
      const l = p.toLowerCase();
      if (l === "commandorcontrol" || l === "cmdorctrl") return mac ? "Cmd" : "Ctrl";
      if (l === "control" || l === "ctrl") return "Ctrl";
      if (l === "super" || l === "meta") return mac ? "Cmd" : "Win";
      if (l === "alt" || l === "option") return "Alt";
      if (l === "shift") return "Shift";
      if (/^num[0-9]$/.test(l)) return "Num " + l.slice(3);
      return p.length === 1 ? p.toUpperCase() : p;
    })
    .join("+");
}

/** The same key however it's written (Ctrl and CommandOrControl are one key off a Mac). */
export function normalizeKey(acc: string, mac = false): string {
  if (!acc) return "";
  const parts = acc.split("+").map((p) => p.toLowerCase());
  const key = parts.pop()!;
  const mods = new Set(
    parts.map((p) => {
      if (p === "commandorcontrol" || p === "cmdorctrl") return mac ? "cmd" : "ctrl";
      if (p === "control") return "ctrl";
      if (p === "command" || p === "cmd" || p === "meta" || p === "super") return mac ? "cmd" : "super";
      if (p === "option") return "alt";
      return p;
    }),
  );
  return [...["ctrl", "cmd", "super", "alt", "shift"].filter((m) => mods.has(m)), key].join("+");
}

/** Actions that share a key with another action: action → the others on its key. */
export function keyClashes(keys: Record<KeyAction, string>, mac = false): Partial<Record<KeyAction, KeyAction[]>> {
  const out: Partial<Record<KeyAction, KeyAction[]>> = {};
  for (const a of KEY_ACTIONS) {
    const k = normalizeKey(keys[a], mac);
    if (!k) continue;
    const others = KEY_ACTIONS.filter((b) => b !== a && normalizeKey(keys[b], mac) === k);
    if (others.length) out[a] = others;
  }
  return out;
}

/** A key as a game sees it ("Ctrl+Shift+H"): Godot's names, no CommandOrControl. */
export function gameKeyName(acc: string, mac = false): string {
  if (!acc) return "";
  return keyLabel(acc, mac)
    .split("+")
    .map((p) => (p === "Win" || p === "Cmd" ? "Meta" : p.startsWith("Num ") ? "Kp " + p.slice(4) : p))
    .join("+");
}

// ---------------------------------------------------------------- full-screen games that draw the overlay

/** The open game, as far as this decision goes. */
export interface GameFrame {
  native?: { status: "preparing" | "running" | "failed"; standalone?: boolean };
}

/**
 * Should Llamble send the overlay to the open game? Only a native build running in its own
 * full-screen window ("Start games full screen"), and only once the game said it has the
 * overlay layer. Web builds and games in Llamble's window never get it: the see-through overlay
 * already shows over those.
 */
export function gameOverlayWanted(frame: GameFrame | null | undefined, gameHasLayer: boolean): boolean {
  return !!frame?.native && frame.native.status === "running" && !!frame.native.standalone && gameHasLayer;
}

export interface OverlayPrefsForGame {
  enabled: boolean;
  when: "voice" | "always";
  voiceMode: "all" | "speaking";
  chatFade: number;
  alertsFade: number;
  keys: Record<KeyAction, string>;
}

/** The person's overlay settings as the game gets them: {op: "overlay_prefs", ...}. */
export function gameOverlayPrefs(p: OverlayPrefsForGame, layout: Layout, state: { hidden: boolean; editing: boolean; inVoice: boolean }, mac = false) {
  return {
    op: "overlay_prefs",
    show: p.enabled && (p.when === "always" || state.inVoice),
    hidden: state.hidden,
    editing: state.editing,
    scale: layout.scale,
    opacity: layout.opacity,
    widgets: Object.fromEntries(WIDGETS.map((id) => [id, { on: !!layout.widgets[id]?.on, x: layout.widgets[id]?.x ?? 0, y: layout.widgets[id]?.y ?? 0 }])),
    voice_mode: p.voiceMode,
    chat_fade: p.chatFade,
    alerts_fade: p.alertsFade,
    keys: { hide: gameKeyName(p.keys.hide, mac), edit: gameKeyName(p.keys.edit, mac) },
  };
}

interface SnapLine { id: string; author: string; text: string; where: string; ts: number }
interface SnapPerson { id: string; name: string; speaking: boolean; muted: boolean; deafened: boolean; screen: boolean; me: boolean }

/** What the overlay shows, as the game gets it: {op: "overlay_snap", ...}. Lines carry their age
 *  (ms) instead of a clock time, so the game needs no clock of ours; no pictures. */
export function gameOverlaySnap(s: { inVoice: boolean; channelName: string; muted: boolean; deafened: boolean; people: SnapPerson[]; chat: SnapLine[]; alerts: SnapLine[]; now: number }) {
  const line = (l: SnapLine) => ({ id: l.id, author: l.author, text: l.text, where: l.where, age_ms: Math.max(0, s.now - l.ts) });
  return {
    op: "overlay_snap",
    in_voice: s.inVoice,
    channel: s.channelName,
    muted: s.muted,
    deafened: s.deafened,
    people: s.people.map((x) => ({ id: x.id, name: x.name, speaking: x.speaking, muted: x.muted, deafened: x.deafened, screen: x.screen, me: x.me })),
    chat: s.chat.map(line),
    alerts: s.alerts.map(line),
  };
}

/** Same content (ignoring how old the lines are), so there's no need to send it again. */
export function sameSnap(a: ReturnType<typeof gameOverlaySnap> | null, b: ReturnType<typeof gameOverlaySnap>): boolean {
  if (!a) return false;
  const lines = (ls: { age_ms: number }[]) => ls.map((l) => ({ ...l, age_ms: 0 }));
  const strip = (x: ReturnType<typeof gameOverlaySnap>) => JSON.stringify({ ...x, chat: lines(x.chat), alerts: lines(x.alerts) });
  return strip(a) === strip(b);
}
