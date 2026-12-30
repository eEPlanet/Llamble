import { api, session } from "./api";
import { Backoff } from "./backoff";
import { handleEvent, useStore } from "./store";

let ws: WebSocket | null = null;
let stopped = false;
// when to try again after a drop: random and growing, so a server restart doesn't bring every
// device back in the same second (see backoff.ts)
const backoff = new Backoff();
let pingTimer: number | undefined;
let retryTimer: number | undefined;
let retryAt = 0;
// when we last heard anything from the server (a dead connection can look open for a long
// time, e.g. after a phone froze the app in the background)
let lastHeard = 0;
// the server said it's restarting and when to come back (spread out, so everyone doesn't reconnect at once)
let comeBackIn = 0;
let restartingAt = 0;

/** The server said just now that it's restarting (voice uses this to wait its turn too). */
export const serverRestarting = () => restartingAt > 0 && Date.now() - restartingAt < 30_000;

function retryIn(ms: number) {
  clearTimeout(retryTimer);
  retryAt = Date.now() + ms;
  retryTimer = window.setTimeout(open, ms);
}

/** Network back or app on screen while disconnected: try in a moment (a little jitter, no wait-out). */
function retrySoon() {
  const ms = backoff.soon();
  // a try already due sooner stays
  if (retryTimer !== undefined && retryAt && retryAt - Date.now() <= ms) return;
  retryIn(ms);
}

// A phone app opened only to show a ringing call doesn't make you look online: the connection
// is "quiet" until you actually use the app (answer, or tap anything else). The phone app
// starts the page with ?ring=1 for that; a ring that wakes an app already in the background
// calls ringQuiet() before it reconnects.
let quiet = (() => {
  try {
    const q = new URLSearchParams(location.search);
    if (!q.has("ring")) return false;
    q.delete("ring");
    history.replaceState(history.state, "", location.pathname + (q.toString() ? "?" + q : "") + location.hash);
    return true;
  } catch {
    return false;
  }
})();

/** A ringing call brought the app back from the background: stay hidden until it's used. */
export function ringQuiet() {
  // still connected and heard from just now: they were using the app anyway
  if (ws && ws.readyState === WebSocket.OPEN && Date.now() - lastHeard < 40000) return;
  quiet = true;
}

/** The person is using the app now: show them online. */
export function wake() {
  if (!quiet) return;
  quiet = false;
  sendGateway("awake");
  window.dispatchEvent(new Event("llamble:awake"));
}

export const isQuiet = () => quiet;

export function connectGateway() {
  stopped = false;
  backoff.reset();
  open();
}

export function disconnectGateway() {
  stopped = true;
  clearTimeout(retryTimer);
  clearInterval(pingTimer);
  ws?.close();
  ws = null;
}

export function sendGateway(op: string, data: Record<string, unknown> = {}) {
  if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ op, ...data }));
}

/** Real-time game frames go both ways as binary messages on the same socket (see gamehub.ts). */
export const binaryHandler: { on?: (b: ArrayBuffer) => void } = {};

export function sendGatewayBinary(b: Uint8Array<ArrayBuffer>): boolean {
  if (ws?.readyState !== WebSocket.OPEN) return false;
  ws.send(b);
  return true;
}

function open() {
  clearTimeout(retryTimer);
  retryTimer = undefined;
  retryAt = 0;
  // only ever one connection: a second one (opened while the first was still connecting)
  // delivered every event twice
  const prev = ws;
  if (prev) {
    ws = null;
    try {
      prev.close();
    } catch {}
  }
  const url = session.server.replace(/^http/, "ws") + "/api/gateway?access_token=" + encodeURIComponent(session.token) + (quiet ? "&quiet=1" : "");
  useStore.setState({ conn: "connecting" });
  const sock = new WebSocket(url);
  sock.binaryType = "arraybuffer";
  ws = sock;
  sock.onopen = () => {
    backoff.opened();
    lastHeard = Date.now();
    useStore.setState({ conn: "open" });
    clearInterval(pingTimer);
    pingTimer = window.setInterval(() => {
      const sent = Date.now();
      sendGateway("ping");
      // no answer at all within 10s: the connection is dead even if it looks open
      window.setTimeout(() => {
        if (ws === sock && lastHeard < sent) restart(backoff.next());
      }, 10000);
    }, 30000);
    window.dispatchEvent(new Event("llamble:gateway-open"));
  };
  sock.onmessage = (e) => {
    if (ws !== sock) return; // an old connection on its way out
    lastHeard = Date.now();
    if (e.data instanceof ArrayBuffer) {
      binaryHandler.on?.(e.data);
      return;
    }
    try {
      const { t, d } = JSON.parse(e.data);
      if (t === "RESTARTING") {
        comeBackIn = Number(d?.retry_in_ms) || 0;
        restartingAt = Date.now();
      }
      else if (t && t !== "PONG") handleEvent(t, d);
    } catch (err) {
      console.error("gateway parse", err);
    }
  };
  sock.onclose = (e) => {
    clearInterval(pingTimer);
    if (ws !== sock) return;
    ws = null;
    useStore.setState({ conn: "closed" });
    if (stopped) return;
    if (e.code === 1008 || e.code === 4001) {
      window.dispatchEvent(new Event("llamble:unauthorized"));
      return;
    }
    backoff.closed();
    if (backoff.attempt >= 2) api("/api/users/@me").catch(() => {}); // 401 here signs the user out
    // the server is restarting (an update): come back at a random moment of the few seconds it
    // takes, not all at once; otherwise a random wait that grows with each failed try
    const restarting = comeBackIn > 0 || e.code === 1012;
    if (restarting && !serverRestarting()) restartingAt = Date.now();
    const delay = restarting ? backoff.restarting(comeBackIn) : backoff.next();
    comeBackIn = 0;
    retryIn(delay);
  };
}

// reconnect soon when the network comes back / machine wakes
window.addEventListener("online", () => {
  if (!stopped && !ws) retrySoon();
});

/** Throw away the current (dead) connection and open a new one after `ms`. */
function restart(ms: number) {
  if (stopped) return;
  const old = ws;
  ws = null;
  clearInterval(pingTimer);
  try {
    old?.close();
  } catch {}
  useStore.setState({ conn: "closed" });
  retryIn(ms);
}

/** What there is to see here changed for everyone (Settings → Features): load it all again.
 *  At a random moment, so everyone's app doesn't ask at once. */
export function resyncSoon() {
  window.setTimeout(() => ws?.readyState === WebSocket.OPEN && restart(50), Math.random() * 1500);
}

/**
 * Coming back to the app (tab shown, window focused, phone app resumed): make sure the
 * connection is really alive, and if not, replace it now instead of waiting it out.
 */
export function checkGateway() {
  if (stopped || !session.token) return;
  if (!ws) {
    retrySoon();
    return;
  }
  if (ws.readyState !== WebSocket.OPEN) return; // already connecting
  if (Date.now() - lastHeard < 15000) return; // heard from it just now
  const sent = Date.now();
  const sock = ws;
  sendGateway("ping");
  window.setTimeout(() => {
    if (ws === sock && lastHeard < sent) restart(backoff.soon());
  }, 4000);
}
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") checkGateway();
});
window.addEventListener("focus", checkGateway);
window.addEventListener("pageshow", checkGateway);
document.addEventListener("resume", checkGateway);
