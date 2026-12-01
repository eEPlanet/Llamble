// Games: installed game packages, lobbies (protocol llamble-lobby/1) and the game frame.
// The server holds every lobby. A game running in the frame talks to the app only through
// postMessage; the app relays its calls to the server and the server's answers (GAME
// events) back to it. Llamble's own lobby space shows the same lobby from outside the game.
// Real-time games (llamble-rt/1) also stream rt_input / rt_send to their server over the
// gateway (game_rt), and get rt_snap / rt_msg back (GAME_RT events), never through the calls.
// In the desktop apps a game with a build for this computer runs natively instead (checked
// against the store's signature by the app first, see electron/nativegame.cjs): its messages
// come and go over its stdout and stdin, through the same code as the frame's.
import { create } from "zustand";
import { api, session } from "./api";
import { sendGateway } from "./gateway";
import { useStore } from "./store";
import { toast } from "./ui";
import { toggleDeafen, toggleMute, useVoice } from "./voice";

/** Tell the game about Llamble's call (in one, mic, Silent). */
function sendVoice() {
  const v = useVoice.getState();
  toFrame({ op: "voice", in_call: !!v.channelId, muted: !!v.muted, silent: !!v.deafened });
}
useVoice.subscribe((v, p) => {
  if (v.channelId !== p.channelId || v.muted !== p.muted || v.deafened !== p.deafened) sendVoice();
});

export type GameOption = { key: string; label: string; type: string; choices?: { label: string; value: any }[] };
export type StatDef = { id: string; name?: string; kind?: string; higher_is_better?: boolean };
export type GameInfo = {
  id: string; name: string; blurb?: string; slots?: { min: number; max: number; names?: string[] }; options?: GameOption[];
  competitive?: boolean; rotations?: string[]; spectate_modes?: string[]; stats?: StatDef[]; achievements?: number; levels?: boolean;
};
export type GamePackage = {
  id: string; version: string; name: string; studio?: string; publisher?: string; web: boolean; free: boolean;
  /** the client builds it has: web, windows-x64, macos, linux-x64 */
  builds?: string[];
  games: GameInfo[]; seats: { free: boolean; total?: number; used?: number; open?: number; personal?: boolean };
  playing: number; lobbies: number;
};
export type LobbyMember = {
  user: string; name: string; slot: number | null; spectator: boolean; ready: boolean; bot?: boolean; level?: number; away: boolean; waiting: boolean;
  /** "Just watch" */
  sitting_out?: boolean;
  /** place in the next-up queue (1 = next) */
  queue?: number | null;
};
/** What the game says about itself: a short line and a few fields (mode, map, round...). */
export type GameStatus = { line: string; fields: Record<string, string>; picture?: string } | null;
export type TMatch = { id: number; round: number; a: string | null; b: string | null; a_name: string | null; b_name: string | null; wins_a: number; wins_b: number; draws: number; winner: string | null; state: string };
export type Tournament = {
  format: string; seeding: string; best_of: number; state: string; players: { user: string; name: string }[]; matches: TMatch[];
  current: number | null; next: number | null; champion: string | null; out: string[]; rounds: number;
  standings?: { user: string; name: string; points: number; won: number; lost: number; drawn: number }[];
};
export type Lobby = {
  id: string; package: string; game: string; host: string; privacy: string; settings: Record<string, any>; options: Record<string, any>;
  members: LobbyMember[]; slots_free: number; state: string; you: string; origin: string | null;
  status?: GameStatus; queue?: string[]; rotation?: string; tournament?: Tournament | null; slots_max?: number;
};
export type LobbyListing = {
  id: string; game: string; host_name: string; players: number; slots_free: number; privacy: string; settings: Record<string, any>; state: string; options: Record<string, any>;
  status?: GameStatus; slots_max?: number; queue?: number; rotation?: string; tournament?: string | null; can_join?: boolean; can_watch?: boolean;
};
export type GameInvite = { lobby: string; package: string; game: string; from: string; from_name: string; at: number };
type Chat = { from: string; name: string; text: string; spectator: boolean };

