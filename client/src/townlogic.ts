// What Llamble tells a space type that speaks llamble-town-square/1 (town.ts does the talking).
// Everything here is plain data in, plain data out: no store, no DOM (electron/townlogic.test.mjs).
// The space type only ever gets what this person's app already has, so it can't show more than
// the flat app does.

/** Llamble's space kinds a town shows as buildings or their rooms (the rest stay in the flat app). */
export const TOWN_KINDS = ["category", "text", "voice", "watch", "forum", "stage"];

export type TownChannel = { id: string; kind: string; name: string; topic?: string; parent_id: string | null; position: number };
export type TownSpace = {
  id: string; kind: string; name: string; position: number; parent: string | null;
  topic?: string; unread?: boolean; people?: number; can_post?: boolean; hidden?: boolean;
};

/** The server's spaces as the town gets them: the flat app's list, in its order, plus one
 *  "games" entry when the server has Games. Voice rooms say how many are in them. */
export function townSpaces(
  channels: TownChannel[],
  o: { hidden: string[]; unread: (id: string) => boolean; people: (id: string) => number; canPost: boolean; games: boolean },
): TownSpace[] {
  const out: TownSpace[] = channels
    .filter((c) => TOWN_KINDS.includes(c.kind))
    .sort((a, b) => a.position - b.position || (a.id < b.id ? -1 : 1))
    .map((c) => {
      const s: TownSpace = { id: c.id, kind: c.kind, name: c.name, position: c.position, parent: c.parent_id };
      if (c.topic) s.topic = c.topic;
      if (c.kind === "text" || c.kind === "forum") {
        s.can_post = o.canPost;
        if (o.unread(c.id)) s.unread = true;
      }
      if (c.kind === "voice" || c.kind === "stage" || c.kind === "watch") s.people = o.people(c.id);
      if (o.hidden.includes(c.id)) s.hidden = true;
      return s;
    });
  if (o.games) out.push({ id: "games", kind: "games", name: "Games", position: 1e6, parent: null });
  return out;
}

type Msg = {
  id: string; author: { id: string; username?: string; display_name?: string }; content: string; created_at: number; edited_at?: number | null;
  reply_to?: { id: string } | null; attachments?: { name?: string; filename?: string }[]; voice?: unknown;
  forum?: { thread_id?: string | null; title?: string; tags?: string[] }; reply_count?: number; last_activity?: number; pinned?: boolean;
};

export const townAuthor = (u: Msg["author"]) => ({ user: u.id, name: u.display_name || u.username || "Someone" });

/** A message's words for a wall: its text, and a short line for what a wall can't show yet. */
export function townText(m: Msg): string {
  const lines = [m.content || ""];
  if (m.voice) lines.push("[voice message]");
  else for (const a of m.attachments || []) lines.push(`[file: ${a.name || a.filename || "attachment"}]`);
  return lines.filter(Boolean).join("\n").slice(0, 4000);
}

const secs = (ms: number) => Math.floor(ms / 1000);

/** A text channel's message. */
export function townMessage(m: Msg) {
  const o: Record<string, unknown> = { id: m.id, author: townAuthor(m.author), text: townText(m), at: secs(m.created_at) };
  if (m.reply_to?.id) o.reply_to = m.reply_to.id;
  if (m.edited_at) o.edited = true;
  return o;
}

/** A forum topic (a book). */
export function townTopic(m: Msg) {
  const o: Record<string, unknown> = { id: m.id, title: m.forum?.title || "Untitled", author: townAuthor(m.author), replies: m.reply_count || 0 };
  if (m.last_activity) o.last_at = secs(m.last_activity);
  if (m.pinned) o.pinned = true;
  if (m.forum?.tags?.length) o.tags = m.forum.tags;
  return o;
}

/** A post inside a topic (a page). */
export function townPost(m: Msg) {
  return { id: m.id, author: townAuthor(m.author), text: townText(m), at: secs(m.created_at) };
}

type Listing = {
  id: string; game?: string; game_name?: string | null; players: number; slots_free: number; slots_max?: number; queue?: number;
  status?: { line?: string } | null; mine?: boolean; origin?: { guild?: string | null } | null; teams?: unknown[];
};

/** A running game as an arcade door: green (open), yellow (filling) or red (full). */
export function townDoor(l: Listing) {
  const slots = l.slots_max ?? l.players + l.slots_free;
  const state = l.slots_free <= 0 ? "full" : l.players * 2 >= slots ? "filling" : "open";
  const layout = slots <= 1 ? "solo" : slots === 2 ? "1v1" : Array.isArray(l.teams) && l.teams.length > 1 ? "teams" : "ffa";
  const d: Record<string, unknown> = { lobby: l.id, name: l.game_name || l.game || "Game", state, inside: l.players, watching: l.queue || 0, layout, slots };
  if (l.status?.line) d.score = l.status.line;
  if (l.mine) d.friends = true;
  return d;
}

/** This server's running games, in the order the arcade gives them bays: yours first, then the busiest. */
export function townDoors(lobbies: Listing[], guild: string) {
  return lobbies
    .filter((l) => l.origin?.guild === guild)
    .sort((a, b) => Number(!!b.mine) - Number(!!a.mine) || b.players - a.players || (a.id < b.id ? -1 : 1))
    .map(townDoor);
}

/** Why a post didn't go through, in the protocol's words. */
export function postFailure(status: number, message: string): { code: string; message: string } {
  const m = message || "That didn't send.";
  const low = m.toLowerCase();
  if (status === 429 || low.includes("slow")) return { code: "slow_mode", message: m };
  if (status === 403 || status === 404) return { code: "no_permission", message: status === 404 ? "You can't post there." : m };
  if (status === 413 || low.includes("too long")) return { code: "too_long", message: m };
  return { code: "failed", message: m };
}

/** The area a town_where names: a voice room of the server ("space:<id>"), a place of the town's own, or nowhere. */
export function townArea(area: unknown): { kind: "room"; room: string } | { kind: "town"; area: string } | { kind: "none" } {
  if (typeof area !== "string" || !area) return { kind: "none" };
  if (area.startsWith("space:") && area.length > 6) return { kind: "room", room: area.slice(6) };
  return { kind: "town", area };
}

/** How loud someone is from this far away in the town's open areas: full within `near` m, silent by `far` m. */
export function distanceVolume(d: number, near = 3, far = 20): number {
  if (Number.isNaN(d)) return 0; // nobody is loud from somewhere unknown
  if (!(d > near)) return 1;
  if (d >= far) return 0;
  return Math.round((1 - (d - near) / (far - near)) * 100) / 100;
}
