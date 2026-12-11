// Apps (add-on kind "app", protocol llamble-app/1): the Apps library, bookmarks on the rail,
// which app is open and through which door, and the live messages Llamble passes to an app's
// open screens (APP_EVENT). The bridge itself lives in components/Apps.tsx (AppFrame).
import { create } from "zustand";
import { api } from "./api";
import { selectChannel, useStore } from "./store";

export interface AppShortcut {
  id: string;
  name: string;
  screen: string;
}

export interface AppInfo {
  id: string;
  version: string;
  name: string;
  blurb?: string | null;
  studio?: string | null;
  category?: string | null;
  rating: string;
  surfaces: string[] | null;
  shortcuts: AppShortcut[] | null;
  permissions: string[] | null;
  kids: boolean;
  free: boolean;
  icon: string | null;
  phone: { link: string; qr: string } | null;
  can_use: boolean;
  why: string | null;
  status: AppStatus;
  /** the app asks to keep running (an admin can still set quiet hours or an idle stop) */
  always_on?: boolean;
}

/** Whether an app's program runs: running | starting | stopped | crashed (an admin starts it again). */
export interface AppStatus {
  state: string;
  crashes?: number;
  since?: number;
  stopped_at?: number | null;
  stopped_why?: string | null;
}

/** The words people see for a program's state. Never "server": that's a Llamble community. */
export function runText(state: string | undefined) {
  if (state === "running") return "Running";
  if (state === "starting") return "Starting…";
  if (state === "stopping") return "Stopping…";
  if (state === "crashed") return "Keeps stopping";
  return "Not running";
}

/** How an app was opened: its home, one of its spaces, or a shortcut screen. */
export interface Door {
  kind: "home" | "space" | "shortcut" | "lobby";
  place?: string | null;
  screen?: string | null;
  params?: any;
}

export interface Bookmark {
  kind: "app" | "space" | "shortcut" | "lobby";
  app: string;
  target: string;
  name?: string;
  icon?: string | null;
  space?: { id: string; name: string; guild_id: string };
  shortcut?: AppShortcut;
  lobby?: { id: string; name: string; open: boolean };
}

/** An app lobby (APP_PROTOCOL 2.1): one shared thing in an app, with its people, chat and voice. */
export interface AppLobby {
  id: string;
  app: string;
  kind: string;
  kind_name?: string;
  thing: string;
  name: string;
  /** someone is on it now */
  open: boolean;
  /** you are one of its people (otherwise: a lobby anyone may walk into) */
  mine: boolean;
  people: number;
  /** the servers of yours it was added to */
  guilds: string[];
  can: { server_space: boolean; voice: boolean; join: boolean };
}

export interface Place {
  id: string;
  kind: "space" | "dm" | "party" | "meetup" | "lobby";
  name: string;
  server?: { id: string; name: string };
}

interface AppsState {
  loaded: boolean;
  apps: AppInfo[];
  manager: boolean;
  removed: { id: string; name: string; removed_at: number; delete_after: number }[];
  store: boolean;
  bookmarks: Bookmark[];
  lobbies: AppLobby[];
  /** the app open on its own page (Apps library, bookmark, shortcut, notice) */
  open: { app: string; door: Door; n: number } | null;
  /** a screen to open in an app space next time it's shown (a share card's link) */
  spaceDoor: Record<string, { screen?: string | null; params?: any; n: number }>;
  /** Llamble's own place picker, while an app asks */
  picker: { app: string; kinds: string[]; places: Place[]; resolve: (p: Place | null) => void } | null;
}

export const useApps = create<AppsState>(() => ({ loaded: false, apps: [], manager: false, removed: [], store: false, bookmarks: [], lobbies: [], open: null, spaceDoor: {}, picker: null }));

export const PERMISSION_TEXT: Record<string, string> = {
  camera: "Camera: takes photos with your device's camera",
  uploads: "Uploads: you can add photos and files to it",
  web_lookups: "Web lookups: your Llamble looks up web pages for it, like prices",
  notifications: "Notifications: sends you notifications",
  share_cards: "Share cards: posts links to things in it into chats",
  kids: "Kids: kid accounts can open it",
  seasonal_server: "Seasonal servers: makes private servers for a season, and archives them",
};

export const isAppView = (g: string) => g.startsWith("@app:");
export const appOf = (g: string) => g.slice("@app:".length);

export async function loadApps() {
  try {
    const r = await api("/api/apps");
    useApps.setState({ loaded: true, apps: r.apps, manager: r.manager, removed: r.removed, store: r.store });
  } catch {
    useApps.setState({ loaded: true });
  }
}

export async function loadBookmarks() {
  try {
    const r = await api("/api/apps/bookmarks");
    useApps.setState({ bookmarks: r.bookmarks });
  } catch {}
}

export async function loadLobbies() {
  try {
    const r = await api("/api/apps/lobbies");
    useApps.setState({ lobbies: r.lobbies });
  } catch {}
}

/** Go into a lobby: on its own page, or in a server it was added to. */
export function openLobby(id: string, guildId?: string) {
  if (!useStore.getState().channels[id]) return;
  selectChannel(guildId || "@lobby", id);
}