type GS = {
  enabled: boolean;
  packages: GamePackage[];
  /** can manage games here (the Master Admin, or someone they allow) */
  manager?: boolean;
  /** the lobby I'm in (any package) */
  lobby: Lobby | null;
  lists: Record<string, LobbyListing[]>;
  seat: Record<string, any> | null;
  chat: Chat[];
  invites: GameInvite[];
  /** the game frame: open game, its address, and whether it's showing */
  frame: {
    package: string; game: string; url: string; shown: boolean; inline?: boolean;
    /** a native build (desktop apps): getting it ready (download, check) or running */
    native?: { status: "preparing" | "running"; done?: number; total?: number; standalone?: boolean };
    /** the game asked for full screen (the game area fills the window or the screen) */
    full?: boolean;
  } | null;
  /** where an inline (watching) game draws: the lobby page's watch area */
  watchEl: HTMLElement | null;
  /** Llamble's invite picker is open for the lobby */
  inviting: boolean;
};

export const useGames = create<GS>(() => ({ enabled: false, packages: [], lobby: null, lists: {}, seat: null, chat: [], invites: [], frame: null, inviting: false, watchEl: null }));

export function pkg(id: string): GamePackage | undefined {
  return useGames.getState().packages.find((p) => p.id === id);
}

export function gameName(pkgId: string, game: string): string {
  return pkg(pkgId)?.games.find((g) => g.id === game)?.name ?? game;
}

/** Can I play this package here: free, instance seats, or my own license. */
export function canPlay(p: GamePackage): boolean {
  return p.free || (p.seats.total ?? 0) > 0 || !!p.seats.personal;
}

export async function loadGames() {
  try {
    const r = await api("/api/games");
    useGames.setState({ enabled: r.enabled, packages: r.packages || [], manager: !!r.manager });
    if (r.my_lobby && !useGames.getState().lobby) call(r.my_lobby.package, { op: "hello" });
  } catch {
    /* not signed in yet, or games off */
  }
}

/** A lobby call (from the app's lobby space, or relayed from the game). */
export async function call(packageId: string, msg: Record<string, any>) {
  try {
    const r = await api("/api/games/call", { body: { package: packageId, msg } });
    if (!r.ok && !frameOpenFor(packageId)) toast(r.message, "error");
    return r;
  } catch (e: any) {
    toast(e?.message || "That didn't work", "error");
    return { ok: false };
  }
}

function frameOpenFor(packageId: string) {
  const f = useGames.getState().frame;
  return !!f && f.package === packageId;
}

// reconnected (or signed in): pick the lobby back up within its grace period
window.addEventListener("llamble:gateway-open", () => setTimeout(loadGames, 500));

// ---------------------------------------------------------------- server events

export function onGameEvent(t: string, d: any) {
  if (t === "GAMES_UPDATE") {
    loadGames();
    return;
  }
  if (t === "GAME_SUGGESTION") {
    toast(`${d.by} suggests adding ${d.title} (Settings → Games on this Llamble)`);
    return;
  }
  if (t === "GAME_INVITE") {
    const inv = { ...d, at: Date.now() } as GameInvite;
    useGames.setState((s) => ({ invites: [inv, ...s.invites.filter((i) => i.lobby !== inv.lobby)].slice(0, 10) }));
    toast(`${d.from_name} invited you to play ${gameName(d.package, d.game)}`);
    return;
  }
  if (t === "GAME_RT") {
    // a real-time game's snaps and messages: straight to its frame, nothing else keeps them
    if (frameOpenFor(d.package) && d.msg && typeof d.msg.op === "string") toFrame(d.msg);
    return;
  }
  if (t !== "GAME") return;
  const msg = d.msg;
  // the game in the frame gets everything for its package
  if (frameOpenFor(d.package)) toFrame(msg);
  const s = useGames.getState();
  switch (msg.op) {
    case "lobby":
      useGames.setState({ lobby: msg.lobby && msg.lobby.id ? msg.lobby : null, ...(msg.lobby?.id !== s.lobby?.id ? { chat: [] } : {}) });
      break;
    case "lobby_list":
      useGames.setState({ lists: { ...s.lists, [d.package]: msg.lobbies } });
      break;
    case "seat":
      useGames.setState({ seat: msg.state === "held" ? null : msg });
      if (msg.state === "offered") toast("A seat is open for you");
      break;
    case "chat":
      useGames.setState({ chat: [...s.chat, msg].slice(-200) });
      break;
    case "tournament":
      if (s.lobby && s.lobby.package === d.package) useGames.setState({ lobby: { ...s.lobby, tournament: msg.tournament } });
      break;
    case "achievement":
      // the game shows its own when it's open
      if (!frameOpenFor(d.package)) toast(`Achievement unlocked: ${msg.name || msg.id}`);
      break;
    case "kicked":
      useGames.setState({ lobby: null, chat: [] });
      toast(msg.reason || "You left the lobby");
      break;
    case "error":
      if (!frameOpenFor(d.package)) toast(msg.message, "error");
      break;
  }
}

