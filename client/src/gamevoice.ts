// Game voice: the voice room a game's lobby puts you in (team voice). The server decides the
// room ("lobby", your "team", or "spectators") and only gives a token for that one; this joins
// it, sends your mic (Llamble's own mute and Silent apply) and plays the others.
// - People in the lobby's call are moved to their team room on their own when the game splits
//   the call (the server turns the call off for them meanwhile), and back after it.
// - Everyone else joins only when they press "Join race voice".
import { Room, RoomEvent, Track, type RemoteTrack } from "livekit-client";
import { create } from "zustand";
import { api } from "./api";
import { restoreCallMic, useVoice } from "./voice";

export type VoiceRoute = {
  lobby: string;
  /** "lobby" | "team" | "spectators" | "main" (your call); null: none */
  room: string | null;
  team?: number | null;
  hear?: string[];
  /** a game voice room is yours now */
  game_room: boolean;
  /** the lobby's call */
  call?: string | null;
  /** the game split the call into teams */
  split?: boolean;
};

type GV = {
  route: VoiceRoute | null;
  /** pressed "Join race voice" (for this lobby) */
  wanted: string | null;
  /** connected to this game voice room */
  joined: string | null;
  speaking: string[];
  error: string | null;
};

export const useGameVoice = create<GV>(() => ({ route: null, wanted: null, joined: null, speaking: [], error: null }));

let room: Room | null = null;
let busy = Promise.resolve();
const box = document.createElement("div");
box.style.display = "none";
document.body?.appendChild(box);

function inLobbyCall(r: VoiceRoute): boolean {
  return !!r.call && useVoice.getState().channelId === r.call;
}

/** Should this device be in a game voice room right now. */
function shouldJoin(r: VoiceRoute | null, wanted: string | null): boolean {
  if (!r || !r.game_room) return false;
  // in the lobby's call: moved along with it; otherwise only when asked
  return (inLobbyCall(r) && !!r.split) || wanted === r.lobby;
}

/** The server says where your voice goes now. */
export function onVoiceRoute(r: VoiceRoute) {
  const prev = useGameVoice.getState().route;
  useGameVoice.setState({ route: r.room ? r : null, ...(r.room ? {} : { wanted: null }) });
  // back from a split game: the call is on again
  if (prev?.split && !r.split && r.call && useVoice.getState().channelId === r.call) restoreCallMic();
  sync();
}

/** "Join race voice" (or leave it). */
export function setGameVoiceWanted(lobby: string | null) {
  useGameVoice.setState({ wanted: lobby, error: null });
  sync();
}

function sync() {
  busy = busy.then(apply).catch(() => {});
}

async function apply() {
  const { route, wanted, joined } = useGameVoice.getState();
  const want = shouldJoin(route, wanted);
  if (!want) {
    if (room) await leave();
    return;
  }
  // the room's name is the server's; ask for a token (the server says which room it's for)
  let info: { url: string; token: string; room: string };
  try {
    info = await api("/api/games/voice", { body: { lobby: route!.lobby } });
  } catch (e: any) {
    useGameVoice.setState({ error: e?.message || "Couldn't join game voice" });
    if (room) await leave();
    return;
  }
  if (room && joined === info.room) return;
  if (room) await leave();
  const r = new Room({ disconnectOnPageLeave: false });
  room = r;
  r.on(RoomEvent.TrackSubscribed, (track: RemoteTrack, _pub, p) => {
    if (track.kind !== Track.Kind.Audio) return;
    const el = track.attach() as HTMLAudioElement;
    el.dataset.uid = p.identity;
    el.muted = !!useVoice.getState().deafened;
    box.appendChild(el);
  })
    .on(RoomEvent.TrackUnsubscribed, (track) => track.detach().forEach((el) => el.remove()))
    .on(RoomEvent.ActiveSpeakersChanged, (ps) => useGameVoice.setState({ speaking: ps.map((p) => p.identity) }))
    .on(RoomEvent.Disconnected, () => {
      if (room !== r) return;
      room = null;
      box.innerHTML = "";
      useGameVoice.setState({ joined: null, speaking: [] });
      // removed by the server (the room changed): the next route joins the right one
      sync();
    });
  try {
    await r.connect(info.url, info.token, { autoSubscribe: true });
    if (room !== r) return;
    useGameVoice.setState({ joined: info.room, error: null });
    await mic();
  } catch (e: any) {
    if (room === r) room = null;
    useGameVoice.setState({ joined: null, error: "Couldn't join game voice: " + (e?.message || e) });
  }
}

async function leave() {
  const r = room;
  room = null;
  box.innerHTML = "";
  useGameVoice.setState({ joined: null, speaking: [] });
  if (r) await r.disconnect().catch(() => {});
}

/** Your mic follows Llamble's mute and Silent. */
async function mic() {
  const v = useVoice.getState();
  if (!room) return;
  try {
    await room.localParticipant.setMicrophoneEnabled(!v.muted && !v.deafened);
  } catch (e: any) {
    useGameVoice.setState({ error: "Microphone: " + (e?.message || e) });
  }
}

useVoice.subscribe((v, p) => {
  if (v.muted !== p.muted || v.deafened !== p.deafened) {
    mic();
    box.querySelectorAll("audio").forEach((el) => ((el as HTMLAudioElement).muted = !!v.deafened));
  }
  // joined or left the lobby's call: that changes whether this device follows the split
  if (v.channelId !== p.channelId) sync();
});
