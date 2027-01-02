// What's new notes: what an update brought. Each note is written with its feature, in
// whatsnew.json, so it arrives with it; the server (whatsnew.rs) remembers when each one came
// here and who has seen it. To add one: a note in whatsnew.json, and its id in whatsnew.rs.
//
// "Show me" opens the real setting (not the tutorial's practice world) and points at each part
// in turn. A stop whose part isn't on this person's page is skipped.
import { create } from "zustand";
import { api } from "./api";
import { canGiveDuties } from "./duties";
import { featureOn, talkTabs } from "./features";
import { canMakeServers, openHome, openMessages, showMobileNav, useStore, type State } from "./store";
import { isPhone } from "./phone";
import { toast, useUI } from "./ui";
import { useWalkie } from "./walkie";
import NOTES_JSON from "./whatsnew.json";

export interface Stop {
  /** "home", "talk", "settings:<tab>", or "server:<tab>" (the settings of a server they run) */
  open: string;
  /** what to point at (a section's heading means the whole section) */
  at: string;
  title: string;
  text: string;
}
export interface Note {
  id: string;
  /** an Icon name, or an emoji */
  icon: string;
  title: string;
  headline: string;
  /** one line, for lists */
  short: string;
  text: string[];
  /** who it's for (nothing: everyone): the instance's owner, its admins (and the owner), or anyone who
   *  runs a server on it or is allowed to make one, which is a different thing from running the instance */
  who?: "master" | "admin" | "server";
  /** (for "server") what it's called in a server's settings */
  where?: string;
  /** not for people who get this other note, which says the same */
  unless?: string;
  stops: Stop[];
}
export const NOTES = NOTES_JSON as Note[];

interface WhatsNew {
  /** by note id: when it came to this instance, whether that was after I did, and if I've seen it */
  notes: Record<string, { at: number; since: boolean; seen: boolean }>;
  cards: boolean;
}
export const useWhatsNew = create<{ w: WhatsNew | null }>(() => ({ w: null }));
/** (null: the tutorial, a demo account, Llamble Play, or a server from before this) */
export const absorbWhatsNew = (w: WhatsNew | null | undefined) => useWhatsNew.setState({ w: w ?? null });

async function save(body: { seen?: string[]; cards?: boolean }) {
  try {
    absorbWhatsNew(await api("/api/whats-new", { method: "PATCH", body }));
  } catch (e: any) {
    toast(e.message, "error");
  }
}
export function markSeen(ids: string[]) {
  const w = useWhatsNew.getState().w;
  if (!w) return;
  ids = ids.filter((id) => w.notes[id] && !w.notes[id].seen);
  if (!ids.length) return;
  // gone from this screen at once, whatever the connection is like
  useWhatsNew.setState({ w: { ...w, notes: { ...w.notes, ...Object.fromEntries(ids.map((id) => [id, { ...w.notes[id], seen: true }])) } } });
  save({ seen: ids });
}
export const setCards = (cards: boolean) => save({ cards });

/** A server I run (its owner, or staff who can manage it): the one I'm in, else the first. */
export function myServer(s: State = useStore.getState()): string | undefined {
  const runs = Object.keys(s.guilds).filter((g) => canGiveDuties(g));
  return runs.find((g) => g === s.selectedGuild) ?? runs[0];
}

/** Is this feature there for me? (undefined: can't tell yet) */
function forMe(n: Note, s: State): boolean | undefined {
  const me = s.me;
  if (!me) return false;
  if (n.who === "master" && me.instance_role !== "master") return false;
  if (n.who === "admin" && !me.is_admin) return false;
  if (n.who === "server" && !myServer(s) && !canMakeServers(s)) return false;
  const other = n.unless && NOTES.find((x) => x.id === n.unless);
  if (other && forMe(other, s)) return false;
  if (n.id === "party-pages" && !featureOn("parties", s)) return false;
  if (n.id === "walkie") {
    // (a kid's Walkie is set by a parent)
    if (!s.config.walkie?.on || me.is_kid || s.limits?.walkie === "off" || !talkTabs(s).length) return false;
    if (!useWalkie.getState().prefs) return undefined;
  }
  return true;
}

/** The notes I can use, newest first; the ones that came together, in the file's order. */
export function myNotes(s: State = useStore.getState()): Note[] {
  const w = useWhatsNew.getState().w;
  if (!w) return [];
  return NOTES.filter((n) => w.notes[n.id] && forMe(n, s)).sort((a, b) => w.notes[b.id].at - w.notes[a.id].at);
}
const fresh = (n: Note) => {
  const x = useWhatsNew.getState().w?.notes[n.id];
  return !!x && x.since && !x.seen;
};

/** Every list of notes on screen follows my account, the instance's switches and Walkie's settings. */
function useFollow() {
  useWhatsNew((s) => s.w);
  useWalkie((s) => s.prefs);
  useStore((s) => s.me);
  useStore((s) => s.config);
  useStore((s) => s.limits);
  useStore((s) => myServer(s));
}
export function useMyNotes(): Note[] {
  useFollow();
  return myNotes();
}
/** The ones that came after I did and I haven't seen. */
export function useFreshNotes(): Note[] {
  useFollow();
  return myNotes().filter(fresh);
}

/** A note's words. (Someone who turned Walkie off keeps it off: don't tell them it's on.) */
export function noteText(n: Note): string[] {
  if (n.id === "walkie" && useWalkie.getState().prefs?.mode === "off") return [n.text[0], "You turned it off, and it stays off until you turn it on."];
  return n.text;
}

// ------------------------------------------------------------------ Show me

interface Guide {
  note: Note | null;
  index: number;
  /** which way they were going, to skip a missing stop the same way */
  dir: 1 | -1;
}
export const useGuide = create<Guide>(() => ({ note: null, index: 0, dir: 1 }));

export function showMe(note: Note) {
  markSeen([note.id]);
  // no server of their own yet: where to make one, and where they'll find it then
  if (note.who === "server" && !myServer())
    note = { ...note, stops: [{ open: "home", at: ".guild-btn.new-server", title: "It comes with a server", text: `You can make your own server here. You'll find "${note.where}" in its settings.` }] };
  go(note, 0, 1);
}
export const endGuide = () => useGuide.setState({ note: null, index: 0, dir: 1 });

/** Stop i of this note: open its page, then the guide on screen finds the part. */
export function go(note: Note, i: number, dir: 1 | -1) {
  const stop = note.stops[i];
  if (!stop) return endGuide();
  const [where, tab] = stop.open.split(":");
  const before = useGuide.getState();
  const server = where === "server" ? myServer() : undefined;
  if (where === "server" && !server) return endGuide();
  if (before.note !== note || note.stops[before.index]?.open !== stop.open) {
    // (`n`: open it afresh even when settings are already open on another page)
    useUI.setState({ menu: null, lightbox: null, modals: where === "settings" ? [{ kind: "userSettings", tab, n: Date.now() }] : server ? [{ kind: "serverSettings", guildId: server, tab }] : [] });
    if (where === "talk") openMessages("@me");
    if (where === "home") openHome();
    if ((where === "home" || where === "talk") && isPhone()) showMobileNav(true);
  }
  useGuide.setState({ note, index: i, dir });
}
