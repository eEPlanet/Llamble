// The way back to Llamble over a game's own window (Bran, Dec 24: "the back to llamble button
// doesnt show anymore"). A game's Windows build (or Linux build) runs in its own window, which
// sits above the Llamble page, so the page's "Llamble" tab at the top edge of full screen
// (FullEdge in GameHub.tsx) is underneath it and can't be seen or clicked. This is the same tab
// in a tiny window of its own, above the game: push the mouse against the top edge of the
// screen and it slides in; click it and the Llamble panel opens (the same as the Llamble key,
// Shift+F1 by default). It only runs while a game is in full screen (the Llamble window's full
// screen, or a game started full screen in its own window).
//
// The window is shown and hidden from here; the cursor is read every POLL ms while it's wanted
// (games that hold the mouse never reach the edge, and then the Llamble key is the way back).

const POLL = 120;
const EDGE = 2; // px from the top of the screen that count as "at the edge"
const DWELL = 150; // ms at the edge before the tab shows (a cursor flicking past doesn't)
const LINGER = 1500; // ms the tab stays after the mouse leaves it
const W = 200;
const H = 36;
const NEAR = H + 24; // px from the top that keep the tab up while the mouse is still near it

/**
 * One step: where the cursor is now and what the tab should do. Pure, so it's tested on its own.
 *   st      { at: ms the cursor reached the edge or 0, shown, leftAt: ms it left the tab or 0 }
 *   cursor  { x, y } in screen DIPs; area { x, y, width, height } of the screen the game is on
 * Returns the next state; `shown` says whether the tab is up, `rect` where it goes.
 */
function step(st, { wanted, cursor, area, now }) {
  const off = { at: 0, shown: false, leftAt: 0, rect: null };
  if (!wanted || !cursor || !area) return off;
  const inside = cursor.x >= area.x && cursor.x < area.x + area.width && cursor.y >= area.y && cursor.y < area.y + area.height;
  if (!inside) return st.shown ? linger(st, now) : off;
  const rect = { x: Math.round(area.x + (area.width - W) / 2), y: area.y, width: W, height: H };
  const atEdge = cursor.y - area.y < EDGE;
  if (st.shown) {
    const near = cursor.y - area.y < NEAR && cursor.x >= rect.x - 40 && cursor.x < rect.x + W + 40;
    if (near || atEdge) return { at: st.at || now, shown: true, leftAt: 0, rect };
    return linger({ ...st, rect }, now);
  }
  if (!atEdge) return off;
  const at = st.at || now;
  return { at, shown: now - at >= DWELL, leftAt: 0, rect };
}

function linger(st, now) {
  const leftAt = st.leftAt || now;
  if (now - leftAt >= LINGER) return { at: 0, shown: false, leftAt: 0, rect: null };
  return { ...st, leftAt };
}

function page(label) {
  const key = label ? ` <span class="k">${String(label).replace(/[^A-Za-z0-9+ ]/g, "")}</span>` : "";
  return `<!doctype html><meta charset="utf-8"><style>
html,body{margin:0;height:100%;overflow:hidden;background:#2f6fe4;font:600 14px system-ui,"Segoe UI",sans-serif;user-select:none;cursor:pointer}
.t{box-sizing:border-box;height:100%;display:flex;align-items:center;justify-content:center;gap:8px;color:#fff;
background:#2f6fe4;border-bottom:2px solid #1d4fb0}
.t:hover{background:#3d7ef2}.k{font-weight:500;opacity:.8;font-size:12px}
</style><div class="t" role="button">&#9662; Llamble${key}</div>`;
}

/**
 * The tab itself. `wanted()` says if a full-screen game runs now and gives the screen it's on
 * ({ area } or null); `open()` opens the Llamble panel; `label()` is the Llamble key's name.
 */
function create({ BrowserWindow, screen, wanted, open, label }) {
  let tab = null;
  let timer = null;
  let st = { at: 0, shown: false, leftAt: 0, rect: null };
  let lastLabel = null;

  function make() {
    tab = new BrowserWindow({
      width: W, height: H, show: false, frame: false, backgroundColor: "#2f6fe4", resizable: false, movable: false,
      minimizable: false, maximizable: false, fullscreenable: false, skipTaskbar: true, hasShadow: false,
      alwaysOnTop: true, focusable: true, title: "Llamble",
      webPreferences: { sandbox: true, contextIsolation: true, nodeIntegration: false, javascript: false },
    });
    tab.setAlwaysOnTop(true, "screen-saver");
    tab.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true });
    tab.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    tab.webContents.on("will-navigate", (e) => e.preventDefault());
    // a click on the tab gives it focus: that's the press (no script runs in the tab)
    tab.on("focus", () => {
      hide();
      st = { at: 0, shown: false, leftAt: 0, rect: null };
      open();
    });
    tab.on("closed", () => { tab = null; lastLabel = null; });
  }

  function hide() {
    if (tab && !tab.isDestroyed() && tab.isVisible()) tab.hide();
  }

  function tick() {
    let w = null;
    try { w = wanted(); } catch {}
    const cursor = w ? screen.getCursorScreenPoint() : null;
    st = step(st, { wanted: !!w, cursor, area: w && w.area, now: Date.now() });
    if (!st.shown) return hide();
    if (!tab || tab.isDestroyed()) make();
    const l = (label && label()) || "";
    if (l !== lastLabel) {
      lastLabel = l;
      tab.loadURL("data:text/html;charset=utf-8," + encodeURIComponent(page(l)));
    }
    const b = tab.getBounds();
    const r = st.rect;
    if (b.x !== r.x || b.y !== r.y || b.width !== r.width || b.height !== r.height) tab.setBounds(r);
    if (!tab.isVisible()) {
      tab.showInactive();
      tab.setAlwaysOnTop(true, "screen-saver");
    }
  }

  /** Call when a game starts or stops, or full screen changes: polls only while it may be needed. */
  function refresh() {
    let w = null;
    try { w = wanted(); } catch {}
    if (w && !timer) timer = setInterval(tick, POLL);
    if (!w && timer) {
      clearInterval(timer);
      timer = null;
      st = { at: 0, shown: false, leftAt: 0, rect: null };
      hide();
    }
  }

  // a cheap check once a second starts and stops the cursor polling (a game starting or ending,
  // full screen on or off); refresh() can also be called straight away on those events
  const watch = setInterval(refresh, 1000);

  function stop() {
    clearInterval(watch);
    if (timer) clearInterval(timer);
    timer = null;
    if (tab && !tab.isDestroyed()) tab.destroy();
    tab = null;
  }

  return { refresh, stop };
}

module.exports = { step, create, page, W, H, EDGE, DWELL, LINGER };
