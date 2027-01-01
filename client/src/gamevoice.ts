// Game voice: the voice rooms a game's lobby puts you in. Every lobby has its own voice room
// ("Join lobby voice"); with team voice the server moves you to your team's room during a
// game, the spectators to theirs, and a player who is out (dead) to the room the host picked
// for them (sometimes two at once: one to talk in, one to only listen to). The server decides
// the rooms and only gives tokens for those; this joins them, sends your mic only into rooms
// you may talk in (Llamble's mute, Silent and push-to-talk apply) and plays the others.
// - People in the lobby's call are moved to their team room on their own when the game splits
//   the call (the server turns the call off for them meanwhile), and back after it.
// - People in the voice room a lobby started in are moved to the lobby's room on their own when
//   the host picks "Move players to lobby voice" (the room is off for them meanwhile), and back
//   after (or when they go back on their own).
// - Everyone else joins only when they press "Join lobby voice" (or the game asks: voice_join).
// One voice at a time: joining lobby voice leaves the voice room you're in (not the lobby's own
// call: that is the lobby's voice), joining a voice room or pressing Leave voice anywhere
// leaves lobby voice, and the server is told each time so everyone's lists stay right (and
// your other devices follow).
import { Room, RoomEvent, Track, type RemoteTrack } from "livekit-client";
import { create } from "zustand";
import { api } from "./api";
import { holdCallAudio, releaseCallAudio } from "./callaudio";
import { sounds } from "./sounds";
import { toast } from "./ui";
import { gameVoiceHooks, hushCall, leaveVoice, onPushToTalk, onVolumes, pttIsOpen, restoreCallMic, useVoice, voiceVolume } from "./voice";

export type VoiceRoomGrant = {
  /** "lobby" | "team" | "spectators" | "dead" */
  room: string;
  /** false: you only listen in this room (the server's token can't send into it) */
  talk: boolean;
};

export type VoiceRoute = {
  lobby: string;
  /** where you talk: "lobby" | "team" | "spectators" | "dead" | "main" (your call); null: none */
  room: string | null;
  team?: number | null;
  hear?: string[];
  /** a game voice room is yours now */
  game_room: boolean;
  /** the lobby's call */
  call?: string | null;
  /** the game split the call into teams */
  split?: boolean;
  /** moved out of the lobby's voice room (call) into the lobby's own voice */
  moved?: boolean;
  /** moved because someone who isn't on your call joined the lobby */
  merged?: boolean;
  /** "alive" | "dead" (out of the match, team voice) */
  state?: string;
  /** every game voice room you're in, the one you talk in first */
  rooms?: VoiceRoomGrant[];
  /** a kid on their own */
  alone?: boolean;
};

/** Where everyone in the lobby is (for Llamble's lobby page). */
export type VoicePeople = {
  lobby: string;
  split: boolean;
  dead_voice?: string;
  /** `in`: in voice right now (the lobby's own voice, or its call); false: not in any of it */
  people: Record<string, { room: string; rooms: VoiceRoomGrant[]; team: number | null; state: string; alone: boolean; in?: boolean }>;
};

type GV = {
  route: VoiceRoute | null;
  /** pressed "Join lobby voice" (for this lobby) */
  wanted: string | null;
  /** connected to this game voice room (the one you talk in, or the first) */
  joined: string | null;
  /** every game voice room this device is connected to */
  joinedRooms: VoiceRoomGrant[];
  speaking: string[];
  error: string | null;
  people: VoicePeople | null;
};

export const useGameVoice = create<GV>(() => ({ route: null, wanted: null, joined: null, joinedRooms: [], speaking: [], error: null, people: null }));

type Conn = { room: Room; name: string; talk: boolean; label: string; box: HTMLDivElement; speaking: string[] };
const conns = new Map<string, Conn>();
let busy = Promise.resolve();
const box = document.createElement("div");
box.style.display = "none";
document.body?.appendChild(box);

function inLobbyCall(r: VoiceRoute): boolean {
  return !!r.call && useVoice.getState().channelId === r.call;
}

/** The call goes quiet while you're talking in the lobby's rooms instead. */
function hush() {
  const r = useGameVoice.getState().route;
  hushCall(!!r && inLobbyCall(r) && (!!r.moved || (!!r.split && r.room !== "main")));
}

