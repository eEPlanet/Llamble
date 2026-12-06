// The overlay inside a full-screen game. A game in its own full-screen window (a native build
// with "Start games full screen") may be in exclusive full screen, which nothing can draw over.
// A game made with the Llamble Games SDK can add the LlambleOverlay layer: it says so
// ({op: "overlay", on: true}) and from then on gets what the overlay shows and the person's
// overlay settings, and draws the widgets itself. While it does, the Windows app's see-through
// window leaves the widgets to it (alarms and game asks still show there).
//
//   Llamble → game  {op: "overlay_prefs", show, hidden, editing, scale, opacity, widgets, voice_mode, chat_fade, alerts_fade, keys}
//                   {op: "overlay_snap", in_voice, channel, muted, deafened, people, chat, alerts}
//   game → Llamble  {op: "overlay", on}            the layer is there (or gone)
//                   {op: "overlay_hidden", hidden} the hide key was pressed in the game
//                   {op: "overlay_edit", on}       done moving widgets (or start)
//                   {op: "overlay_move", widget, x, y}  a widget moved in the game (fractions of the screen)
//
// Only native builds in their own full-screen window ever get it; web builds and games inside
// Llamble's window don't (the see-through overlay already shows over those). The Games SDK's OVERLAY.md has the details.
import { gameOverlayHook, sendToGame, useGames } from "./gamehub";
import { buildSnapshot, currentGame, editOverlay, isMac, layoutFor, onSnapshot, setOverlayHidden, useOverlayPrefs, useOverlayState, type OverlaySnapshot } from "./overlay";
import { gameOverlayPrefs, gameOverlaySnap, gameOverlayWanted, sameSnap, WIDGETS, type WidgetId } from "./overlaylogic";

let hasLayer = false;
let lastPrefs = "";
let lastSnap: ReturnType<typeof gameOverlaySnap> | null = null;

function wanted(): boolean {
  return gameOverlayWanted(useGames.getState().frame, hasLayer);
}

// what the overlay shows comes in only while a game is drawing it
let unsub: (() => void) | null = null;
function listen(on: boolean) {
  if (on && !unsub) {
    unsub = () => {};
    unsub = onSnapshot((s) => sync(s));
  } else if (!on && unsub) {
    unsub();
    unsub = null;
  }
}

function sync(snap?: OverlaySnapshot) {
  const on = wanted();
  listen(on);
  if (useOverlayState.getState().gameLayer !== on) useOverlayState.setState({ gameLayer: on });
  if (!on) {
    lastPrefs = "";
    lastSnap = null;
    return;
  }
  const p = useOverlayPrefs.getState();
  const st = useOverlayState.getState();
  snap ??= buildSnapshot();
  const prefs = gameOverlayPrefs(p, layoutFor(p, currentGame()?.key), { hidden: st.hidden, editing: st.editing, inVoice: snap.inVoice }, isMac());
  const pj = JSON.stringify(prefs);
  if (pj !== lastPrefs) {
    lastPrefs = pj;
    sendToGame(prefs);
  }
  const s = gameOverlaySnap(snap);
  if (!sameSnap(lastSnap, s)) {
    lastSnap = s;
    sendToGame(s);
  }
}

function fromGame(m: any) {
  if (m.op === "overlay") {
    hasLayer = !!m.on;
    lastPrefs = "";
    lastSnap = null;
    sync();
    return;
  }
  if (!wanted()) return;
  if (m.op === "overlay_hidden") setOverlayHidden(!!m.hidden);
  else if (m.op === "overlay_edit") window.llambleNative?.overlay?.edit(!!m.on);
  else if (m.op === "overlay_move" && WIDGETS.includes(m.widget)) {
    const x = Math.min(0.98, Math.max(0, Number(m.x) || 0));
    const y = Math.min(0.98, Math.max(0, Number(m.y) || 0));
    editOverlay(currentGame()?.key, { widget: m.widget as WidgetId, pos: { x, y } });
  }
}

let started = false;
export function startGameOverlay() {
  if (started) return;
  started = true;
  gameOverlayHook.msg = fromGame;
  gameOverlayHook.reset = () => {
    hasLayer = false;
    lastPrefs = "";
    lastSnap = null;
    // after the frame change has landed
    setTimeout(() => sync(), 0);
  };
  useGames.subscribe((s, b) => s.frame !== b.frame && sync());
  useOverlayPrefs.subscribe(() => sync());
  useOverlayState.subscribe((s, b) => (s.hidden !== b.hidden || s.editing !== b.editing) && sync());
}

// tests and troubleshooting
export const gameOverlayDebug = { wanted, hasLayer: () => hasLayer };
