// Games: installed game packages, lobbies (protocol llamble-lobby/1) and the game frame.
// The server holds every lobby. A game running in the frame talks to the app only through
// postMessage; the app relays its calls to the server and the server's answers (GAME
// events) back to it. Llamble's own lobby space shows the same lobby from outside the game.
// Real-time games (llamble-rt/1) also stream rt_input / rt_send to their server over the
// gateway (game_rt), and get rt_snap / rt_msg back (GAME_RT events), never through the calls.
// Binary frames ({rt: ArrayBuffer} from the frame, LLRT lines from a native build) go as binary
// messages on the same socket, with a small header (docs/REALTIME_PROTOCOL.md section 10).
// In the desktop apps a game with a build for this computer runs natively instead (checked
// against the store's signature by the app first, see electron/nativegame.cjs): its messages
// come and go over its stdout and stdin, through the same code as the frame's.
import { answerSave, isSaveOp, rememberAccount } from "./saves";
import { create } from "zustand";
import { api, session } from "./api";
import { binaryHandler, sendGateway, sendGatewayBinary } from "./gateway";
import { directFor, onDirect, onHostEvent, sendDirect, sendDirectBin } from "./gamehosting";
import { onGameAsk, onStillHere } from "./gameask";
import { forFreshGame, hold } from "./framequeue";
import { onLobbyVoiceOff, onVoiceRooms, onVoiceRoute, setGameVoiceWanted, useGameVoice, type VoicePeople, type VoiceRoute } from "./gamevoice";
import { selectChannel, showMobileNav, useStore } from "./store";
import { useCalls } from "./calls";
import { toast } from "./ui";
import { toggleDeafen, toggleMute, useVoice } from "./voice";
import { hotkeyLabel } from "./overlay";

/** Tell the game about Llamble's call (in one, mic, Silent) and which game voice room your
 *  voice is in (room, team, hear: who you can hear; state: alive or out of the match; rooms:
 *  every game voice room you're in and whether you may talk there). */
function sendVoice() {
  const v = useVoice.getState();
  const g = useGameVoice.getState();
  const msg: Record<string, any> = { op: "voice", in_call: !!v.channelId || !!g.joined, muted: !!v.muted, silent: !!v.deafened };
  const r = g.route;
  if (r) {
    // the game room only counts once this device is in it; otherwise the call
    const inRoom = r.game_room && !!g.joined;
    msg.room = inRoom ? r.room : v.channelId ? "main" : null;
    msg.team = inRoom ? (r.team ?? null) : null;
    msg.hear = inRoom ? r.hear || [] : [];
    msg.game_room = r.game_room;
    msg.state = r.state ?? "alive";
    msg.rooms = inRoom ? g.joinedRooms : [];
  }
  toFrame(msg);
}
useVoice.subscribe((v, p) => {
  if (v.channelId !== p.channelId || v.muted !== p.muted || v.deafened !== p.deafened) sendVoice();
});
useGameVoice.subscribe((v, p) => {
  if (v.route !== p.route || v.joined !== p.joined || v.joinedRooms !== p.joinedRooms) sendVoice();
});

export type GameOption = {
  key: string; label: string; type: string; choices?: { label: string; value: any }[]; default?: any; min?: number; max?: number;
  /** the settings sheet: its group, a line of help, under "More settings", shown only when another option has a value */
  group?: string; help?: string; advanced?: boolean; shown_if?: Record<string, any>;
  /** asked when a new lobby is made (most options aren't) */
  ask_each_time?: boolean;
};
export type OptionGroup = { id: string; label: string; help?: string };
export type GamePreset = { id: string; label: string; help?: string; values: Record<string, any>; default?: boolean };
/** A match as a series of rounds, counted by Llamble: a number of rounds, first to N wins, or until the host ends it. */
export type SeriesDef = { ends: "rounds" | "first_to" | "host"; rounds?: number; target?: number };
export type LobbySeries = { ends: string; rounds: number | null; target: number | null; round: number; wins: Record<string, number> };
/** An extra voice channel in a lobby ("+ New voice channel"). */
export type LobbyChannel = { id: string; name: string; by: string; private: boolean; in: string[]; may_join: boolean };
export type StatDef = { id: string; name?: string; kind?: string; higher_is_better?: boolean };
export type GameInfo = {
  id: string; name: string; blurb?: string; slots?: { min: number; max: number; names?: string[] }; options?: GameOption[];
  competitive?: boolean; rotations?: string[]; spectate_modes?: string[]; stats?: StatDef[]; achievements?: number; levels?: boolean;
  bots?: { fill?: boolean; levels?: number[]; level_names?: string[] } | null;
  /** age rating: e, e10, t, m, ao */
  rating?: string;
  /** a game an add-on brings (its id) */
  addon?: string | null;
  /** game types the studio picked (racing, board, party...) */
  genres?: string[] | null;
  /** where the game's options are set: Llamble's settings sheet ("llamble") or the game's own lobby ("game") */
  options_in?: "llamble" | "game";
  option_groups?: OptionGroup[];
  presets?: GamePreset[];
  series?: SeriesDef | null;
  voice?: { in_game?: string } | null;
  /** "device": it has a mode for one player that runs on their device alone */
  solo?: "device" | null;
  /** "device": its saves stay on the device */
  saves?: "device" | null;
};
export type GamePackage = {
  id: string; version: string; name: string; studio?: string; publisher?: string; web: boolean; free: boolean;
  /** the client builds it has: web, windows-x64, macos, linux-x64 */
  builds?: string[];
  /** each build's download size in bytes */
  sizes?: Record<string, number>;
  games: GameInfo[];
  /** shared seats (total, used, open), your own copy, reserved seats (never in the shared line),
   * idle reserved seats their owners share, and each lend's seats here */
  seats: {
    free: boolean; total?: number; used?: number; open?: number; personal?: boolean;
    reserved?: number; reserved_used?: number; idle_shared?: number; my_reserved?: boolean;
    lends?: { license: string; owner_name: string; seats: number | null; unlimited: boolean; reserved: number; share_idle: boolean; mine: boolean }[];
  };
  playing: number; lobbies: number;
  /** your own copy (its store slug): it plays from the Llamble Store, nothing of it is on this Llamble */
  own?: string | null;
  /** its add-ons: installed here (or owned), included with the game, your own copy, the pool's seats here */
  addons?: GameAddon[];
  /** the store's details (refreshed without a download) */
  store?: { title?: string; tagline?: string; description?: string; cover?: string | null; pictures?: string[]; page?: string; rating?: string } | null;
  /** changes with every install: added to addresses the apps cache */
  build?: string;
  /** (managers) a new version: "available" (ask first), "queued" (installs between matches), "failed" */
  update?: { status: "available" | "queued" | "failed"; version?: string; error?: string | null } | null;
};
/** (managers) a game hidden because the store raised its rating above this Llamble's limit */
export type HeldGame = { id: string; name: string; rating: string; version: string };
export type GameAddon = {
  id: string; name: string; installed: boolean; included: boolean; free?: boolean; kind?: "content" | "games"; mine?: boolean;
  /** seats lent here, added up (null with unlimited) */
  pool?: number | null; unlimited?: boolean;
};
/** An add-on in a lobby: on or off (the host's choice), and whether everyone playing is covered. */
export type LobbyAddon = {
  id: string; name: string; on: boolean; included: boolean; free: boolean; kind: "content" | "games";
  need: number; pool_free: number; short: number; ready: boolean; uncovered: string[]; why: string | null;
  /** people here who have it without a seat from the pool */
  owners?: string[];
};
export type LobbyMember = {
  user: string; name: string; slot: number | null; spectator: boolean; ready: boolean; bot?: boolean; level?: number; away: boolean; waiting: boolean;
  /** still downloading the game onto their device: nobody can be Ready until it's done */
  download?: { done: number; total: number } | null;
  /** games with teams */
  team?: number | null; role?: string | null;
  /** "Just watch" */
  sitting_out?: boolean;
  /** place in the next-up queue (1 = next) */
  queue?: number | null;
  /** in the lobby's own voice instead of its call */
  moved?: boolean;
  /** tapped back to their call after others joined */
  stay_call?: boolean;
  /** a spectator listening to this team */
  listen_team?: number | null;
  /** in one of the lobby's extra voice channels */
  channel?: string | null;
};
/** What the game says about itself: a short line and a few fields (mode, map, round...). */
export type GameStatus = { line: string; fields: Record<string, string>; picture?: string } | null;
export type TMatch = { id: number; round: number; a: string | null; b: string | null; a_name: string | null; b_name: string | null; wins_a: number; wins_b: number; draws: number; winner: string | null; state: string };
export type Tournament = {
  format: string; seeding: string; best_of: number; state: string; players: { user: string; name: string }[]; matches: TMatch[];
  current: number | null; next: number | null; champion: string | null; out: string[]; rounds: number;
  standings?: { user: string; name: string; points: number; won: number; lost: number; drawn: number }[];
};
/** Where a lobby was started: a DM or party call, a server's voice room, or Games. */
export type LobbyOrigin = { kind: "dm" | "party" | "voice_room" | "games" | "private" | "space"; channel?: string | null; guild?: string | null; name?: string | null };
/** Who can get into a lobby: invited people, open (with a reach), a party's or DM's people,
 *  a space's people, or a call's or server's people (lobbies from a voice room). */