/** Should this device be in game voice rooms right now. */
function shouldJoin(r: VoiceRoute | null, wanted: string | null): boolean {
  if (!r || !r.game_room) return false;
  // in the lobby's call: moved along with it; otherwise only when asked
  return (inLobbyCall(r) && (!!r.split || !!r.moved)) || wanted === r.lobby;
}

/** The rooms of a route (servers before rooms[] sent only the one). */
function roomsOf(r: VoiceRoute): VoiceRoomGrant[] {
  if (r.rooms) return r.rooms;
  return r.game_room && r.room ? [{ room: r.room, talk: true }] : [];
}

/** The server says where your voice goes now. */
export function onVoiceRoute(r: VoiceRoute) {
  const prev = useGameVoice.getState().route;
  useGameVoice.setState({ route: r.room ? r : null, ...(r.room ? {} : { wanted: null, people: null }) });
  // back from a split game: the call is on again
  if ((prev?.split || prev?.moved) && !(r.split || r.moved) && prev?.call && useVoice.getState().channelId === prev.call) {
    // (after `hush` below lifts; if the server's permission lands late, voice.ts's mic watchdog retries)
    setTimeout(restoreCallMic, 500);
  }
  if (r.merged && !prev?.merged) {
    sounds.join();
    toast("Switching to the lobby channel: others joined");
  }
  hush();
  sync();
}

/** Who is in which game voice room (the lobby page shows it). */
export function onVoiceRooms(p: VoicePeople) {
  useGameVoice.setState({ people: p });
}

/** "Join lobby voice" (or leave it). One voice at a time: joining leaves the voice room you're
 *  in, unless it's the lobby's own call (that is the lobby's voice). */
export function setGameVoiceWanted(lobby: string | null) {
  const { wanted: before, route } = useGameVoice.getState();
  if (lobby && useVoice.getState().channelId && !(route && route.lobby === lobby && inLobbyCall(route))) {
    // (cleared first, so leaving the room doesn't also tell the server you left lobby voice)
    useGameVoice.setState({ wanted: null });
    leaveVoice();
  }
  useGameVoice.setState({ wanted: lobby, error: null });
  if (lobby) api("/api/games/voice/join", { body: { lobby } }).catch(() => {});
  else if (before) api("/api/games/voice/leave", { body: { lobby: before } }).catch(() => {});
  sync();
}

/** Joined a voice room or pressed Leave voice (voice.ts): out of lobby voice. */
gameVoiceHooks.drop = () => {
  if (useGameVoice.getState().wanted) setGameVoiceWanted(null);
};

/** The server ended your lobby voice (you joined a voice room, maybe on another device). */
export function onLobbyVoiceOff(lobby: string) {
  if (useGameVoice.getState().wanted !== lobby) return;
  useGameVoice.setState({ wanted: null });
  sync();
}

function sync() {
  busy = busy.then(apply).catch(() => {});
}

function publish() {
  const order = roomsOf(useGameVoice.getState().route ?? ({ game_room: false } as VoiceRoute)).map((g) => g.room);
  const list = [...conns.values()].sort((a, b) => order.indexOf(a.label) - order.indexOf(b.label));
  const main = list.find((c) => c.talk) ?? list[0];
  useGameVoice.setState({
    joined: main?.name ?? null,
    joinedRooms: list.map((c) => ({ room: c.label, talk: c.talk })),
    speaking: [...new Set(list.flatMap((c) => c.speaking))],
  });
}

