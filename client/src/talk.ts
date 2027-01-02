// Talk's two lists (server: talk.rs): quick dial, which you arrange yourself, and the Inbox.
import { create } from "zustand";
import { api } from "./api";
import { useStore } from "./store";
import { selectChannel } from "./store";
import { toast } from "./ui";
import type { Channel } from "./types";

export interface Dial {
  id: string;
  on: boolean;
  /** a party you took off quick dial */
  off?: boolean;
  pinned: number | null;
  uses: number;
}
export interface InboxItem {
  id: string;
  author_id: string;
  text: string;
  at: number;
  type: "text" | "walkie" | "voicemail" | "voice" | "file";
  duration_ms: number | null;
}
export interface InboxRow {
  channel_id: string;
  last: InboxItem;
  walkie?: InboxItem;
  voicemail?: InboxItem;
  voice?: InboxItem;
  new_walkie: number;
  new_voicemail: number;
}

interface TalkLists {
  /** by person or party id (null: not asked yet) */
  dial: Record<string, Dial> | null;
  inbox: InboxRow[] | null;
}
export const useTalkLists = create<TalkLists>(() => ({ dial: null, inbox: null }));

export const absorbDial = (d: { dial: Dial[] }) => useTalkLists.setState({ dial: Object.fromEntries(d.dial.map((x) => [x.id, x])) });
export const loadDial = () => api("/api/talk").then(absorbDial).catch(() => {});

let soon = 0;
/** The Inbox again (a burst of changes asks once). */
export function loadInbox() {
  clearTimeout(soon);
  soon = window.setTimeout(() => api("/api/talk/inbox").then((d) => useTalkLists.setState({ inbox: d.inbox })).catch(() => {}), 200);
}

export const setDial = (id: string, change: { on?: boolean; pinned?: boolean }) =>
  api(`/api/talk/dial/${id}`, { method: "PUT", body: change })
    .then(absorbDial)
    .catch((e) => toast(e.message, "error"));

export function orderPins(ids: string[]) {
  const dial = { ...useTalkLists.getState().dial };
  ids.forEach((id, i) => dial[id] && (dial[id] = { ...dial[id], pinned: i + 1 }));
  useTalkLists.setState({ dial }); // it stays where you put it while the server is told
  api("/api/talk/pins", { method: "PUT", body: { ids } })
    .then(absorbDial)
    .catch((e) => (toast(e.message, "error"), loadDial()));
}

/** You messaged, walkied or called them from the list: the unpinned ones sort by this, the
 *  next time the list is read (never while your thumb is over it). */
export const used = (id: string) => void api(`/api/talk/dial/${id}/used`, { method: "POST" }).catch(() => {});

export const dmWith = (userId: string, channels: Record<string, Channel> = useStore.getState().channels) =>
  Object.values(channels).find((c) => c.kind === "dm" && c.recipients?.some((r) => r.id === userId));

/** The DM with this person, made if there isn't one yet. Null: it can't be. */
export async function openDm(userId: string): Promise<string | null> {
  const dm = dmWith(userId);
  if (dm) return dm.id;
  try {
    return (await api("/api/users/@me/channels", { body: { recipient_id: userId } })).id;
  } catch (e: any) {
    toast(e.message, "error");
    return null;
  }
}

/** Open a DM or party's messages. */
export function openChat(channelId: string) {
  selectChannel(useStore.getState().channels[channelId]?.kind === "party" ? "@parties" : "@me", channelId);
}

/** On quick dial (with the DM, so its buttons work at once). */
export async function addPerson(userId: string) {
  await openDm(userId);
  await setDial(userId, { on: true });
}