export type LobbyAccess = "invited" | "open" | "party" | "space" | "call" | "server";
/** Where an open lobby shows: this Llamble, sister Llambles, the network. */
export type Reach = "here" | "sisters" | "network";
/** Who may join without an invite: anyone, the server's people, the people in the call or
 *  voice room it started from, or invited people only. */
export type JoinRule = "open" | "server" | "call" | "members" | "invite" | "space";
export type Lobby = {
  id: string; package: string; game: string; host: string; privacy: string; settings: Record<string, any>; options: Record<string, any>;
  members: LobbyMember[]; slots_free: number; state: string; you: string; origin: LobbyOrigin | null;
  join?: JoinRule; join_options?: JoinRule[];
  status?: GameStatus; queue?: string[]; rotation?: string; tournament?: Tournament | null; slots_max?: number;
  /** games with teams: the team boxes, the roles in each, team sizes, and whether names are custom */
  teams?: LobbyTeam[]; roles?: TeamRole[]; team_size?: { min: number; max: number }; team_names?: "custom" | "fixed";
  /** a real-time game (its own server): the host can stop it */
  realtime?: boolean;
  /** spectators the host lets listen to a team (competitive games) */
  listeners?: string[];
  competitive?: boolean;
  /** the game's voice rules (team voice) */
  voice?: { in_game: string; spectators: string; lobby: string; dead?: string; dead_options?: string[] };
  /** add-ons for this game, and the ones in the match being played */
  addons?: LobbyAddon[]; addons_active?: string[];
  access?: LobbyAccess; reach?: Reach[];
  /** the settings in one line ("Classic · 8 rounds · Spectators on"), the preset picked, and where options are set */
  summary?: string; preset?: string | null; options_in?: "llamble" | "game";
  series?: LobbySeries | null;
  channels?: LobbyChannel[];
  /** the game's program: running, not running, or hosted by a player (never called a server) */
  program?: "running" | "not_running" | "hosted";
  hosting?: { by: "llamble" | "player"; host_name?: string };
  invited?: string[];
};
export type LobbyTeam = { index: number; name: string; slots: number[]; captain: string | null };
export type TeamRole = { id: string; name: string; required: boolean; bot: boolean; help?: string };
export type LobbyListing = {
  id: string; game: string; host_name: string; players: number; slots_free: number; privacy: string; settings: Record<string, any>; state: string; options: Record<string, any>;
  status?: GameStatus; slots_max?: number; queue?: number; rotation?: string; tournament?: string | null; can_join?: boolean; can_watch?: boolean;
  /** may not join, but may ask its host ("Ask to join") */
  can_ask?: boolean; rating?: string; genres?: string[] | null;
  join?: JoinRule; origin?: LobbyOrigin; package?: string;
  /** from /api/games/lobbies: your own lobby, and the game's name */
  mine?: boolean; game_name?: string | null;
  access?: LobbyAccess; reach?: Reach[]; summary?: string;
  /** who's in it now (names) */
  here?: string[]; invited?: boolean; origin_name?: string | null;
};
/** A game space in one of your servers: the same place every time. */
export type GameSpace = {
  channel: string; guild: string; guild_name: string; name: string; game: string | null; access: "public" | "private"; locked: boolean;
  here: string[]; usually: string[]; lobby: string | null; state: string | null;
};
/** Opening a game from the library: the places to pick from. */
export type Places = {
  open: { here: LobbyListing[]; sisters: LobbyListing[]; network: LobbyListing[] };
  mine: LobbyListing[]; spaces: GameSpace[]; reach_allowed: Reach[];
};
export type GameInvite = { lobby: string; package: string; game: string; from: string; from_name: string; at: number };
type Chat = { from: string; name: string; text: string; spectator: boolean; at?: number };

/** A game kept on this computer (desktop app): My Settings → Games → Installed games. */
export type DeviceGame = { package: string; name: string; version: string; platform: string; size: number };
type GS = {
  /** games kept on this computer, by package (desktop app) */
  device?: Record<string, DeviceGame>;
  /** downloads from the game page, by package */
  downloads?: Record<string, { done: number; total: number; error?: string }>;
  enabled: boolean;
  packages: GamePackage[];
  /** can manage games here (the Master Admin, or someone they allow) */
  manager?: boolean;
  /** (managers) games hidden by a new rating from the store, until an admin OKs it */
  held?: HeldGame[];
  /** the lobby I'm in (any package) */
  lobby: Lobby | null;
  lists: Record<string, LobbyListing[]>;
  /** the lobby sheet that is open (Settings, Who can join, Keep it) */
  lobbySheet: LobbySheet;
  /** looking at the list of lobbies while still in one (the hub's "Lobbies" row) */
  browsing: boolean;
  seat: Record<string, any> | null;
  chat: Chat[];
  invites: GameInvite[];
  /** the game frame: open game, its address, and whether it's showing */
  frame: {
    package: string; game: string; url: string; shown: boolean; inline?: boolean;
    /** a native build (desktop apps): getting it ready (download, check) or running */
    native?: { status: "preparing" | "running" | "failed"; done?: number; total?: number; standalone?: boolean; error?: string };
    /** the game asked for full screen (the game area fills the window or the screen) */
    full?: boolean;
    /** your own copy, played from the Llamble Store (nothing on this Llamble, no lobby) */
    own?: string;
  } | null;
  /** the Llamble panel over a full-screen game (its hotkey, or the tab at the top edge) */
  panel: boolean;
  /** where an inline (watching) game draws: the lobby page's watch area */
  watchEl: HTMLElement | null;
  /** Llamble's invite picker is open for the lobby */
  inviting: boolean;
  /** the game server's standings (real-time games), shown on the lobby page */
  standings: { session: string; rows: Record<string, any>[] } | null;
  /** bumped when the lobbies started from a call or voice room change (its Join buttons) */
  roomLobbies: number;
  /** starting a lobby while in a DM or party call: who comes along, and its voice */
  starting: { package: string; game: string; channel: string; bring: boolean; voice: "keep" | "move"; then?: "open" } | null;
  /** the DM or party whose game launcher is open */
  launcher: string | null;
};

export type LobbySheet = null | "settings" | "access" | "keep";
export const useGames = create<GS>(() => ({ lobbySheet: null, browsing: false, enabled: false, packages: [], lobby: null, lists: {}, seat: null, chat: [], invites: [], frame: null, panel: false, inviting: false, watchEl: null, standings: null, roomLobbies: 0, starting: null, launcher: null }));

