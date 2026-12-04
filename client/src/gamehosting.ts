// Player-hosted games in the desktop app (see electron/gamehost.cjs and the server's
// games/hostlink.rs). The gateway lives here, the host agent and direct links in the app's main
// process: this passes GAME_HOST events (this PC hosts a match) and GAME_LINK events (an
// offer of a direct link to the host, or "use the relay") between them, and tells the game
// code which way its real-time messages go. Browsers and phones never get here: they always
// use the relay, which is the same gateway messages as a Llamble-run game.
import { session } from "./api";
import { sendGateway } from "./gateway";

const host = () => window.llambleNative?.gameHost;

/** match -> "direct" while a direct link to the host is up */
const direct = new Map<string, string>();
/** package of each match (for messages from the host) */
const pkgOf = new Map<string, string>();

let deliverMsg: ((pkg: string, msg: any) => void) | null = null;
let deliverBin: ((buf: ArrayBuffer) => void) | null = null;

/** gamehub.ts: where messages from a direct link go (the same as GAME_RT and binary frames). */
export function onDirect(msg: (pkg: string, m: any) => void, bin: (buf: ArrayBuffer) => void) {
  deliverMsg = msg;
  deliverBin = bin;
}

/** Is this session's real-time traffic going straight to the host. */
export function directFor(sessionId: string | null | undefined): boolean {
  return !!sessionId && direct.get(sessionId) === "direct";
}

/** A message from the game, straight to the host. */
export function sendDirect(sessionId: string, msg: any) {
  host()?.send({ match: sessionId, msg });
}

export function sendDirectBin(sessionId: string, frame: Uint8Array) {
  host()?.send({ match: sessionId, bin: frame.slice().buffer });
}

/** The gateway (re)opened: say this app can host and connect direct. */
export async function announceHosting() {
  const h = host();
  if (!h) return;
  try {
    await h.ready({ server: session.server });
  } catch {
    /* hosting just isn't offered from this app */
  }
}

/** GAME_HOST and GAME_LINK events from the gateway. */
export function onHostEvent(t: string, d: any) {
  const h = host();
  if (!h) return;
  if (t === "GAME_HOST") {
    h.event(d);
    return;
  }
  if (t === "GAME_LINK") {
    if (d?.package && d?.match) pkgOf.set(d.match, d.package);
    if (d?.op === "use") {
      if (d.link === "direct") direct.set(d.match, "direct");
      else direct.delete(d.match);
    }
    h.link(d);
  }
}

if (host()) {
  host()!.on((kind, v) => {
    if (kind === "host" && v?.type === "gateway") {
      sendGateway(v.op, v.data || {});
    } else if (kind === "link") {
      if (v.type === "msg" && deliverMsg) deliverMsg(v.package || pkgOf.get(v.match) || "", v.msg);
      else if (v.type === "bin" && deliverBin) deliverBin(v.b);
      else if (v.type === "state" && v.link === "relay") direct.delete(v.match);
    }
  });
  window.addEventListener("llamble:gateway-open", () => void announceHosting());
}
