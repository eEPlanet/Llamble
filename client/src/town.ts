// The link between Llamble and a space type that speaks llamble-town-square/1 (a town you walk
// around: Llamble Town Square is the first). The space type runs in the space view's sandboxed
// frame and talks in JSON strings over postMessage, like a game (gamehub.ts).
//
// The rule: the frame gets only what this app already has for this person (the server's spaces
// they can see, messages and posts from the same calls the flat app makes, who's in a voice
// room, the games running), and everything it asks for goes through the app's normal calls, so
// the server checks it exactly as if the person did it in the flat app. The frame never gets a
// token and never talks to the server itself. What the server adds is only who's walking
// around (server town.rs: gateway op `town`, events TOWN_*) and the space's switches.
import { api, ApiError } from "./api";
import { sendGateway } from "./gateway";
import { block, isBlocked, report, unblock } from "./safety";
import { can, isUnread, onEvent, useStore } from "./store";
import { distanceVolume, postFailure, townArea, townDoors, townMessage, townPost, townSpaces, townTopic } from "./townlogic";
import { P, type Channel } from "./types";
import { joinVoice, leaveVoice, useVoice } from "./voice";

export const TOWN_PROTOCOL = "llamble-town-square/1";

export type TownInfo = {
  space: string; guild: string; version: string; capacity?: number; can_manage?: boolean;
  settings?: { buildings: Record<string, boolean>; hidden: string[] };
};

type Watch = { space: string; what: "messages" | "topics" | "posts"; topic?: string };
const wkey = (w: { space: string; what: string; topic?: string }) => `${w.space}|${w.what}|${w.topic || ""}`;
const PAGE = 30;

/** Start the link for one open space. `post` sends a message to the frame; the returned
 *  `receive` takes the frame's messages and `close` ends it (leaving the space). */