/** Age ratings, lowest first. */
export const RATINGS: [string, string][] = [
  ["e", "Everyone"],
  ["e10", "Everyone 10+"],
  ["t", "Teen"],
  ["m", "Mature 17+"],
  ["ao", "Adults only"],
];
export const ratingName = (r?: string) => RATINGS.find(([k]) => k === r)?.[1] ?? "";

export function pkg(id: string): GamePackage | undefined {
  return useGames.getState().packages.find((p) => p.id === id);
}

export function gameName(pkgId: string, game: string): string {
  return pkg(pkgId)?.games.find((g) => g.id === game)?.name ?? game;
}

/** Can I play this package here: free, instance seats, or my own license. */
export function canPlay(p: GamePackage): boolean {
  return !!p.own || p.free || (p.seats.total ?? 0) > 0 || !!p.seats.personal;
}

/** The Games page opened: ask the store about updates (the server does it at most every few
 *  minutes), then show what's here. */
export async function checkGameUpdates(now = false) {
  try {
    await api("/api/games/updates/check", { body: now ? {} : { soft: true } });
  } catch (e: any) {
    if (now) toast(e?.message || "Couldn't check for updates", "error");
  }
  await loadGames();
}

/** (managers) install a game's update now, or as soon as no match uses that version. */
export async function updateGame(id: string) {
  try {
    const r = await api(`/api/games/updates/${encodeURIComponent(id)}/apply`, { method: "POST" });
    toast(r.updated ? "Updated" : r.waiting ? "It updates when the matches on this version end" : "Updating…");
  } catch (e: any) {
    toast(e?.message || "The update didn't install", "error");
  }
  await loadGames();
}

/** (admins) show a game whose store rating went above this Llamble's limit. */
export async function okGameRating(id: string) {
  try {
    await api(`/api/games/updates/${encodeURIComponent(id)}/rating-ok`, { method: "POST" });
  } catch (e: any) {
    toast(e?.message || "That didn't work", "error");
  }
  await loadGames();
}

