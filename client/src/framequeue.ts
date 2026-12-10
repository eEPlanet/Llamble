// What the app holds for a game until it says hello (gamehub.ts toFrame), and what it hands over
// then. No DOM here, so it can be tested in node (electron/framequeue.test.mjs).

/** A real-time snap (JSON rt_snap, or a binary frame that isn't reliable): its sender and
 *  stream (a newer full snap makes older ones useless), or null for anything else. */
export function snapKey(m: any): string | null {
  if (m?.op === "rt_snap") return `j:${m.from ?? 255}:${m.stream ?? 0}`;
  if (m?.rt instanceof ArrayBuffer && !m.reliable) return `b:${m.from ?? 255}:${m.stream ?? 0}`;
  return null;
}

/** most held for a game that hasn't said hello (real-time snaps go first past this) */
export const HOLD_MAX = 300;

/** Hold one more message. A real-time game's snaps would pile up: a full snap replaces the ones
 *  before it (same sender and stream), and past HOLD_MAX the oldest snap that isn't full goes.
 *  A full snap is never dropped (the ones after it are no use without it). */
export function hold(q: any[], msg: any): any[] {
  const k = snapKey(msg);
  if (k && msg.full) q = q.filter((m) => snapKey(m) !== k);
  q.push(msg);
  if (q.length > HOLD_MAX) {
    const i = q.findIndex((m) => snapKey(m) !== null && !m.full);
    if (i >= 0) q.splice(i, 1);
  }
  return q;
}

/** What the game gets when it says hello. It has no state yet, so a snap is only any use from a
 *  full one on: per sender and stream, only the newest full snap and what came after it (a fresh
 *  full follows the hello anyway: Llamble joins the game's server again for it). Everything else
 *  (lobby events, start, messages) is kept, in order. */
export function forFreshGame(q: any[]): any[] {
  const lastFull = new Map<string, number>();
  q.forEach((m, i) => {
    const k = snapKey(m);
    if (k && m.full) lastFull.set(k, i);
  });
  return q.filter((m, i) => {
    const k = snapKey(m);
    if (!k) return true;
    const f = lastFull.get(k);
    return f !== undefined && i >= f;
  });
}