export function openTown(info: TownInfo, post: (m: Record<string, unknown>) => void, frameEl: () => HTMLElement | null) {
  let closed = false;
  let saidHello = false;
  let settings = info.settings || { buildings: {}, hidden: [] };
  let people: any[] = [];
  let copy = 1;
  let lastSpaces = "";
  let lastDoors = "";
  let doors: any[] = [];
  /** this Llamble has Games on (its lobby list answers) */
  let gamesOn = false;
  const watches = new Map<string, Watch>();
  /** the voice room this person walked into (and so walks out of) */
  let walkedInto: string | null = null;
  let whereSeq = 0;
  let spacesTimer: ReturnType<typeof setTimeout> | undefined;
  let doorsTimer: ReturnType<typeof setTimeout> | undefined;

  const send = (m: Record<string, unknown>) => {
    if (!closed) post(m);
  };

  // ---------------------------------------------------------------- spaces
  const spacesNow = () => {
    const s = useStore.getState();
    const chans = Object.values(s.channels).filter((c: Channel) => c.guild_id === info.guild);
    const inRoom: Record<string, number> = {};
    for (const v of Object.values(s.voiceStates)) inRoom[v.channel_id] = (inRoom[v.channel_id] || 0) + 1;
    return townSpaces(chans as any, {
      hidden: settings.hidden,
      unread: (id) => !!s.channels[id] && isUnread(s.channels[id], s),
      people: (id) => inRoom[id] || 0,
      canPost: can(info.guild, P.SEND),
      games: gamesOn,
    });
  };
  const spacesMsg = () => ({ spaces: spacesNow(), buildings: settings.buildings, hidden: settings.hidden });
  const pushSpaces = () => {
    clearTimeout(spacesTimer);
    // a burst of changes (a reconnect, several people joining a room) is one message
    spacesTimer = setTimeout(() => {
      if (!saidHello) return;
      const m = spacesMsg();
      const j = JSON.stringify(m);
      if (j === lastSpaces) return;
      lastSpaces = j;
      send({ op: "town_spaces", ...m });
    }, 300);
  };

  // ---------------------------------------------------------------- the arcade's doors
  const loadDoors = async () => {
    try {
      const r = await api(`/api/games/lobbies`);
      doors = townDoors(r.lobbies || [], info.guild);
      if (!gamesOn) {
        gamesOn = true;
        pushSpaces();
      }
    } catch {
      doors = []; // Games is off here
      gamesOn = false;
    }
    const j = JSON.stringify(doors);
    if (j !== lastDoors) {
      lastDoors = j;
      if (saidHello) send({ op: "town_doors", doors });
    }
  };
  const pushDoors = () => {
    clearTimeout(doorsTimer);
    doorsTimer = setTimeout(loadDoors, 500);
  };

  // ---------------------------------------------------------------- hello
  const state = () => {
    const s = useStore.getState();
    const me = s.me!;
    const m = spacesMsg();
    lastSpaces = JSON.stringify(m);
    return {
      op: "town_state",
      town: { id: info.space, guild: info.guild, name: s.guilds[info.guild]?.name || "", skin: "base", copy, capacity: info.capacity || 50 },
      me: { user: me.id, name: me.display_name || me.username, look: {}, kid: !!me.is_kid, can_manage: !!info.can_manage, bubble: 0.8 },
      ...m,
      people: people.filter((p) => !isBlocked(p.user)),
      doors,
      tv: { channels: [{ id: "news", name: "Llamble News", kind: "news" }], screens: { "arcade/bay/__tv__": "news" } },
    };
  };
  const hello = () => {
    saidHello = true;
    people = [];
    sendGateway("town", { do: "enter", space: info.space });
    send(state());
    loadDoors();
  };

  // ---------------------------------------------------------------- content
  const visible = (space: string, kinds: string[]) => {
    const c = useStore.getState().channels[space];
    return c && c.guild_id === info.guild && kinds.includes(c.kind) && !settings.hidden.includes(space) ? c : null;
  };
  const feed = async (w: Watch, before?: string) => {
    const base: Record<string, unknown> = { op: "town_feed", space: w.space, what: w.what, ...(w.topic ? { topic: w.topic } : {}), ...(before ? { older: true } : {}) };
    try {
      if (w.what === "messages") {
        if (!visible(w.space, ["text"])) throw new Error("gone");
        const list: any[] = await api(`/api/channels/${w.space}/messages?limit=${PAGE}${before ? `&before=${encodeURIComponent(before)}` : ""}`);
        // the server gives newest first; a wall reads oldest first
        const items = list.filter((m) => !isBlocked(m.author.id)).reverse().map(townMessage);
        send({ ...base, items, more: list.length >= PAGE });
      } else if (w.what === "topics") {
        if (!visible(w.space, ["forum"])) throw new Error("gone");
        const r = await api(`/api/channels/${w.space}/forum${before ? `?before=${encodeURIComponent(before)}` : ""}`);
        const cards: any[] = (r.posts || []).filter((m: any) => !isBlocked(m.author.id));
        // pinned first, then newest (the order the server gave)
        cards.sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned));
        send({ ...base, items: cards.map(townTopic), more: (r.posts || []).length >= 50 });
      } else {
        if (!visible(w.space, ["forum"]) || !w.topic) throw new Error("gone");
        const r = await api(`/api/channels/${w.space}/forum/${w.topic}`);
        const all = [r.post, ...(r.replies || [])].filter((m: any) => m && !isBlocked(m.author.id));
        send({ ...base, items: before ? [] : all.map(townPost), more: false });
      }
    } catch {
      send({ ...base, items: [], more: false });
    }
  };
  const watching = (space: string, what: string, topic?: string) => watches.has(wkey({ space, what, topic }));
  const item = (space: string, what: string, it: unknown, topic?: string) => send({ op: "town_item", space, what, ...(topic ? { topic } : {}), item: it });

  const onMessage = (t: string, d: any) => {
    const ch = useStore.getState().channels[d.channel_id];
    if (!ch || ch.guild_id !== info.guild) return;
    if (t === "MESSAGE_DELETE" || t === "MESSAGE_DELETE_BULK") {
      for (const id of d.ids || [d.id]) {
        for (const w of watches.values()) {
          if (w.space === d.channel_id) send({ op: "town_item_gone", space: w.space, what: w.what, ...(w.topic ? { topic: w.topic } : {}), id });
        }
      }
      return;
    }
    if (!d.author || isBlocked(d.author.id)) return;
    if (ch.kind === "text") {
      if (watching(ch.id, "messages")) item(ch.id, "messages", townMessage(d));
    } else if (ch.kind === "forum") {
      const thread = d.forum?.thread_id;
      if (!thread) {
        if (watching(ch.id, "topics")) item(ch.id, "topics", townTopic(d));
        if (watching(ch.id, "posts", d.id)) item(ch.id, "posts", townPost(d), d.id);
      } else {
        if (watching(ch.id, "posts", thread)) item(ch.id, "posts", townPost(d), thread);
        // the book's reply count and "last written in": ask for its card again
        if (t === "MESSAGE_CREATE" && watching(ch.id, "topics")) {
          api(`/api/channels/${ch.id}/forum/${thread}`)
            .then((r) => r.post && !isBlocked(r.post.author.id) && item(ch.id, "topics", townTopic(r.post)))
            .catch(() => {});
        }
      }
    }
  };

  const doPost = async (m: any) => {
    const nonce = m.nonce;
    const text = String(m.text || "").trim().slice(0, 4000);
    const ch = visible(String(m.space || ""), ["text", "forum"]);
    if (!ch) return send({ op: "town_posted", nonce, ok: false, code: "no_permission", message: "You can't post there." });
    if (!text) return send({ op: "town_posted", nonce, ok: false, code: "failed", message: "Nothing to post." });
    const body: Record<string, unknown> = { content: text, nonce: `town-${nonce}` };
    if (ch.kind === "forum") {
      if (m.title) body.title = String(m.title).slice(0, 200);
      else if (m.topic) body.thread_id = String(m.topic);
      else return send({ op: "town_posted", nonce, ok: false, code: "failed", message: "A new topic needs a title." });
    }
    try {
      const r = await api(`/api/channels/${ch.id}/messages`, { method: "POST", body });
      send({ op: "town_posted", nonce, ok: true, id: r.id });
    } catch (e: any) {
      send({ op: "town_posted", nonce, ok: false, ...postFailure(e instanceof ApiError ? e.status : 0, e?.message || "") });
    }
  };

  // ---------------------------------------------------------------- voice follows you
  // Walking into a voice room's lounge is pressing Join (the same call, the same checks);
  // walking out leaves it, when walking in is how you got there. Llamble never takes anyone
  // out of a DM or party call for this. The town's own open areas have no voice yet.
  const where = async (m: any) => {
    const seq = ++whereSeq;
    const a = townArea(m.area);
    const base = { op: "town_voice", area: m.area ?? null, space: m.space ?? null };
    const v = useVoice.getState();
    if (a.kind !== "room") {
      if (walkedInto && v.channelId === walkedInto) await leaveVoice();
      walkedInto = null;
      return send({ ...base, state: "off", ...(a.kind === "town" ? { reason: "no_town_voice" } : {}) });
    }
    const ch = visible(a.room, ["voice"]);
    if (!ch) return send({ ...base, state: "blocked", reason: "no_permission" });
    if (v.channelId === ch.id) return send({ ...base, state: "in", room: ch.id });
    const cur = v.channelId ? useStore.getState().channels[v.channelId] : null;
    if (cur && !cur.guild_id) return send({ ...base, state: "blocked", reason: "in_call" });
    if (!can(info.guild, P.CONNECT)) return send({ ...base, state: "blocked", reason: "no_permission" });
    send({ ...base, state: "joining" });
    // walking past a doorway isn't joining
    await new Promise((r) => setTimeout(r, 1000));
    if (closed || seq !== whereSeq) return;
    try {
      await joinVoice(ch.id);
    } catch {
      /* said below */
    }
    if (closed || seq !== whereSeq) return;
    const now = useVoice.getState();
    if (now.channelId === ch.id) {
      walkedInto = ch.id;
      send({ ...base, state: "in", room: ch.id });
    } else send({ ...base, state: "blocked", reason: ch.locked ? "locked" : "no_permission" });
  };

  // ---------------------------------------------------------------- from the frame
  const receive = (m: any) => {
    if (closed || !m || typeof m.op !== "string") return;
    switch (m.op) {
      case "town_hello":
        return hello();
      case "fullscreen": {
        // the town's own option; the app does it and says what happened
        const el = frameEl();
        const want = m.on !== false;
        const p = want ? el?.requestFullscreen?.() : document.fullscreenElement ? document.exitFullscreen() : undefined;
        Promise.resolve(p).catch(() => {}).finally(() => send({ op: "fullscreen", on: !!document.fullscreenElement }));
        return;
      }
    }
    if (!saidHello) return;
    switch (m.op) {
      case "town_pos":
        return sendGateway("town", { do: "pos", x: m.x, y: m.y, z: m.z, yaw: m.yaw, moving: !!m.moving });
      case "town_where":
        return void where(m);
      case "town_watch":
      case "town_unwatch":
      case "town_history": {
        const what = m.what;
        if (typeof m.space !== "string" || !["messages", "topics", "posts"].includes(what)) return;
        const w: Watch = { space: m.space, what, ...(typeof m.topic === "string" && m.topic ? { topic: m.topic } : {}) };
        if (m.op === "town_unwatch") return void watches.delete(wkey(w));
        if (m.op === "town_history") return void feed(w, String(m.before || ""));
        if (watches.size < 40) watches.set(wkey(w), w);
        return void feed(w);
      }
      case "town_post":
        return void doPost(m);
      case "town_person": {
        const uid = String(m.user || "");
        const u = useStore.getState().users[uid];
        if (!u || uid === useStore.getState().me?.id) return;
        const name = u.display_name || u.username;
        if (m.action === "block") block(uid, name);
        else if (m.action === "unblock") unblock(uid, name);
        else if (m.action === "report") report(uid);
        return;
      }
    }
  };

  // ---------------------------------------------------------------- from Llamble
  const offEvents = onEvent((t, d) => {
    if (closed || !saidHello) return;
    switch (t) {
      case "READY":
        // back after a reconnect: the server forgot where we stood
        people = [];
        sendGateway("town", { do: "enter", space: info.space });
        send(state());
        for (const w of watches.values()) feed(w);
        return void loadDoors();
      case "TOWN_PEOPLE":
        if (d.space !== info.space) return;
        people = d.people || [];
        copy = d.copy || 1;
        return send({ op: "town_people", people: people.filter((p) => !isBlocked(p.user)) });
      case "TOWN_JOINED":
        if (d.space === info.space && d.person && !isBlocked(d.person.user)) send({ op: "town_joined", person: d.person });
        return;
      case "TOWN_LEFT":
        if (d.space === info.space) send({ op: "town_left", user: d.user });
        return;
      case "TOWN_MOVES":
        if (d.space === info.space) send({ op: "town_moves", moves: (d.moves || []).filter((p: any) => !isBlocked(p.user)) });
        return;
      case "SPACE_SETTINGS_UPDATE":
        if (d.channel !== info.space) return;
        settings = { buildings: d.buildings || {}, hidden: d.hidden || [] };
        return pushSpaces();
      case "GAME_LOBBIES":
      case "GAMES_UPDATE":
        return pushDoors();
      case "MESSAGE_CREATE":
      case "MESSAGE_UPDATE":
      case "MESSAGE_DELETE":
      case "MESSAGE_DELETE_BULK":
        return onMessage(t, d);
    }
  });
  // spaces made, renamed, moved or removed, people in and out of voice rooms, things read
  const offStore = useStore.subscribe((s, was) => {
    if (s.channels !== was.channels || s.voiceStates !== was.voiceStates || s.readStates !== was.readStates || s.roles !== was.roles || s.blocked !== was.blocked) pushSpaces();
    if (s.blocked !== was.blocked) {
      for (const p of people) if (isBlocked(p.user)) send({ op: "town_left", user: p.user });
    }
  });

  return {
    receive,
    close() {
      if (closed) return;
      closed = true;
      clearTimeout(spacesTimer);
      clearTimeout(doorsTimer);
      offEvents();
      offStore();
      if (saidHello) sendGateway("town", { do: "leave" });
      // walked into a lounge and still in it: you stay, like leaving a voice room's view
    },
  };
}

export { distanceVolume };