// ---------------------------------------------------------------- the game frame
// One code path for both ways a game runs: the web frame (postMessage) and a native build
// (the desktop app relays its stdout and stdin). The app holds everything for the game until
// it says hello.

let frameWin: Window | null = null;
let post: ((msg: any) => void) | null = null;
let queue: any[] = [];
let ready = false;
const nativeGame = () => window.llambleNative?.nativeGame;

function resetBridge(to: ((msg: any) => void) | null, w: Window | null = null) {
  frameWin = w;
  post = to;
  ready = false;
  queue = [];
}

export function setFrameWindow(w: Window | null) {
  resetBridge(w ? (m) => w.postMessage(JSON.stringify(m), "*") : null, w);
}

function toFrame(msg: any) {
  if (!post) return;
  if (!ready) {
    // held until the game says hello (a real-time game's snaps would pile up: keep the last few)
    queue.push(msg);
    if (queue.length > 300) {
      const i = queue.findIndex((m) => m.op === "rt_snap");
      if (i >= 0) queue.splice(i, 1);
    }
    return;
  }
  post(msg);
}

/** Messages from the frame: only from our frame, only strings. */
window.addEventListener("message", (e) => {
  if (!frameWin || e.source !== frameWin || typeof e.data !== "string") return;
  let msg: any;
  try {
    msg = JSON.parse(e.data);
  } catch {
    return;
  }
  fromGame(msg);
});

/** A message from the game (the frame's postMessage, or a native build's stdout). */
function fromGame(msg: any) {
  const f = useGames.getState().frame;
  if (!f || !msg || typeof msg !== "object" || typeof msg.op !== "string") return;
  if (msg.op === "hello") {
    ready = true;
    const p = post;
    for (const m of queue) p?.(m);
    queue = [];
    sendVoice();
  }
  // Llamble's call, from inside the game (a Steam port wires these to Steam's voice instead)
  if (msg.op === "voice_mute") {
    toggleMute();
    return;
  }
  if (msg.op === "voice_silent") {
    toggleDeafen();
    return;
  }
  // the game asks for full screen (or to leave it); the app decides and answers fullscreen {on}
  if (msg.op === "fullscreen") {
    setGameFullscreen(!!msg.on);
    return;
  }
  // the game reports its opening was seen, or the player turned it off or on in its settings
  if (msg.op === "intro") {
    const st = introState(f.package);
    if (msg.seen) st.seen = true;
    if (typeof msg.off === "boolean") st.off = msg.off;
    try {
      localStorage.setItem("llamble.intro." + f.package, JSON.stringify(st));
    } catch {}
    return;
  }
  if (msg.op === "invite") {
    // Llamble's own invite picker: games never see friend lists
    useGames.setState({ inviting: true });
    return;
  }
  if (msg.op === "rt_input" || msg.op === "rt_send") {
    rtOut(f.package, msg);
    return;
  }
  call(f.package, msg);
}

// ---- full screen

let lastFull = false;

/** Full screen for the game: the web frame uses the page's full screen; a native game in the
 *  window fills the Llamble window, which goes full screen; a game started full screen in its
 *  own window switches itself. The game is told the outcome: fullscreen {on}. */
export async function setGameFullscreen(on: boolean) {
  const f = useGames.getState().frame;
  if (!f) return;
  if (f.native) {
    if (!f.native.standalone) {
      await nativeGame()?.fullscreen(on);
      const cur = useGames.getState().frame;
      if (cur && cur.package === f.package) useGames.setState({ frame: { ...cur, full: on } });
    }
    lastFull = on;
    toFrame({ op: "fullscreen", on });
    return;
  }
  const el = document.querySelector(".game-frame");
  try {
    if (on && !document.fullscreenElement) await el?.requestFullscreen?.();
    else if (!on && document.fullscreenElement) await document.exitFullscreen();
  } catch {
    /* refused (no click behind it): the answer says so */
  }
  lastFull = !!document.fullscreenElement;
  toFrame({ op: "fullscreen", on: lastFull });
}