/** Walk into a lobby anyone may be in. */
export async function joinLobby(l: AppLobby) {
  const r = await api(`/api/apps/lobbies/${l.id}/join`, { method: "POST" });
  if (r.channel) useStore.setState((s) => ({ channels: { ...s.channels, [r.channel.id]: { ...s.channels[r.channel.id], ...r.channel } } }));
  await loadLobbies();
  openLobby(l.id);
}

/** Add a lobby to one of your servers, or take it out again. */
export async function setLobbyInServer(id: string, guildId: string, on: boolean) {
  if (on) await api(`/api/apps/lobbies/${id}/pin`, { body: { guild_id: guildId } });
  else await api(`/api/apps/lobbies/${id}/pin/${guildId}`, { method: "DELETE" });
  await loadLobbies();
}

const same = (a: Bookmark, b: Bookmark) => a.kind === b.kind && a.app === b.app && (a.target || "") === (b.target || "");

export function isBookmarked(b: Bookmark) {
  return useApps.getState().bookmarks.some((x) => same(x, b));
}

export async function toggleBookmark(b: Bookmark) {
  const list = useApps.getState().bookmarks;
  const next = list.some((x) => same(x, b)) ? list.filter((x) => !same(x, b)) : [...list, b];
  const r = await api("/api/apps/bookmarks", { method: "PUT", body: { bookmarks: next.map((x) => ({ kind: x.kind, app: x.app, target: x.target || "" })) } });
  useApps.setState({ bookmarks: r.bookmarks });
}

export function appInfo(id: string) {
  return useApps.getState().apps.find((a) => a.id === id);
}

/** Open an app on its own page. */
export function openApp(app: string, door: Door = { kind: "home" }) {
  localStorage.setItem("llamble.lastGuild", "@home");
  useApps.setState((s) => ({ open: { app, door, n: (s.open?.n ?? 0) + 1 } }));
  useStore.setState({ selectedGuild: "@app:" + app, mobileMain: true });
}

/** Open one of an app's spaces (optionally at a screen). */
export function openAppSpace(guildId: string, channelId: string, screen?: string | null, params?: any) {
  if (screen) useApps.setState((s) => ({ spaceDoor: { ...s.spaceDoor, [channelId]: { screen, params, n: Date.now() } } }));
  selectChannel(guildId, channelId);
}

/** Where a share card or a notice leads: the app space it was shared in, or the app's home. */
export function openAppLink(app: string, open: { screen?: string; params?: any } | null | undefined, place?: string | null) {
  const ch = place ? useStore.getState().channels[place] : undefined;
  if (ch && ch.kind === "app" && ch.guild_id && (ch as any).app_id === app) return openAppSpace(ch.guild_id, ch.id, open?.screen, open?.params);
  openApp(app, { kind: "home", screen: open?.screen || null, params: open?.params });
}

/** Open a place an app pointed at (open_place). */
export function openPlace(id: string, tries = 10) {
  const ch = useStore.getState().channels[id];
  // a lobby the app made a moment ago may still be on its way here
  if (!ch) {
    if (tries > 0) setTimeout(() => openPlace(id, tries - 1), 200);
    return;
  }
  if (ch.guild_id) selectChannel(ch.guild_id, ch.id);
  else if (ch.kind === "applobby") openLobby(ch.id);
  else selectChannel(ch.kind === "party" ? "@parties" : "@me", ch.id);
}

// ---- live messages for open screens

type Listener = (msg: any) => void;
const listeners = new Map<string, Set<Listener>>();

export function listen(app: string, fn: Listener) {
  if (!listeners.has(app)) listeners.set(app, new Set());
  listeners.get(app)!.add(fn);
  return () => {
    listeners.get(app)?.delete(fn);
  };
}

export function onAppEvent(t: string, d: any) {
  if (t === "APP_EVENT") {
    for (const fn of listeners.get(d.app) || []) fn(d.msg);
  } else if (t === "APPS_UPDATE") {
    loadApps();
    loadBookmarks();
    loadLobbies();
  } else if (t === "APP_LOBBIES") {
    loadLobbies();
    loadBookmarks();
  } else if (t === "APP_BOOKMARKS") {
    loadBookmarks();
  } else if (t === "APP_DEVICES") {
    window.dispatchEvent(new Event("llamble:app-devices"));
  }
}

/** Llamble's place picker for an app's screens. */
export function pickPlace(app: string, kinds: string[], places: Place[]): Promise<Place | null> {
  return new Promise((resolve) => useApps.setState({ picker: { app, kinds, places: places.filter((p) => kinds.includes(p.kind)), resolve } }));
}

/** A link that opens an app (?app=<id>&screen=<screen>, e.g. a phone home-screen shortcut). */
export function openStartupLink() {
  const q = new URLSearchParams(location.search);
  const app = q.get("app");
  if (!app || !/^[A-Za-z0-9._-]+$/.test(app)) return;
  const screen = q.get("screen");
  openApp(app, screen ? { kind: "shortcut", screen } : { kind: "home" });
}