export async function loadGames() {
  try {
    const r = await api("/api/games");
    useGames.setState({ enabled: r.enabled, packages: r.packages || [], manager: !!r.manager, held: r.held || [] });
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

// reconnected (or signed in): pick the lobby back up within its grace period. Whatever was sent
// while the connection was down (lobby changes, a match starting, the full snap a real-time
// game needs) is gone, and when the old connection hadn't closed yet on the server nothing is
// sent again by itself: so hello again. The server answers with the lobby, start if a match
// began that the open game hasn't had, and a fresh full snap for a real-time game.
window.addEventListener("llamble:gateway-open", () =>
  setTimeout(() => {
    const l = useGames.getState().lobby;
    if (l) call(l.package, { op: "hello", resync: true, lobby: l.id, ...(frameOpenFor(l.package) && frameSession ? { session: frameSession } : {}) });
    loadGames();
  }, 500),
);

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
  if (t === "GAME_ASK") {
    // someone in your call asks you to join their lobby (or move to its voice)
    onGameAsk(d);
    return;
  }
  if (t === "GAME_PULLED") {
    // started from a DM or party call you're in: you're in its lobby already
    toast(`${d.from_name} started ${gameName(d.package, d.game)}: you're in the lobby`);
    if (!useGames.getState().frame) openGameHub(d.package);
    return;
  }
  if (t === "GAME_LOBBIES") {
    useGames.setState((s) => ({ roomLobbies: s.roomLobbies + 1 }));
    return;
  }
  if (t === "GAME_HOST" || t === "GAME_LINK") {
    // player-hosted games: this PC hosts, or a direct link to the host (desktop apps)
    onHostEvent(t, d);
    return;
  }
  if (t === "GAME_RT") {
    // a real-time game's snaps and messages (and rt_rates when the server's rates change):
    // straight to its frame, nothing else keeps them
    if (frameOpenFor(d.package) && d.msg && typeof d.msg.op === "string") toFrame(d.msg);
    return;
  }
  if (t === "GAME_SERVER_WARNING") {
    // a game's server can't keep its tick rate here (for the people who manage games)
    if (d?.text) toast(`${d.text} (Settings → Games on this Llamble)`, "error");
    return;
  }
  if (t !== "GAME") return;
  const msg = d.msg;
  if (msg?.op === "voice_route") {
    // where your voice goes (team voice): the game hears it as part of its voice event
    onVoiceRoute(msg as VoiceRoute);
    return;
  }
  if (msg?.op === "lobby_voice") {
    // your lobby voice ended on the server (you joined a voice room, maybe on another device)
    if (!msg.on) onLobbyVoiceOff(msg.lobby);
    return;
  }
  if (msg?.op === "open_game") {
    // the host pressed Start and you're playing: the game opens now, for everyone at once
    autoOpen(d.package, msg);
    return;
  }
  if (msg?.op === "voice_rooms") {
    // who is in which game voice room: for Llamble's lobby page only
    onVoiceRooms(msg as VoicePeople);
    return;
  }
  // the game in the frame gets everything for its package
  if (frameOpenFor(d.package)) {
    // a real-time game's session: binary frames for it go to the frame
    if (msg.op === "start" && msg.session) {
      setRtSession(msg.session);
      frameSession = msg.session;
    }
    toFrame(msg);
  }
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
    case "chat_log":
      // the lobby's chat so far (coming back, or coming into a space's lobby)
      useGames.setState({ chat: (msg.lines || []).slice(-200) });
      break;
    case "kept": {
      const k = msg.kept || {};
      const left = (k.left_out || []) as string[];
      toast(`Kept as ${k.name} in ${k.guild_name}${left.length ? `. Not in that server, so not added: ${left.join(", ")}` : ""}`);
      // to the space (a new server arrives on the gateway first)
      if (k.guild && k.channel) setTimeout(() => useStore.getState().guilds[k.guild] && selectChannel(k.guild, k.channel), 400);
      break;
    }
    case "round_end":
      // a series goes on: the next round starts by itself
      if (!frameOpenFor(d.package) && msg.series) toast(`Round ${msg.series.round} over. The next one starts in a moment.`);
      break;
    case "tournament":
      if (s.lobby && s.lobby.package === d.package) useGames.setState({ lobby: { ...s.lobby, tournament: msg.tournament } });
      break;
    case "achievement":
      // the game shows its own when it's open
      if (!frameOpenFor(d.package)) toast(`🏆 Achievement unlocked: ${msg.name || msg.id}${msg.description ? ` · ${msg.description}` : ""}`);
      break;
    case "standings":
      useGames.setState({ standings: { session: msg.session, rows: msg.rows || [] } });
      break;
    case "notice":
      // an idle lobby: "Still here?" (Llamble asks, even while the game is open)
      if (msg.code === "still_here" || msg.code === "still_here_ok") {
        const l = s.lobby;
        if (l) onStillHere(l.package, l.id, l.game, msg.code === "still_here");
        break;
      }
      // the game shows its own when it's open
      if (!frameOpenFor(d.package) && msg.text) toast(msg.text);
      break;
    case "start":
      if (s.standings && s.standings.session !== msg.session) useGames.setState({ standings: null });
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

// ---------------------------------------------------------------- Start opens the game

/** A Start that's waiting for this device to be looked at (a phone in a pocket, a hidden tab). */
let openWhenShown: { package: string; game: string; lobby: string } | null = null;

/** Start opens the game for everyone playing (open_game: only to people with a slot, only when
 *  a match starts): as if each pressed Open game (or Back to the game). A device nobody is
 *  looking at opens it when it's shown again, if that match is still on. */
function autoOpen(packageId: string, msg: any) {
  const lobby = typeof msg.lobby === "string" ? msg.lobby : useGames.getState().lobby?.id;
  const game = typeof msg.game === "string" ? msg.game : useGames.getState().lobby?.game;
  if (!lobby || !game) return;
  // your own copy being opened by Play: that opens the frame itself
  if (ownOpening === packageId) return;
  if (document.visibilityState === "hidden") {
    openWhenShown = { package: packageId, game, lobby };
    return;
  }
  openWhenShown = null;
  const f = useGames.getState().frame;
  if (f && f.package === packageId && !f.inline) {
    if (!f.shown) showFrame(true);
    return;
  }
  openGame(packageId, game, lobby);
}

document.addEventListener("visibilitychange", () => {
  const w = openWhenShown;
  if (document.visibilityState !== "visible" || !w) return;
  openWhenShown = null;
  const l = useGames.getState().lobby;
  if (l && l.id === w.lobby && l.package === w.package && l.state === "playing") autoOpen(w.package, w);
});

// ---------------------------------------------------------------- the game frame
// One code path for both ways a game runs: the web frame (postMessage) and a native build
// (the desktop app relays its stdout and stdin). The app holds everything for the game until
// it says hello.

let frameWin: Window | null = null;
let post: ((msg: any) => void) | null = null;
let queue: any[] = [];
let ready = false;
/** the match the open game was given (start): a hello after a reconnect doesn't start it again */
let frameSession: string | null = null;
export const nativeGame = () => window.llambleNative?.nativeGame;

function resetBridge(to: ((msg: any) => void) | null, w: Window | null = null) {
  frameWin = w;
  post = to;
  ready = false;
  queue = [];
  frameSession = null;
  gameOverlayHook.reset?.();
}

/** The overlay a full-screen game draws itself (gameoverlay.ts): its messages, and a new game. */
export const gameOverlayHook: { msg?: (m: any) => void; reset?: () => void } = {};

/** A message for the open game (held until it says hello, like every other). */
export function sendToGame(msg: any) {
  toFrame(msg);
}

export function setFrameWindow(w: Window | null) {
  // lobby messages are JSON strings; binary real-time frames are {rt: ArrayBuffer, ...} objects
  // whose buffer is handed over (transferred, not copied)
  resetBridge(w ? (m) => (m.rt instanceof ArrayBuffer ? w.postMessage(m, "*", [m.rt]) : w.postMessage(JSON.stringify(m), "*")) : null, w);
}

function toFrame(msg: any) {
  if (!post) return;
  if (!ready) {
    // held until the game says hello (a full snap is never dropped: framequeue.ts)
    queue = hold(queue, msg);
    return;
  }
  post(msg);
}

/** Messages from the frame: only from our frame; JSON strings, or binary real-time frames. */
window.addEventListener("message", (e) => {
  if (!frameWin || e.source !== frameWin) return;
  if (e.data && typeof e.data === "object" && e.data.rt instanceof ArrayBuffer) {
    const f = useGames.getState().frame;
    if (f) rtBinOut(e.data);
    return;
  }
  if (typeof e.data !== "string") return;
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
    for (const m of forFreshGame(queue)) p?.(m);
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
  // the lobby's voice room, from inside the game (like "Join lobby voice" on the lobby page)
  if (msg.op === "voice_join" || msg.op === "voice_leave") {
    const r = useGameVoice.getState().route;
    const lobby = r?.lobby ?? useGames.getState().lobby?.id ?? null;
    setGameVoiceWanted(msg.op === "voice_join" ? lobby : null);
    return;
  }
  // the game's saves, kept on this device (saves.ts). The answer goes only to the game that asked
  if (isSaveOp(msg.op)) {
    const p = post;
    answerSave({ package: f.package, name: pkg(f.package)?.store?.title || pkg(f.package)?.name || f.package, version: pkg(f.package)?.version }, msg).then((r) => post === p && toFrame(r));
    return;
  }
  // the game draws Llamble's overlay itself (the SDK's LlambleOverlay layer): see gameoverlay.ts
  if (msg.op === "overlay" || msg.op.startsWith("overlay_")) {
    gameOverlayHook.msg?.(msg);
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
  if (msg.op === "exit") {
    // the game's own way out ("Exit to Llamble", the SDK's exit_game()): like Close on the
    // panel, the game closes and Llamble shows again; the lobby and the seat stay (a game that
    // also leaves sends leave first)
    closeGame();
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
  if (msg.op === "coord_send") {
    // a coordinated game's own netcode, through the relay (direct links for coordinated games
    // come later)
    sendGateway("game_coord", { package: f.package, msg });
    return;
  }
  call(f.package, msg);
}

// ---- full screen

let lastFull = false;
/** the desktop apps: the whole Llamble window goes full screen (no click needed behind it) */
const desk = () => (window.llambleNative?.fullscreen ? window.llambleNative : null);

/** Full screen for the game, for real (the screen, not a big window):
 *  - desktop app, web or native build in the window: the Llamble window goes full screen and
 *    the game area fills it (its bar goes away);
 *  - a native game started full screen in its own window switches itself;
 *  - browsers: the page's full screen on the game area.
 *  The game is told the outcome: fullscreen {on}. Going full screen shows how to get back. */
export async function setGameFullscreen(on: boolean) {
  const f = useGames.getState().frame;
  if (!f) return;
  if (f.native?.standalone) {
    lastFull = on;
    toFrame({ op: "fullscreen", on });
    return;
  }
  const d = desk();
  if (f.native || d) {
    try {
      if (d) await d.fullscreen!(on);
      else await nativeGame()?.fullscreen(on);
    } catch {
      on = false;
    }
    const cur = useGames.getState().frame;
    if (cur && cur.package === f.package) useGames.setState({ frame: { ...cur, full: on }, panel: false });
    if (on && !lastFull) fullNote();
    lastFull = on;
    toFrame({ op: "fullscreen", on });
    return;
  }
  const el = document.querySelector(".game-frame:not(.inline)");
  try {
    if (on && !document.fullscreenElement) await el?.requestFullscreen?.();
    else if (!on && document.fullscreenElement) await document.exitFullscreen();
  } catch {
    /* refused (no click behind it): the answer says so */
  }
  browserFull();
}

/** The browser's full screen changed (asked, Esc, F11): the frame and the game follow. */
function browserFull() {
  const f = useGames.getState().frame;
  if (!f || f.native || desk()) return;
  const on = !!document.fullscreenElement;
  if (!!f.full !== on) useGames.setState({ frame: { ...f, full: on }, panel: false });
  if (on && !lastFull) fullNote();
  if (on !== lastFull) {
    lastFull = on;
    toFrame({ op: "fullscreen", on });
  }
}
document.addEventListener("fullscreenchange", browserFull);

// the Llamble window left full screen by itself (the system, F11): the game area gets its bar back
desk()?.onFullscreen?.((on) => {
  const f = useGames.getState().frame;
  if (on || !f || !f.full || f.native?.standalone) return;
  useGames.setState({ frame: { ...f, full: false }, panel: false });
  lastFull = false;
  toFrame({ op: "fullscreen", on: false });
});

/** The way back, said as the game goes full screen: in the desktop app on the see-through
 *  window (over a native game's own window too), in browsers on the game area. */
export const useFullNote = create<{ text: string }>(() => ({ text: "" }));
let noteTimer: ReturnType<typeof setTimeout> | undefined;
function fullNote() {
  const d = desk();
  if (d) {
    const key = hotkeyLabel("llamble");
    d.fullscreenNote?.(key ? `Full screen. Press ${key} for Llamble.` : "Full screen. Set a Llamble key in Settings → Overlay & replay.");
    return;
  }
  useFullNote.setState({ text: "Full screen. Press Esc to leave it, or move to the top edge for Llamble." });
  clearTimeout(noteTimer);
  noteTimer = setTimeout(() => useFullNote.setState({ text: "" }), 5000);
}

// a game in its own full-screen window: the Llamble key is taken then too (the window isn't full screen)
let keyWanted = false;
useGames.subscribe((g) => {
  const on = !!g.frame?.native?.standalone;
  if (on !== keyWanted) {
    keyWanted = on;
    window.llambleNative?.llambleKeyWanted?.(on);
  }
});

/** The Llamble key. Over a game's own window (`over`: the app saw it showing, in the window,
 *  full screen or in its own full-screen window): the panel in the see-through overlay window,
 *  right over the running game, like Steam's overlay. Over a web game: the page's panel (the
 *  game is part of the page). Otherwise a game in its own window brings Llamble to its lobby. */
export function llambleKey(over = false) {
  const f = useGames.getState().frame;
  if (!f) return;
  if (over && f.native && window.llambleNative?.gameOverlayPanel) {
    const p = pkg(f.package);
    window.llambleNative.gameOverlayPanel({ name: p ? gameName(p.id, f.game) : "Game", leaveFull: !!f.full && !f.native.standalone, key: hotkeyLabel("llamble") });
    return;
  }
  if (f.native?.standalone) {
    showFrame(false);
    openGameHub(f.package);
    return;
  }
  setGamePanel(!useGames.getState().panel);
}

/** The Llamble panel over a full-screen game: open or close it (its hotkey toggles it). */
export function setGamePanel(open: boolean) {
  const f = useGames.getState().frame;
  if (open && !f) return;
  useGames.setState({ panel: open });
}

/** One button of the Llamble panel: the page's own, or the overlay's over a game's window
 *  (the overlay has already closed itself and given the game back its focus where it should). */
export function gamePanelAction(a: string) {
  const f = useGames.getState().frame;
  if (a === "mute") return toggleMute();
  if (a === "deafen") return toggleDeafen();
  if (a === "back") return setGamePanel(false);
  if (!f) return;
  if (a === "close") return closeGame();
  if (a === "leavefull") return void setGameFullscreen(false);
  if (a === "llamble" || a === "lobby") {
    if (f.native?.standalone) {
      // its own full-screen window: Llamble comes forward, the game keeps running behind it
      useGames.setState({ panel: false });
      showFrame(false);
      if (a === "lobby") openGameHub(f.package);
      return;
    }
    return void backToLlamble(a === "lobby");
  }
}

/** From the panel: Llamble, where you were (the game keeps running; the lobby can bring it back). */
export async function backToLlamble(toLobby: boolean) {
  const f = useGames.getState().frame;
  useGames.setState({ panel: false });
  if (!f) return;
  if (f.full) await setGameFullscreen(false);
  showFrame(false);
  if (toLobby) openGameHub(f.package);
}

// ---------------------------------------------------------------- real-time games

/** rt_input and rt_send go to the server the moment the game sends them: never held, paced or
 *  replaced here (an input's one-shot `events` must never be lost; the game paces itself). */
function rtOut(packageId: string, msg: any) {
  // a player-hosted match with a direct link to the host: straight there
  if (rtSession && directFor(rtSession.id)) {
    sendDirect(rtSession.id, msg);
    return;
  }
  sendGateway("game_rt", { package: packageId, msg });
}

// ---- binary frames (docs/REALTIME_PROTOCOL.md section 10)
// App -> server: u8 version (1), u8 flags (bit 0 reliable), u8 stream (0-15), u8 bit 0: has events
//                (a one-shot action), u32 LE session hash, u32 LE seq, payload (up to 1200 bytes).
// Server -> app: u8 version, u8 flags (bit 0 reliable, bit 1 full), u8 stream, u8 from (a slot,
//                255 the server), u32 LE session hash, u32 LE tick, payload.

/** The 32-bit FNV-1a hash of a session id (binary frames name their session with it). */
export function sessionHash(s: string): number {
  let h = 0x811c9dc5;
  for (const b of new TextEncoder().encode(s)) {
    h ^= b;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

let rtSession: { id: string; hash: number } | null = null;
function setRtSession(id: string) {
  if (rtSession?.id !== id) {
    rtSession = { id, hash: sessionHash(id) };
  }
}

/** A frame from the game. `events`: it carries one-shot actions (a click, a jump), so it must
 *  never be replaced by a newer one anywhere on the way. */
export type RtFrame = { rt: ArrayBuffer; stream?: number; reliable?: boolean; seq?: number; events?: boolean };

export function rtHeader(flags: number, stream: number, hash: number, seq: number, payload: Uint8Array, events = false): Uint8Array<ArrayBuffer> {
  const b = new Uint8Array(12 + payload.byteLength);
  const dv = new DataView(b.buffer);
  b[0] = 1;
  b[1] = flags;
  b[2] = stream & 15;
  b[3] = events ? 1 : 0;
  dv.setUint32(4, hash >>> 0, true);
  dv.setUint32(8, seq >>> 0, true);
  b.set(payload, 12);
  return b;
}

function rtBinOut(f: RtFrame) {
  if (!rtSession) return;
  const stream = Math.max(0, Math.min(15, Number(f.stream) || 0));
  // straight on, like rt_input: never held or replaced here
  const frame = rtHeader(f.reliable ? 1 : 0, stream, rtSession.hash, Number(f.seq) || 0, new Uint8Array(f.rt), !!f.events);
  if (directFor(rtSession.id)) sendDirectBin(rtSession.id, frame);
  else sendGatewayBinary(frame);
}

/** A binary frame from the server: to the open game, if it's for its session. */
binaryHandler.on = (buf: ArrayBuffer) => {
  if (buf.byteLength < 12 || !rtSession || !useGames.getState().frame) return;
  const dv = new DataView(buf);
  if (dv.getUint8(0) !== 1 || dv.getUint32(4, true) !== rtSession.hash) return;
  const flags = dv.getUint8(1);
  toFrame({
    rt: buf.slice(12), stream: dv.getUint8(2), reliable: !!(flags & 1), full: !!(flags & 2), from: dv.getUint8(3),
    tick: dv.getUint32(8, true), session: rtSession.id,
  });
};

// from a direct link to a player-hosted match's host: the same as from the relay
onDirect(
  (pkg, msg) => {
    if (frameOpenFor(pkg) && msg && typeof msg.op === "string") toFrame(msg);
  },
  (buf) => binaryHandler.on?.(buf),
);

// Esc, when Llamble has the keyboard (not the game): closes the panel, else leaves full screen
window.addEventListener("keydown", (e) => {
  const g = useGames.getState();
  if (e.key !== "Escape" || !g.frame?.full) return;
  if (g.panel) setGamePanel(false);
  else if (g.frame.native || desk()) setGameFullscreen(false);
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

/** The lobby I'm in sees my download (about once a second), and that it finished. */
let lastLobbyDl = 0;
function lobbyDownload(pkgId: string, done?: number, total?: number) {
  const l = useGames.getState().lobby;
  if (!l || l.package !== pkgId) return;
  const now = Date.now();
  if (done !== undefined && now - lastLobbyDl < 1000) return;
  lastLobbyDl = done === undefined ? 0 : now;
  api("/api/games/call", { body: { package: pkgId, msg: done === undefined ? { op: "download" } : { op: "download", done, total } } }).catch(() => {});
}

nativeGame()?.on((v) => {
  // the game page's download (and a start's download, the same files)
  if (v.type === "progress" && v.package && useGames.getState().downloads?.[v.package]) lobbyDownload(v.package, v.done ?? 0, v.total ?? 0);
  if ((v.type === "downloaded" || v.type === "download-failed") && v.package) lobbyDownload(v.package);
  if (v.type === "progress" && v.package) {
    const d = useGames.getState().downloads ?? {};
    if (d[v.package] || !useGames.getState().frame?.native) useGames.setState({ downloads: { ...d, [v.package]: { done: v.done ?? 0, total: v.total ?? 0 } } });
  }
  if ((v.type === "downloaded" || v.type === "download-failed") && v.package) {
    const d = { ...(useGames.getState().downloads ?? {}) };
    if (v.type === "downloaded") delete d[v.package];
    else d[v.package] = { done: 0, total: 0, error: v.error };
    // a start's own download finished: the page shows it ready too
    useGames.setState({ downloads: d });
    refreshDevice();
  }
  const f = useGames.getState().frame;
  if (!f?.native || (v.package && v.package !== f.package)) return;
  if (v.type === "msg") fromGame(v.msg);
  else if (v.type === "rt" && v.frame) rtBinOut(v.frame);
  else if (v.type === "progress") useGames.setState({ frame: { ...f, native: { ...f.native, done: v.done, total: v.total } } });
  else if (v.type === "fullscreen" && !v.on && f.full) {
    // the window left full screen by itself
    useGames.setState({ frame: { ...f, full: false }, panel: false });
    lastFull = false;
    toFrame({ op: "fullscreen", on: false });
  } else if (v.type === "exit") {
    // like a dropped connection: the lobby and your seat wait (the server's grace period),
    // and opening the game again picks up where it was
    resetBridge(null);
    useGames.setState({ frame: null, panel: false });
    if (f.full) (desk()?.fullscreen ?? nativeGame()?.fullscreen)?.(false);
    lastFull = false;
    if (useGames.getState().lobby?.package === f.package) toast("The game closed. Open it again from the lobby to pick up where you were.");
  }
});

/** Run the package's build for this computer. False when it can't (then the web build may). */
/** Where a native build comes from: this Llamble (installed games) or the store (your own copy). */
type NativeSource = () => Promise<{ server: string; base: string; version: string }>;

/** Try again after a native build failed (the frame's Try again button). */
let nativeRetry: (() => void) | null = null;
export function retryNative() {
  nativeRetry?.();
}

/** Runs the build for this computer. It never switches to the web version on its own (Bran,
 *  Dec 24: on Windows the Windows game, no exceptions): when it can't start, the game area says
 *  why with Try again. Resolves true once it's handled (running or the failure shown). */
async function openNative(p: GamePackage, game: string, ctx: Record<string, any>, inline: boolean, src?: NativeSource): Promise<boolean> {
  const nat = nativeGame()!;
  closeGame();
  const from: NativeSource =
    src ??
    (async () => {
      const r = await api(`/api/games/play/${encodeURIComponent(p.id)}?platform=${encodeURIComponent(nat.platform)}`, { method: "POST" });
      // a game added since Dec 24 comes from the store (r.server); older installs from this Llamble
      return { server: r.server || session.server || location.origin, base: r.base, version: r.version };
    });
  const failed = (error: string) => {
    console.error(`[native game] ${p.id} (${nat.platform}): ${error}`);
    resetBridge(null);
    const f = useGames.getState().frame;
    useGames.setState({ frame: { ...(f && f.package === p.id ? f : { package: p.id, game, url: "", shown: true, inline }), native: { status: "failed", error } } });
  };
  nativeRetry = () => {
    openNative(p, game, ctx, inline, src);
  };
  useGames.setState({ frame: { package: p.id, game, url: "", shown: true, inline, native: { status: "preparing" } } });
  try {
    const r = await from();
    resetBridge((m) => (m.rt instanceof ArrayBuffer ? nat.rt?.(m) : nat.send(m)));
    const res = await nat.start({
      server: r.server, base: r.base, package: p.id, version: r.version, platform: nat.platform, ctx,
      fullscreen: startFullscreen(), area: area ?? undefined,
    });
    const f = useGames.getState().frame;
    if ("error" in res) {
      if (f?.package === p.id && f.native) failed(res.error);
      return true;
    }
    if (f?.package === p.id && f.native) {
      useGames.setState({ frame: { ...f, native: { status: "running", standalone: res.standalone } } });
      if (area) nat.area(area);
    }
    return true;
  } catch (e: any) {
    if (useGames.getState().frame?.native) failed(e?.message || "The game couldn't open");
    return true;
  }
}

/** What's kept on this computer (desktop app), for the game page and Installed games. */
export async function refreshDevice() {
  const nat = nativeGame();
  if (!nat?.installed) return;
  try {
    const list: DeviceGame[] = await nat.installed();
    useGames.setState({ device: Object.fromEntries(list.map((g) => [g.package, g])) });
  } catch {}
}

/** A package's build on this computer: "none" (Download), "old" (Update), "ready", or null
 *  when nothing needs downloading (no desktop build here: the web build loads as it plays). */
export function deviceState(p: GamePackage): "none" | "old" | "ready" | null {
  const plat = nativeFor(p);
  if (!plat || !nativeGame()?.download) return null;
  const have = useGames.getState().device?.[p.id];
  if (!have) return "none";
  return have.version === p.version ? "ready" : "old";
}

/** Download (or update) a game from its page, without a lobby (Bran, Dec 24): store to this
 *  computer, every file checked against the store's signature. */
export async function downloadGame(p: GamePackage) {
  const nat = nativeGame();
  const plat = nativeFor(p);
  if (!nat?.download || !plat) return;
  const d = useGames.getState().downloads ?? {};
  useGames.setState({ downloads: { ...d, [p.id]: { done: 0, total: p.sizes?.[plat] ?? 0 } } });
  try {
    let src: { server: string; base: string; version: string };
    if (p.own) {
      const r = await api<{ server: string; base_path: string; version: string }>("/api/games/own/play", { body: { slug: p.own, mode: "open", platform: plat } });
      src = { server: r.server, base: r.base_path, version: r.version };
    } else {
      const r = await api(`/api/games/play/${encodeURIComponent(p.id)}?platform=${encodeURIComponent(plat)}`, { method: "POST" });
      src = { server: r.server || session.server || location.origin, base: r.base, version: r.version };
    }
    const res = await nat.download({ ...src, package: p.id, platform: plat, name: p.store?.title || p.name });
    if (res?.error) throw new Error(res.error);
  } catch (e: any) {
    const cur = { ...(useGames.getState().downloads ?? {}) };
    cur[p.id] = { done: 0, total: 0, error: e?.message || "The download didn't finish" };
    useGames.setState({ downloads: cur });
  }
  refreshDevice();
}

/** Remove a game's files from this computer. Its license, achievements and saves stay. */
export async function uninstallGame(pkgId: string): Promise<boolean> {
  const nat = nativeGame();
  if (!nat?.uninstall) return false;
  const r = await nat.uninstall(pkgId);
  if (r?.error) {
    toast(r.error, "error");
    return false;
  }
  await refreshDevice();
  return true;
}

/** Bytes as people read them: 820 KB, 1.4 GB. */
export function sizeText(n?: number): string {
  if (!n) return "";
  const u = ["bytes", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1000 && i < u.length - 1) {
    v /= 1000;
    i++;
  }
  return `${i === 0 ? v : v < 10 ? v.toFixed(1) : Math.round(v)} ${u[i]}`;
}

/** The desktop build of a package for this computer, when the app can run one. */
export function nativeFor(p?: GamePackage | null): string | null {
  const nat = nativeGame();
  return p && nat && p.builds?.includes(nat.platform) ? nat.platform : null;
}

function introState(packageId: string): { seen: boolean; off: boolean } {
  try {
    const v = JSON.parse(localStorage.getItem("llamble.intro." + packageId) || "{}");
    if (v && typeof v === "object") return { seen: !!v.seen, off: !!v.off };
  } catch {}
  return { seen: false, off: false };
}

// ---------------------------------------------------------------- your own copies

/** A game you own that plays from the Llamble Store on your device (nothing on this Llamble). */
export type OwnGame = { slug: string; title: string; tagline?: string; package: string; version: string; cover?: string | null; games: GameInfo[] };

export async function loadOwnGames(): Promise<{ items: OwnGame[]; linked: boolean }> {
  try {
    const r = await api<{ items: OwnGame[]; linked: boolean; account?: string | null }>("/api/games/own");
    rememberAccount(r.account);
    return r;
  } catch {
    return { items: [], linked: false };
  }
}

let ownOpening: string | null = null;

/** Your own copy, like any game: "play" makes your private lobby (just you, invited only) and
 *  starts it, "host" makes the lobby and shows its page (invite people to chat and watch),
 *  "open" only opens the game for the lobby you're in. The store makes a link for you only and
 *  the frame loads the game from there; this Llamble keeps the game's signed description,
 *  never its files. */
export async function playOwnSlug(slug: string, game?: string, mode: "play" | "host" | "open" | "page" = "play", lobby?: string) {
  try {
    if (mode === "play" || mode === "open") closeGame();
    // "page": the game's description is kept here (nothing else), then its page shows. On the
    // desktop app, the build for this computer when the game has one (store to PC)
    const known = useGames.getState().packages.find((x) => x.own === slug);
    const platform = mode === "play" || mode === "open" ? nativeFor(known) ?? "web" : "web";
    type OwnLink = { url: string; package: string; game: string; lobby?: string | null; server: string; base_path: string; version: string; platform: string };
    const ask = (m: string) => api<OwnLink>("/api/games/own/play", { body: { slug, game, mode: m, platform } });
    const r = await ask(mode === "page" ? "open" : mode);
    ownOpening = r.package;
    await loadGames();
    if (mode === "page") {
      openGameHub(r.package);
      return;
    }
    if (mode === "host") {
      openGameHub(r.package);
      lobbyVoiceOnOpen();
      return;
    }
    const gid = r.game || game || "";
    const ctx: Record<string, string | number> = { game: gid };
    const lid = lobby || r.lobby;
    if (lid) ctx.lobby = lid;
    const intro = introState(r.package);
    if (intro.seen) ctx.intro_seen = 1;
    if (intro.off) ctx.intro_off = 1;
    const p = pkg(r.package);
    if (platform !== "web" && p) {
      // the first link is used now; Try again asks the store for a fresh one
      let first: OwnLink | null = r;
      await openNative(p, gid, ctx, false, async () => {
        const x = first ?? (await ask("open"));
        first = null;
        return { server: x.server, base: x.base_path, version: x.version };
      });
      return;
    }
    const url = `${r.url}?llamble=${encodeURIComponent(JSON.stringify(ctx))}`;
    useGames.setState({ frame: { package: r.package, game: gid, url, shown: true, own: slug } });
    if (desk() && startFullscreen()) setGameFullscreen(true);
  } catch (e: any) {
    toast(e?.message || "The game couldn't open", "error");
  } finally {
    ownOpening = null;
  }
}

/** Play your own copy from the store's list (not yet known here). */
export function playOwn(g: OwnGame, game?: string) {
  return playOwnSlug(g.slug, game || g.games[0]?.id, "play");
}

/** Open a game. With a lobby, it goes straight to that lobby. */
export async function openGame(packageId: string, game: string, lobby?: string, inline = false) {
  const p = pkg(packageId);
  // your own copy: the store makes the link
  if (p?.own) return playOwnSlug(p.own, game, "open", lobby);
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
  if (native) {
    await openNative(p, game, ctx, inline);
    return;
  }
  try {
    closeGame();
    const r = await api(`/api/games/play/${encodeURIComponent(packageId)}`, { method: "POST" });
    // the apps (Windows, Android) load Llamble from their own files: the game comes from the server
    // b= (the install's build tag): a new build is never taken from a cache, in a browser, the
    // desktop app or the Android app's web view
    const url = `${r.server || session.server}${r.url}?llamble=${encodeURIComponent(JSON.stringify(ctx))}${r.build ? "&b=" + encodeURIComponent(r.build) : ""}`;
    useGames.setState({ frame: { package: packageId, game, url, shown: true, inline } });
    // "Start games full screen" (desktop app): web builds too, the whole window
    if (!inline && desk() && startFullscreen()) setGameFullscreen(true);
  } catch (e: any) {
    toast(e?.message || "The game couldn't open", "error");
  }
}

export function showFrame(shown: boolean) {
  const f = useGames.getState().frame;
  if (!f) return;
  // hiding a full-screen game: the window (or page) leaves full screen with it
  if (!shown && f.full) setGameFullscreen(false);
  const cur = useGames.getState().frame ?? f;
  useGames.setState({ frame: { ...cur, shown, inline: shown ? false : cur.inline, full: shown ? cur.full : false }, panel: false });
}

/** Close the game. The lobby stays (and your seat) until you leave it. */
export function closeGame() {
  const f = useGames.getState().frame;
  if (f?.native) nativeGame()?.stop();
  if (f?.full && !f.native?.standalone) {
    const d = desk();
    if (d) d.fullscreen!(false);
    else if (f.native) nativeGame()?.fullscreen(false);
    else if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  }
  lastFull = false;
  resetBridge(null);
  useGames.setState({ frame: null, panel: false });
}

// ---------------------------------------------------------------- starting a game

/** Host a lobby: from Home → Play, a hub, or a call (origin = the call's channel: a DM or
 *  party call locks it to the call and, with `bring`, asks everyone in it to join; a voice
 *  room gives its people a Join button). `voice: "move"` uses the lobby's voice instead of the
 *  call (the people brought are asked about that too). */
export async function hostLobby(
  packageId: string, game: string, origin?: string,
  opts: { bring?: boolean; voice?: "keep" | "move"; access?: "invited" | "open"; reach?: Reach[]; preset?: string; options?: Record<string, any> } = {},
) {
  const r = await call(packageId, { op: "host", game, ...(origin ? { origin } : {}), ...opts });
  if (r.ok) {
    showLobbyPage();
    openGameHub(packageId);
    lobbyVoiceOnOpen();
  }
  return r;
}

/** Opening a lobby connects you to its voice, like joining a voice room. Already in a call
 *  (a party, a DM, a voice room)? You stay there, and the lobby shows "Join lobby voice". */
function lobbyVoiceOnOpen() {
  if (useVoice.getState().channelId) return;
  // the lobby arrives on the gateway right after the answer
  let tries = 0;
  const go = () => {
    const l = useGames.getState().lobby;
    if (l) {
      if (useGameVoice.getState().wanted !== l.id) setGameVoiceWanted(l.id);
    } else if (tries++ < 10) setTimeout(go, 150);
  };
  go();
}

/** Opening a game from the library: open lobbies, your lobbies and invites, and its spaces in
 *  your servers. */
export async function loadPlaces(packageId: string): Promise<Places | string | null> {
  try {
    // an answer that never comes is a failure too (the page says so instead of waiting for good)
    return await Promise.race([
      api<Places>(`/api/games/places/${encodeURIComponent(packageId)}?adult=${lobbyFilters().adult ? "true" : "false"}`),
      new Promise<string>((res) => setTimeout(() => res("no answer after 12 seconds"), 12000)),
    ]);
  } catch (e: any) {
    return e?.message ? String(e.message) : null;
  }
}

/** A game for one player (slots max 1): one "Play" press. Llamble still keeps a lobby for it
 *  (just you, invited only, no voice) so the license, the session and the stats work the same,
 *  and Start opens the game straight away. Already in this game's lobby: Start or Back to it. */
export function soloGame(g?: GameInfo | null): boolean {
  return !!g && g.slots?.max === 1;
}

/** `mode`: an online game's solo mode ("Play solo"): it runs on this device alone. */
export async function playSolo(packageId: string, game: string, mode = false) {
  const l = useGames.getState().lobby;
  if (l && l.package === packageId) {
    if (l.state === "playing") return openGame(packageId, l.game, l.id);
    const r = await call(packageId, { op: l.state === "ended" ? "rematch" : "start" });
    if (!r.ok) openGameHub(packageId);
    return;
  }
  const h = await call(packageId, { op: "host", game, access: "invited", ...(mode ? { solo: true } : {}) });
  if (!h.ok) return;
  const r = await call(packageId, { op: "start" });
  // it couldn't start (the reason was shown): the lobby page says what's missing
  if (!r.ok) openGameHub(packageId);
}

/** Launch game (the game's page, every game the same): straight into the game. One player: your
 *  private lobby, started. More players: your private lobby with computer players in the seats
 *  the game needs (where it has them), started. A game that can't start without people shows
 *  its lobby page and says so. Already in this game's lobby: back to it. */
export async function launchGame(p: GamePackage, game: string) {
  const gi = p.games.find((x) => x.id === game);
  if (soloGame(gi)) return p.own ? playOwnSlug(p.own, game, "play") : playSolo(p.id, game);
  const l = useGames.getState().lobby;
  if (l && l.package === p.id) {
    if (l.state === "playing") return openGame(p.id, l.game, l.id);
    openGameHub(p.id);
    return;
  }
  if (p.own) await playOwnSlug(p.own, game, "page");
  const h = await call(p.id, { op: "host", game, access: "invited" });
  if (!h.ok) return;
  const need = Math.max(gi?.slots?.min ?? 2, 2);
  const levels = gi?.bots?.levels?.length ? gi.bots.levels : [1];
  const mid = levels[Math.floor((levels.length - 1) / 2)];
  if (gi?.bots?.fill) {
    for (let i = 1; i < need; i++) {
      const r = await call(p.id, { op: "add_bot", slot: i, level: mid });
      if (!r.ok) break;
    }
  } else {
    openGameHub(p.id);
    toast(`${gi?.name ?? "This game"} needs ${need} players and has no computer players. Invite people, then press Start.`);
    return;
  }
  const r = await call(p.id, { op: "start" });
  // it couldn't start (the reason was shown): the lobby page says what's missing
  if (!r.ok) openGameHub(p.id);
}

/** Host a lobby (from a game's page): just you, invited people only, until you invite people or
 *  open it. Nothing runs until someone presses Start. */
export async function newLobby(packageId: string, game: string, options?: Record<string, any>) {
  return hostLobby(packageId, game, undefined, { access: "invited", ...(options && Object.keys(options).length ? { options } : {}) });
}

/** Into a game space (the same place every time): its lobby, made when the first person comes in. */
export async function enterSpace(packageId: string, channel: string, spectate = false) {
  const r = await call(packageId, { op: "enter", channel, spectate });
  if (r.ok) lobbyVoiceOnOpen();
  return r;
}

/** Your own filters for lobby lists (kept on this device). */
export type LobbyFilters = { maxRating: string; genre: string; mine: boolean; notFull: boolean; adult: boolean };
export function lobbyFilters(): LobbyFilters {
  try {
    return { maxRating: "ao", genre: "", mine: false, notFull: false, adult: false, ...JSON.parse(localStorage.getItem("llamble.lobbyFilters") || "{}") };
  } catch {
    return { maxRating: "ao", genre: "", mine: false, notFull: false, adult: false };
  }
}
export function setLobbyFilters(f: Partial<LobbyFilters>) {
  try {
    localStorage.setItem("llamble.lobbyFilters", JSON.stringify({ ...lobbyFilters(), ...f }));
  } catch {}
}
/** A lobby passes your filters. */
export function passesFilters(l: LobbyListing, f: LobbyFilters): boolean {
  const rank = (r?: string) => RATINGS.findIndex(([k]) => k === (r || "t"));
  if (rank(l.rating) > rank(f.maxRating)) return false;
  if (f.genre && !(l.genres ?? []).includes(f.genre)) return false;
  if (f.notFull && l.slots_free <= 0) return false;
  if (f.mine && (!l.origin || l.origin.kind === "private" || (l.origin.kind === "games" && !l.origin.guild))) return false;
  return true;
}

/** "Ask to join" a lobby you may not join yourself: its host gets Let in / No. */
export async function askToJoin(packageId: string, lobby: string, host: string) {
  const r = await call(packageId, { op: "ask_join", id: lobby });
  if (r.ok) toast(`Asked ${host}. You'll join when they let you in.`);
}

/** The game launcher for a DM or party (its chat's game button, and its call screen). */
export const openLauncher = (channel: string | null) => useGames.setState({ launcher: channel });

/** Show the lobby you just joined or started: the full-screen call screen steps aside (the call
 *  keeps going, "Return to call" stays at the top) and a phone shows the page, not the list. */
export function showLobbyPage() {
  useCalls.setState({ view: false });
  showMobileNav(false);
}

/** The DM or party call you're in, if any. */
export function myCall(): string | null {
  const c = useVoice.getState().channelId;
  const kind = c ? useStore.getState().channels[c]?.kind : undefined;
  return c && (kind === "dm" || kind === "party") ? c : null;
}

/** Start a lobby. In a DM or party call, first ask who comes along and which voice to use
 *  (the start screen): from the call screen everyone is brought by default, from Games not. */
export async function startLobby(packageId: string, game: string, from: "call" | "games" | "chat", then?: "open", chat?: string) {
  const c = myCall();
  if (from === "chat" && chat && c !== chat) {
    // from a DM's or party's chat, not in its call: a lobby for its members (each is asked)
    useGames.setState({ starting: { package: packageId, game, channel: chat, bring: true, voice: "keep", then } });
    return { ok: true, pending: true } as any;
  }
  if (c) {
    useGames.setState({ starting: { package: packageId, game, channel: c, bring: from === "call", voice: "keep", then } });
    return { ok: true, pending: true } as any;
  }
  // from Games: a new lobby is just you (invited people) until you invite people or open it
  const r = await hostLobby(packageId, game, undefined, { access: "invited" });
  if (r.ok && then === "open") openGame(packageId, game, useGames.getState().lobby?.id);
  return r;
}

/** The start screen's Start. */
export async function startFromSheet() {
  const st = useGames.getState().starting;
  if (!st) return;
  useGames.setState({ starting: null });
  const r = await hostLobby(st.package, st.game, st.channel, { bring: st.bring, voice: st.voice });
  if (r.ok) {
    // started from the call screen: put it away, or it covers the lobby
    showLobbyPage();
    openGameHub(st.package);
  }
  if (r.ok && (st.then === "open" || st.bring)) openGame(st.package, st.game, useGames.getState().lobby?.id);
}

export async function joinLobby(packageId: string, id: string, spectate = false) {
  const r = await call(packageId, { op: "join", id, spectate });
  if (r.ok) {
    showLobbyPage();
    openGameHub(packageId);
    lobbyVoiceOnOpen();
  }
  return r;
}

/** Lobbies you may join or watch that were started from a call or voice room. */
export async function lobbiesFrom(channel: string): Promise<LobbyListing[]> {
  try {
    return (await api(`/api/games/lobbies?channel=${encodeURIComponent(channel)}&adult=${lobbyFilters().adult ? "true" : "false"}`)).lobbies || [];
  } catch {
    return [];
  }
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

// Using Llamble while you're in a lobby counts as being there (typing in a chat, clicking
// around, anything): the server is told at most every two minutes, so a lobby whose people are
// at their screens never asks "Still here?". (Being on its voice counts too: the server knows.)
let lastHere = 0;
function stillUsing() {
  const l = useGames.getState().lobby;
  if (!l || l.state === "playing" || Date.now() - lastHere < 120_000) return;
  lastHere = Date.now();
  call(l.package, { op: "still_here" }).catch(() => {});
}
if (typeof window !== "undefined") {
  window.addEventListener("pointerdown", stillUsing, { capture: true, passive: true });
  window.addEventListener("keydown", stillUsing, { capture: true, passive: true });
}