document.addEventListener("fullscreenchange", () => {
  const f = useGames.getState().frame;
  if (!f || f.native) return;
  const on = !!document.fullscreenElement;
  if (on !== lastFull) {
    lastFull = on;
    toFrame({ op: "fullscreen", on });
  }
});

// ---------------------------------------------------------------- real-time games

/** The newest unsent rt_input per session: inputs that arrive before it goes out replace it. */
const rtPending = new Map<string, { package: string; msg: any }>();
let rtFlushing = false;

function rtOut(packageId: string, msg: any) {
  if (msg.op === "rt_send") {
    // reliable and in order
    sendGateway("game_rt", { package: packageId, msg });
    return;
  }
  rtPending.set(`${packageId}|${msg.session ?? ""}`, { package: packageId, msg });
  if (rtFlushing) return;
  rtFlushing = true;
  setTimeout(() => {
    rtFlushing = false;
    for (const p of rtPending.values()) sendGateway("game_rt", p);
    rtPending.clear();
  }, 0);
}

// Esc leaves a native game's full screen when Llamble has the keyboard
window.addEventListener("keydown", (e) => {
  const f = useGames.getState().frame;
  if (e.key === "Escape" && f?.native && f.full) setGameFullscreen(false);
});

// ---- native builds (desktop apps)

/** Where the game area is in the page (CSS pixels), kept for the next launch and sent to the app. */
let area: { x: number; y: number; w: number; h: number; shown: boolean } | null = null;

export function reportGameArea(r: { x: number; y: number; w: number; h: number; shown: boolean }) {
  area = r;
  if (useGames.getState().frame?.native?.status === "running") nativeGame()?.area(r);
}

/** "Start games full screen" (My Settings → Games; this device only). */
export function startFullscreen(): boolean {
  return localStorage.getItem("llamble.games.fullscreen") === "1";
}
export function setStartFullscreen(on: boolean) {
  localStorage.setItem("llamble.games.fullscreen", on ? "1" : "0");
}

nativeGame()?.on((v) => {
  const f = useGames.getState().frame;
  if (!f?.native || (v.package && v.package !== f.package)) return;
  if (v.type === "msg") fromGame(v.msg);
  else if (v.type === "progress") useGames.setState({ frame: { ...f, native: { ...f.native, done: v.done, total: v.total } } });
  else if (v.type === "fullscreen" && !v.on && f.full) {
    // the window left full screen by itself
    useGames.setState({ frame: { ...f, full: false } });
    lastFull = false;
    toFrame({ op: "fullscreen", on: false });
  } else if (v.type === "exit") {
    // like a dropped connection: the lobby and your seat wait (the server's grace period),
    // and opening the game again picks up where it was
    resetBridge(null);
    useGames.setState({ frame: null });
    if (f.full) nativeGame()?.fullscreen(false);
    if (useGames.getState().lobby?.package === f.package) toast("The game closed. Open it again from the lobby to pick up where you were.");
  }
});

/** Run the package's build for this computer. False when it can't (then the web build may). */
async function openNative(p: GamePackage, game: string, ctx: Record<string, any>, inline: boolean): Promise<boolean> {
  const nat = nativeGame()!;
  closeGame();
  try {
    const r = await api(`/api/games/play/${encodeURIComponent(p.id)}?platform=${encodeURIComponent(nat.platform)}`, { method: "POST" });
    useGames.setState({ frame: { package: p.id, game, url: "", shown: true, inline, native: { status: "preparing" } } });
    resetBridge((m) => nat.send(m));
    const res = await nat.start({
      server: session.server || location.origin, base: r.base, package: p.id, version: r.version, platform: nat.platform, ctx,
      fullscreen: startFullscreen(), area: area ?? undefined,
    });
    const f = useGames.getState().frame;
    if ("error" in res) {
      if (f?.package === p.id && f.native) {
        resetBridge(null);
        useGames.setState({ frame: null });
      }
      toast(p.web ? `${res.error}. Opening the web version.` : res.error, "error");
      return false;
    }
    if (f?.package === p.id && f.native) {
      useGames.setState({ frame: { ...f, native: { status: "running", standalone: res.standalone } } });
      if (area) nat.area(area);
    }
    return true;
  } catch (e: any) {
    if (useGames.getState().frame?.native) {
      resetBridge(null);
      useGames.setState({ frame: null });
    }
    toast(e?.message || "The game couldn't open", "error");
    return false;
  }
}

