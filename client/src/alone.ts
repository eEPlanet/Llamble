// "You're the only one here": someone left alone in a server's voice room (the others left, or
// nobody came) for a few minutes gets a notice that stays until they answer it: Stay or Leave.
// Nothing ever leaves the room for them (they may be waiting for someone). The rule itself has
// no DOM in it, so it can be tested in node (electron/alone.test.mjs); alonewatch.ts runs it.

/** how long alone before the notice */
export const ALONE_MS = 5 * 60_000;

export interface Alone {
  /** the voice room this is about (null: not in a server's voice room) */
  room: string | null;
  /** alone there since (0: someone else is here) */
  since: number;
  /** they said Stay: not asked again while they're in this room */
  stay: boolean;
  /** the notice is up */
  show: boolean;
}

export const NOT_ALONE: Alone = { room: null, since: 0, stay: false, show: false };

/** Where things stand now: `room` is the server voice room you're connected to (or null) and
 *  `others` how many other people are in it. The notice goes up after ALONE_MS alone and stays
 *  up until Stay, Leave, someone coming in or you leaving; it never comes down by itself. */
export function aloneStep(a: Alone, room: string | null, others: number, now: number, after = ALONE_MS): Alone {
  if (!room) return a.room === null ? a : NOT_ALONE;
  if (room !== a.room) a = { room, since: 0, stay: false, show: false };
  if (others > 0) return a.since || a.show ? { ...a, since: 0, show: false } : a;
  const since = a.since || now;
  const show = a.show || (!a.stay && now - since >= after);
  return since === a.since && show === a.show ? a : { ...a, since, show };
}

/** "Stay": the notice goes and doesn't come back while they're in this room. */
export function aloneStay(a: Alone): Alone {
  return { ...a, stay: true, show: false };
}