async function apply() {
  const { route, wanted } = useGameVoice.getState();
  const want = shouldJoin(route, wanted) ? roomsOf(route!) : [];
  // rooms that aren't yours any more: leave them
  for (const [label, c] of [...conns]) {
    if (!want.some((g) => g.room === label)) await drop(label, c);
  }
  let err: string | null = null;
  for (const g of want) {
    // the room's name is the server's; ask for a token (the server says which room it's for)
    let info: { url: string; token: string; room: string; talk?: boolean };
    try {
      info = await api("/api/games/voice", { body: { lobby: route!.lobby, room: g.room } });
    } catch (e: any) {
      err = e?.message || "Couldn't join game voice";
      const c = conns.get(g.room);
      if (c) await drop(g.room, c);
      continue;
    }
    const talk = info.talk ?? g.talk;
    const have = conns.get(g.room);
    if (have && have.name === info.room) {
      have.talk = talk;
      continue;
    }
    if (have) await drop(g.room, have);
    try {
      await connect(g.room, info, talk);
    } catch (e: any) {
      err = "Couldn't join game voice: " + (e?.message || e);
    }
  }
  useGameVoice.setState({ error: err });
  publish();
  if (!conns.size) releaseCallAudio("lobby");
  await mic();
}

async function connect(label: string, info: { url: string; token: string; room: string }, talk: boolean) {
  const r = new Room({ disconnectOnPageLeave: false });
  const el = document.createElement("div");
  box.appendChild(el);
  const c: Conn = { room: r, name: info.room, talk, label, box: el, speaking: [] };
  conns.set(label, c);
  r.on(RoomEvent.TrackSubscribed, (track: RemoteTrack, _pub, p) => {
    if (track.kind !== Track.Kind.Audio) return;
    const a = track.attach() as HTMLAudioElement;
    a.dataset.uid = p.identity;
    a.muted = !!useVoice.getState().deafened;
    el.appendChild(a);
    // the volume and mute you set on them (and the overall voices level) count here too
    try {
      p.setVolume(voiceVolume(p.identity), Track.Source.Microphone);
    } catch {}
  })
    .on(RoomEvent.TrackUnsubscribed, (track) => track.detach().forEach((a) => a.remove()))
    .on(RoomEvent.ActiveSpeakersChanged, (ps) => {
      c.speaking = ps.map((p) => p.identity);
      publish();
    })
    .on(RoomEvent.Disconnected, () => {
      if (conns.get(label) !== c) return;
      conns.delete(label);
      el.remove();
      publish();
      // removed by the server (the room changed): the next route joins the right one
      sync();
    });
  // Android app: the mic opens before anyone's voice plays, so voices are call sound (callaudio.ts)
  if (talk) await holdCallAudio("lobby");
  try {
    await r.connect(info.url, info.token, { autoSubscribe: true });
  } catch (e) {
    if (conns.get(label) === c) conns.delete(label);
    el.remove();
    throw e;
  }
}

async function drop(label: string, c: Conn) {
  if (conns.get(label) === c) conns.delete(label);
  c.box.remove();
  await c.room.disconnect().catch(() => {});
}

/** Your mic follows Llamble's mute, Silent and push-to-talk, and only goes into rooms you may
 *  talk in. */
async function mic() {
  const v = useVoice.getState();
  for (const c of conns.values()) {
    try {
      const on = c.talk && !v.muted && !v.deafened;
      await c.room.localParticipant.setMicrophoneEnabled(on);
      if (on) ptt(c, pttIsOpen());
    } catch (e: any) {
      useGameVoice.setState({ error: "Microphone: " + (e?.message || e) });
    }
  }
}

function ptt(c: Conn, open: boolean) {
  const t = c.room.localParticipant.getTrackPublication(Track.Source.Microphone)?.track;
  if (!t) return;
  if (open && t.isMuted) t.unmute().catch(() => {});
  else if (!open && !t.isMuted) t.mute().catch(() => {});
}

/** Turned someone down, muted them, or moved the voices slider: lobby voice follows. */
onVolumes(() => {
  for (const c of conns.values())
    for (const p of c.room.remoteParticipants.values()) {
      try {
        p.setVolume(voiceVolume(p.identity), Track.Source.Microphone);
      } catch {}
    }
});

onPushToTalk((open) => {
  for (const c of conns.values()) if (c.talk) ptt(c, open);
});

useVoice.subscribe((v, p) => {
  if (v.muted !== p.muted || v.deafened !== p.deafened) {
    mic();
    box.querySelectorAll("audio").forEach((el) => ((el as HTMLAudioElement).muted = !!v.deafened));
  }
  // joined or left the lobby's call: that changes whether this device follows the split
  if (v.channelId !== p.channelId) {
    hush();
    sync();
  }
});