function introState(packageId: string): { seen: boolean; off: boolean } {
  try {
    const v = JSON.parse(localStorage.getItem("llamble.intro." + packageId) || "{}");
    if (v && typeof v === "object") return { seen: !!v.seen, off: !!v.off };
  } catch {}
  return { seen: false, off: false };
}

/** Open a game. With a lobby, it goes straight to that lobby. */
export async function openGame(packageId: string, game: string, lobby?: string, inline = false) {
  const p = pkg(packageId);
  const nat = nativeGame();
  // the desktop apps run the build for this computer when there is one (no prompt)
  const native = !!p && !!nat && !!p.builds?.includes(nat.platform);
  if (!p || (!p.web && !native)) {
    toast("This game has no version for this device yet", "error");
    return;
  }
  const ctx: Record<string, string | number> = { game };
  if (lobby) ctx.lobby = lobby;
  // the publisher's opening: the game's frame can't remember anything, so Llamble keeps
  // whether it was seen (then it can be skipped) and whether the player turned it off
  const intro = introState(packageId);
  if (intro.seen) ctx.intro_seen = 1;
  if (intro.off) ctx.intro_off = 1;
  if (inline) ctx.watch = 1;
  if (native && ((await openNative(p, game, ctx, inline)) || !p.web)) return;
  try {
    closeGame();
    const r = await api(`/api/games/play/${encodeURIComponent(packageId)}`, { method: "POST" });
    // the apps (Windows, Android) load Llamble from their own files: the game comes from the server
    const url = `${session.server}${r.url}?llamble=${encodeURIComponent(JSON.stringify(ctx))}`;
    useGames.setState({ frame: { package: packageId, game, url, shown: true, inline } });
  } catch (e: any) {
    toast(e?.message || "The game couldn't open", "error");
  }
}

export function showFrame(shown: boolean) {
  const f = useGames.getState().frame;
  if (f) useGames.setState({ frame: { ...f, shown, inline: shown ? false : f.inline } });
}

/** Close the game. The lobby stays (and your seat) until you leave it. */
export function closeGame() {
  const f = useGames.getState().frame;
  if (f?.native) {
    nativeGame()?.stop();
    if (f.full) nativeGame()?.fullscreen(false);
  }
  resetBridge(null);
  useGames.setState({ frame: null });
}

// ---------------------------------------------------------------- starting a game

/** Host a lobby: from Home → Games, a hub, or a call (origin = the call's channel). */
export async function hostLobby(packageId: string, game: string, origin?: string) {
  const r = await call(packageId, { op: "host", game, ...(origin ? { origin, privacy: "invite" } : {}) });
  if (r.ok) openGameHub(packageId);
  return r;
}

export async function joinLobby(packageId: string, id: string, spectate = false) {
  const r = await call(packageId, { op: "join", id, spectate });
  if (r.ok) openGameHub(packageId);
  return r;
}

export function leaveLobby() {
  const l = useGames.getState().lobby;
  if (!l) return;
  call(l.package, { op: "leave" });
  useGames.setState({ lobby: null, chat: [], seat: null });
  const f = useGames.getState().frame;
  if (f && f.package === l.package) closeGame();
}

/** The game's hub in the side panel. */
export function openGameHub(packageId: string) {
  useStore.setState({ selectedGuild: "@game:" + packageId });
}

export const isGameHub = (g: string) => g.startsWith("@game:");
export const hubPackage = (g: string) => g.slice("@game:".length);

/** Hubs to show in the side panel: games someone here is playing (that I can play), and mine. */
export function shownHubs(s: GS): GamePackage[] {
  return s.packages.filter((p) => (s.lobby?.package === p.id) || ((p.playing > 0 || p.lobbies > 0) && canPlay(p)));
}
