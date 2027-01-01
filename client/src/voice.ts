import { quiet } from "./silence";
import { useGames } from "./games";
import { areaFor, cropToWindow, stopArea } from "./sharearea";
import { startNativeSound, type NativeSound } from "./appsound";
import {
  AudioPresets, ConnectionState, DisconnectReason, LocalParticipant, Participant, RemoteParticipant, RemoteTrack,
  Room, RoomEvent, ScreenSharePresets, Track, VideoPreset, VideoPresets, LocalAudioTrack, LocalVideoTrack, type RemoteTrackPublication, type VideoCodec,
} from "livekit-client";
import { create } from "zustand";
import { checkGateway, serverRestarting } from "./gateway";
import { Backoff } from "./backoff";
import { api } from "./api";
import { sounds } from "./sounds";
import { helpers, needsChain, virtualKey, type MicSound, type PushToTalk } from "./micsound";
import { MicProcessor, micContext, phoneOwnsNoise } from "./micfx";
import { needsBackup, pickCodec, useEncoder, verifyEncoder, type VideoKind } from "./encoder";
import { onEvent, useStore } from "./store";
import { featureOn } from "./features";
import { isAndroidApp, onAndroid } from "./android";
import { holdCallAudio, releaseCallAudio, renewCallAudio } from "./callaudio";
import { startSpeaking, stopSpeaking } from "./speaking";
import { canPhoneShare, startPhoneCapture, type PhoneCapture } from "./phonescreen";

export interface VoiceUI {
  channelId: string | null;
  status: "idle" | "connecting" | "connected" | "reconnecting";
  /** while connecting: which step it's on (so a slow join says where it's slow) */
  step?: string;
  muted: boolean;
  /** the browser stopped the mic (Safari in the background, the screen locked) and it couldn't
   *  come back on by itself: a bar asks for a tap */
  micStopped?: boolean;
  deafened: boolean;
  camera: boolean;
  screen: boolean;
  /** what sound the screen share carries: "app", "game:<name>", "all-but-llamble", "pc" (everything), or null */
  shareSound?: string | null;
  speaking: string[];
  canSpeak: boolean;
  /** Watch Party: came in while something was playing, so the mic is held for now */
  held: boolean;
  /** "Mute people": everyone else's voice is silenced for me (shows and movies still play) */
  peopleMuted: boolean;
  /** every shared screen's sound off, just for me (until I turn it back on or leave) */
  screensMuted: boolean;
  /** "Friends only": I hear only my friends here, and only they hear my voice (my screen and
   * camera still go to everyone) */
  friendsOnly: boolean;
  canVideo: boolean;
  error: string | null;
  version: number;
  pickerOpen: boolean;
  /** push-to-talk is on / the key is held right now */
  ptt?: boolean;
  pttOpen?: boolean;
  /** the browser is blocking call audio until the user clicks */
  audioBlocked?: boolean;
}

export const useVoice = create<VoiceUI>(() => ({
  channelId: null,
  status: "idle",
  muted: localStorage.getItem("llamble.muted") === "1",
  deafened: localStorage.getItem("llamble.deafened") === "1",
  camera: false,
  screen: false,
  speaking: [],
  canSpeak: true,
  held: false,
  peopleMuted: false,
  screensMuted: false,
  friendsOnly: localStorage.getItem("llamble.friendsOnly") === "1",
  canVideo: true,
  error: null,
  version: 0,
  pickerOpen: false,
}));
const vset = useVoice.setState;
const vget = useVoice.getState;
const bump = () => vset((s) => ({ version: s.version + 1 }));

let room: Room | null = null;
let localSpeaking = false;
// the channel the user means to be in; survives dropped connections so we can rejoin
let wanted: string | null = null;
let rejoinTimer: number | undefined;
let rejoinStarted = 0;
let rejoinAt = 0;
// rejoining a dropped call waits a random time that grows with each failed try, so a server
// restart doesn't bring every call back in the same second (see backoff.ts); LiveKit's own
// quick reconnects inside a call use the same timing
const rejoinBackoff = new Backoff();
const livekitBackoff = new Backoff();
const reconnectPolicy = {
  nextRetryDelayInMs: (c: { retryCount: number; elapsedMs: number }) => {
    if (c.retryCount >= 8 || c.elapsedMs > 45_000) return null; // then we rejoin by ourselves
    if (c.retryCount === 0 && serverRestarting()) return livekitBackoff.restarting();
    return livekitBackoff.delayFor(c.retryCount);
  },
};
const audioBox = (() => {
  const d = document.createElement("div");
  d.style.display = "none";
  document.body.appendChild(d);
  return d;
})();

export function getRoom() {
  return room;
}

export const prefs = {
  get(k: string, d = ""): string {
    return localStorage.getItem("llamble." + k) ?? d;
  },
  set(k: string, v: string) {
    localStorage.setItem("llamble." + k, v);
  },
  bool(k: string, d = true): boolean {
    const v = localStorage.getItem("llamble." + k);
    return v === null ? d : v === "1";
  },
};

// devices seen on this machine (refreshed on device changes); a saved device that's
// been unplugged falls back to the system default instead of failing
let knownInputs: string[] | null = null;
async function refreshDevices() {
  try {
    knownInputs = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "audioinput").map((d) => d.deviceId);
  } catch {
    knownInputs = null;
  }
}

// ---- mic sound (see micsound.ts for presets, micfx.ts for the audio chain) ----
/** The instance's mic bitrates (Settings → My Llamble Instance → Settings & Updates). */
export function micLimits(media = useStore.getState().config.media): { def: number; max: number } {
  const max = (media?.mic_max_kbps ?? 510) * 1000;
  return { def: Math.min((media?.mic_default_kbps ?? 128) * 1000, max), max };
}

/** True while this person hasn't picked their own mic sound: they get the server's default. */
export function followsServerDefault(): boolean {
  micSound(); // settles older settings first
  return !prefs.get("micSound");
}

export function micSound(): MicSound {
  const saved = prefs.get("micSound");
  if (saved) {
    try {
      return { ...helpers(micLimits().def), ...JSON.parse(saved) };
    } catch {}
  }
  // Older versions kept separate keys. Anyone who never changed them follows the server's
  // default; anyone who did keeps their choices.
  const old = ["audioBitrate", "noiseSuppression", "echoCancellation", "autoGainControl", "micStereo", "trimSilence", "repairPackets", "studioMic"];
  const touched =
    old.some((k) => prefs.get(k) !== "") &&
    !(
      (prefs.get("audioBitrate") || "96000") === "96000" &&
      prefs.bool("noiseSuppression") &&
      prefs.bool("echoCancellation") &&
      prefs.bool("autoGainControl") &&
      !prefs.bool("micStereo", false) &&
      prefs.bool("trimSilence", true) &&
      prefs.bool("repairPackets", true) &&
      prefs.get("studioMic") !== "1"
    );
  if (!touched) return helpers(micLimits().def);
  const studio = prefs.get("studioMic") === "1";
  const m: MicSound = {
    ...helpers(micLimits().def),
    bitrate: Number(prefs.get("audioBitrate", "96000")) || 96000,
    stereo: studio || prefs.bool("micStereo", false),
    noise: prefs.bool("noiseSuppression") && !studio ? "browser" : "off",
    echoCancellation: prefs.bool("echoCancellation") && !studio,
    autoGainControl: prefs.bool("autoGainControl") && !studio,
    trimSilence: !studio && prefs.bool("trimSilence", true),
    repairPackets: !studio && prefs.bool("repairPackets", true),
  };
  for (const k of old) prefs.set(k, "");
  prefs.set("micSound", JSON.stringify(m));
  return m;
}

/** How many channels the mic is really being recorded in right now (in a call), as the browser reports it. */
export function micChannels(): number | undefined {
  const t = room?.localParticipant.getTrackPublication(Track.Source.Microphone)?.track?.mediaStreamTrack;
  const n = t?.getSettings().channelCount;
  return typeof n === "number" ? n : undefined;
}

/** Go back to following the server's default. */
export function applyServerDefault() {
  const before = micSound();
  prefs.set("micSound", "");
  reapplyMic(before, micSound());
}

/** What actually gets sent: your bitrate, capped at the server's maximum. */
function sentBitrate(m = micSound()) {
  return Math.min(m.bitrate, micLimits().max);
}

// the admin changed the default or maximum: anyone whose sent bitrate changes gets it right away
useStore.subscribe((st, prev) => {
  const a = st.config.media;
  const b = prev.config.media;
  if (a?.mic_default_kbps === b?.mic_default_kbps && a?.mic_max_kbps === b?.mic_max_kbps) return;
  const chosen = (media: typeof a) => (prefs.get("micSound") ? micSound().bitrate : micLimits(media).def);
  const now = Math.min(chosen(a), micLimits(a).max);
  const was = Math.min(chosen(b), micLimits(b).max);
  if (now !== was) reapplyMic({ ...micSound(), bitrate: -1 }, micSound());
});

let applyTimer: number | undefined;
let applyFrom: MicSound | null = null;
export function setMicSound(next: MicSound) {
  // sliders fire constantly: apply once they settle (comparing against what's actually live)
  applyFrom ??= micSound();
  prefs.set("micSound", JSON.stringify(next));
  clearTimeout(applyTimer);
  applyTimer = window.setTimeout(() => {
    const from = applyFrom!;
    applyFrom = null;
    reapplyMic(from, micSound());
  }, 350);
}

export function pushToTalk(): PushToTalk {
  const def: PushToTalk = { on: false, key: "Mouse4", releaseMs: 250 };
  try {
    return { ...def, ...JSON.parse(prefs.get("pushToTalk") || "{}") };
  } catch {
    return def;
  }
}

export function setPushToTalk(p: PushToTalk) {
  prefs.set("pushToTalk", JSON.stringify(p));
  startPtt();
  applyPtt();
}

/** Use new mic settings right away if you're in a call. */
export async function reapplyMic(before: MicSound, next: MicSound) {
  const r = room;
  const st = vget();
  if (!r || st.status !== "connected" || !st.canSpeak) return;
  // these are fixed when the mic is captured/published: send a fresh mic track
  const capture = ["bitrate", "stereo", "echoCancellation", "autoGainControl", "trimSilence", "repairPackets"] as const;
  const phoneNs = (x: MicSound) => x.noise === "browser" || (phoneOwnsNoise() && x.noise !== "off");
  const fresh = capture.some((k) => before[k] !== next[k]) || phoneNs(before) !== phoneNs(next);
  try {
    if (fresh) {
      const pub = r.localParticipant.getTrackPublication(Track.Source.Microphone);
      if (pub?.track) await r.localParticipant.unpublishTrack(pub.track, true);
      await renewCallAudio(audioCapture());
      if (!st.muted && !st.deafened) await setMic(r, true);
    } else {
      await attachChain(r);
    }
  } catch (e) {
    micError(e);
  }
}

/** Sound you share with a screen (games, videos, music): always stereo and untouched; bitrate is yours to pick. */
export function shareAudioBitrate(): number {
  return Number(prefs.get("shareAudioBitrate", "160000")) || 160000;
}

function audioCapture() {
  let dev = prefs.get("audioInput");
  if (dev && knownInputs && !knownInputs.includes(dev)) dev = "";
  const m = micSound();
  return {
    deviceId: dev || undefined,
    echoCancellation: m.echoCancellation,
    // on the Android app any noise suppression is the phone's own (micfx.ts)
    noiseSuppression: m.noise === "browser" || (phoneOwnsNoise() && m.noise !== "off"),
    autoGainControl: m.autoGainControl,
    channelCount: m.stereo ? 2 : 1,
    sampleRate: 48000,
  };
}

/** How the mic is sent (see MicSound). */
function micPublish() {
  const m = micSound();
  return { forceStereo: m.stereo, dtx: m.trimSilence, red: m.repairPackets, audioPreset: { maxBitrate: sentBitrate(m) } };
}

/** Turn the mic on/off, with our audio chain and push-to-talk applied. */
async function setMic(r: Room, on: boolean) {
  await r.localParticipant.setMicrophoneEnabled(on, audioCapture(), micPublish());
  if (on) await attachChain(r);
  applyPtt();
}

/** A game's team voice is over: the server gave the call back what you may send, so the mic
 *  goes back on in it (if you weren't muted). */
export async function restoreCallMic() {
  const r = room;
  const s = vget();
  if (!r || !s.canSpeak) return;
  await setMic(r, !s.muted && !s.deafened).catch(micError);
  bump();
}

// ---- push-to-talk ----
let pttHeld = false;
let pttRelease: number | undefined;
let pttNative = false;
let pttOff: (() => void) | null = null;

const pttWatchers = new Set<(open: boolean) => void>();
/** Is the mic open as far as push-to-talk goes (always, with push-to-talk off). Game voice
 *  rooms follow it too: `onPushToTalk` hears every change. */
export function pttIsOpen(): boolean {
  return !pushToTalk().on || pttHeld;
}
export function onPushToTalk(f: (open: boolean) => void): () => void {
  pttWatchers.add(f);
  return () => pttWatchers.delete(f);
}

/** The mic sends only while the key is held (plus a short tail so word endings aren't cut). */
function applyPtt() {
  const p = pushToTalk();
  pttWatchers.forEach((f) => f(!p.on || pttHeld));
  vset({ ptt: p.on && !!room, pttOpen: p.on && pttHeld });
  const track = room?.localParticipant.getTrackPublication(Track.Source.Microphone)?.track as LocalAudioTrack | undefined;
  const st = vget();
  if (!track || st.muted || st.deafened) return;
  const open = !p.on || pttHeld;
  if (open && track.isMuted) track.unmute().catch(() => {});
  else if (!open && !track.isMuted) track.mute().catch(() => {});
}

function pttKey(down: boolean) {
  const p = pushToTalk();
  if (!p.on) return;
  clearTimeout(pttRelease);
  if (down) {
    if (!pttHeld) {
      pttHeld = true;
      applyPtt();
    }
  } else {
    pttRelease = window.setTimeout(() => {
      pttHeld = false;
      applyPtt();
    }, p.releaseMs);
  }
}

const mouseCode = (e: MouseEvent) => (e.button === 1 ? "Mouse3" : e.button === 3 ? "Mouse4" : e.button === 4 ? "Mouse5" : "");
window.addEventListener("keydown", (e) => !pttNative && !e.repeat && e.code === pushToTalk().key && pttKey(true));
window.addEventListener("keyup", (e) => !pttNative && e.code === pushToTalk().key && pttKey(false));
window.addEventListener("mousedown", (e) => {
  if (pttNative || mouseCode(e) !== pushToTalk().key || !pushToTalk().on) return;
  e.preventDefault();
  pttKey(true);
});
window.addEventListener("mouseup", (e) => {
  if (pttNative || mouseCode(e) !== pushToTalk().key || !pushToTalk().on) return;
  e.preventDefault(); // the back/forward side buttons would otherwise navigate
  pttKey(false);
});
// the browser stops seeing keys when the window loses focus: don't leave the mic open
window.addEventListener("blur", () => !pttNative && pttHeld && pttKey(false));

/** In the Windows app the helper watches the key everywhere (even in a game); in a browser only this tab sees it. */
function startPtt() {
  const n = window.llambleNative?.ptt;
  pttOff?.();
  pttOff = null;
  pttNative = false;
  n?.stop();
  const p = pushToTalk();
  if (!n || !p.on || !room) return;
  const vk = virtualKey(p.key);
  if (!vk) return;
  pttOff = n.on((down) => pttKey(down));
  n.start(vk).then((ok) => (pttNative = !!ok)).catch(() => {});
}

function stopPtt() {
  pttOff?.();
  pttOff = null;
  pttNative = false;
  pttHeld = false;
  window.llambleNative?.ptt?.stop();
  vset({ ptt: false, pttOpen: false });
}

/** Put the mic through micfx's chain when a setting needs it (AI noise suppression, tone, gate...). */
async function attachChain(r: Room) {
  const track = r.localParticipant.getTrackPublication(Track.Source.Microphone)?.track as LocalAudioTrack | undefined;
  if (!track) return;
  const m = micSound();
  const current = track.getProcessor() as MicProcessor | undefined;
  try {
    if (!needsChain(m)) {
      if (current) await track.stopProcessor();
      return;
    }
    if (current?.name === "llamble-mic" && JSON.stringify(current.sound) === JSON.stringify(m)) return;
    await track.setAudioContext(micContext());
    await track.setProcessor(new MicProcessor(m));
  } catch (e: any) {
    console.warn("mic chain failed", e);
    vset({ error: "Couldn't start noise suppression / mic effects; your mic is being sent without them. (" + (e?.message || e) + ")" });
  }
}

/** Per-person volume, 0..1 (the audio player can't go above 100%; older versions allowed up to 200%). */
function userVolume(uid: string): number {
  const v = Number(prefs.get("vol." + uid, "1"));
  return Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : 1;
}

/** Muted just for me: their voice is silent, whatever their volume (remembered on this device). */
export function userMuted(uid: string): boolean {
  return prefs.get("mute." + uid, "") === "1";
}

const isFriend = (uid: string) => useStore.getState().friends[uid]?.state === "friend";
/** not a person: the AI, a recorder (they always get my voice) */
const notAPerson = (uid: string) => {
  const u = useStore.getState().users[uid];
  return !u || !!u.is_bot;
};

/** The overall mix, just for me (remembered on this device): how loud all voices are, and how
 *  loud all stream sound is (shared screens, Watch Parties), 0..1 each. They sit on top of each
 *  person's own volume and mute, so a spectator can keep voices low and the stream up. */
export type Mix = "voices" | "streams";
export function mixLevel(k: Mix): number {
  const v = Number(prefs.get("mix." + k, "1"));
  return Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : 1;
}
export function setMixLevel(k: Mix, v: number) {
  prefs.set("mix." + k, String(Math.max(0, Math.min(1, v))));
  applyVolumes();
  bump();
}

/** Volume changes, for other voice (lobby voice, gamevoice.ts) to follow. */
const volumeWatchers = new Set<() => void>();
export function onVolumes(f: () => void) {
  volumeWatchers.add(f);
  return () => volumeWatchers.delete(f);
}

/** How loud someone's voice is for me right now: my mute choices first, then their volume, then
 *  the overall voices level. The same everywhere you hear them (voice rooms, calls, lobbies). */
export function voiceVolume(uid: string): number {
  const v = vget();
  if (v.peopleMuted || userMuted(uid)) return 0;
  if (v.friendsOnly && !isFriend(uid) && !notAPerson(uid)) return 0;
  return userVolume(uid) * mixLevel("voices");
}

/** A shared screen's own sound, just for me: its volume (0..1) and mute, apart from the
 * person's voice (remembered on this device). */
export function screenVolume(uid: string): number {
  const v = Number(prefs.get("svol." + uid, "1"));
  return Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : 1;
}
export function screenMuted(uid: string): boolean {
  return prefs.get("smute." + uid, "") === "1";
}
function screenLevel(uid: string): number {
  return vget().screensMuted || screenMuted(uid) ? 0 : screenVolume(uid) * mixLevel("streams");
}
export function setScreenVolume(uid: string, v: number) {
  v = Math.max(0, Math.min(1, v));
  prefs.set("svol." + uid, String(v));
  // turning it up un-mutes it
  if (v > 0 && screenMuted(uid)) prefs.set("smute." + uid, "");
  applyVolumes();
  bump();
}
export function setScreenMuted(uid: string, on: boolean) {
  prefs.set("smute." + uid, on ? "1" : "");
  applyVolumes();
  bump();
}
/** "Mute all screens" in a room: every shared screen's sound off for me. */
export function setScreensMuted(on: boolean) {
  vset({ screensMuted: on });
  applyVolumes();
  bump();
}

/** Set everyone's voice and screen sound volume from my choices. */
function applyVolumes() {
  for (const p of room?.remoteParticipants.values() || []) {
    try {
      p.setVolume(voiceVolume(p.identity), Track.Source.Microphone);
      p.setVolume(screenLevel(p.identity), Track.Source.ScreenShareAudio);
    } catch {}
  }
  volumeWatchers.forEach((f) => f());
}

/** Friends only: everyone but my friends (and the AI or a recorder) gets everything I send except
 * my voice. Otherwise everyone gets everything. */
function applyListeners() {
  const lp = room?.localParticipant;
  if (!lp) return;
  try {
    if (!vget().friendsOnly) return lp.setTrackSubscriptionPermissions(true);
    const notVoice = [...lp.trackPublications.values()].filter((t) => t.source !== Track.Source.Microphone).map((t) => t.trackSid);
    lp.setTrackSubscriptionPermissions(
      false,
      [...(room?.remoteParticipants.values() || [])].map((p) =>
        isFriend(p.identity) || notAPerson(p.identity) ? { participantIdentity: p.identity, allowAll: true } : { participantIdentity: p.identity, allowAll: false, allowedTrackSids: notVoice },
      ),
    );
  } catch (e) {
    console.warn("friends only", e);
  }
}

/** "Mute people": silence everyone else's voices for me until I turn it off. Shared screens'
 * and Watch Party sound keep playing. */
export function setPeopleMuted(on: boolean) {
  const wasFriends = vget().friendsOnly;
  vset({ peopleMuted: on, friendsOnly: on ? false : wasFriends });
  applyVolumes();
  if (wasFriends && on) {
    applyListeners();
    syncServerState();
  }
}

/** "Friends only": hear only friends, and only friends hear my voice. */
export function setFriendsOnly(on: boolean) {
  localStorage.setItem("llamble.friendsOnly", on ? "1" : "0");
  vset({ friendsOnly: on, peopleMuted: on ? false : vget().peopleMuted });
  applyVolumes();
  applyListeners();
  if (room) syncServerState();
}

export function setUserVolume(uid: string, v: number) {
  v = Math.max(0, Math.min(1, v));
  prefs.set("vol." + uid, String(v));
  applyVolumes();
}

export function setUserMuted(uid: string, on: boolean) {
  prefs.set("mute." + uid, on ? "1" : "");
  applyVolumes();
}

// someone became (or stopped being) a friend while friends-only is on
useStore.subscribe((st, prev) => {
  if (st.friends !== prev.friends && vget().friendsOnly) {
    applyVolumes();
    applyListeners();
  }
});

function syncServerState() {
  const s = vget();
  api("/api/voice/state", { method: "PATCH", body: { muted: s.muted || !s.canSpeak, deafened: s.deafened, video: s.camera, screen: s.screen, friends_only: s.friendsOnly } }).catch(() => {});
}

/** You're in a game lobby's voice instead of this call: the call's voices stop playing (video and
 *  shared sound stay). */
let hushed = false;
export function hushCall(on: boolean) {
  if (hushed === on) return;
  hushed = on;
  applyDeafen();
}

/** Headphones off ("silent"): nobody's voice, but shared screens and movies keep their sound. */
function applyDeafen() {
  const deaf = vget().deafened || hushed;
  audioBox.querySelectorAll("audio").forEach((a) => ((a as HTMLAudioElement).muted = deaf && (a as HTMLAudioElement).dataset.share !== "1"));
}

function attachAudio(track: RemoteTrack, p: RemoteParticipant) {
  if (track.kind !== Track.Kind.Audio) return;
  const el = track.attach() as HTMLAudioElement;
  el.dataset.uid = p.identity;
  if (track.source === Track.Source.ScreenShareAudio) el.dataset.share = "1";
  el.muted = (vget().deafened || hushed) && track.source !== Track.Source.ScreenShareAudio;
  const out = prefs.get("audioOutput");
  if (out && "setSinkId" in el) (el as any).setSinkId(out).catch(() => {});
  audioBox.appendChild(el);
  try {
    const share = track.source === Track.Source.ScreenShareAudio;
    p.setVolume(share ? screenLevel(p.identity) : voiceVolume(p.identity), share ? Track.Source.ScreenShareAudio : Track.Source.Microphone);
  } catch (e) {
    console.warn("volume", e); // never let a volume setting stop you hearing someone
  }
}

/** The tutorial's practice rooms: joining one is handled by the tutorial, not a real call. */
export const voiceHooks: { join?: (channelId: string) => boolean; leave?: () => void } = {};

/** Lobby voice (gamevoice.ts) hooks in here: one voice at a time on a device, so joining a
 *  voice room and "Leave voice" (the voice bar, the space) drop lobby voice too. */
export const gameVoiceHooks: { drop?: () => void } = {};

export async function joinVoice(channelId: string) {
  if (voiceHooks.join?.(channelId)) return;
  if (vget().channelId === channelId && room) return;
  // invisible people would give themselves away in a live room: say so, and go online first
  if (useStore.getState().myStatus.status === "invisible") {
    const { openModal } = await import("./ui");
    const { goOnline } = await import("./viewing");
    openModal({
      kind: "confirm",
      title: "You're invisible",
      body: "Joining shows you as Online to everyone, so people know who's in the room. Go online and join?",
      confirmLabel: "Go online and join",
      onConfirm: () => {
        goOnline();
        return joinVoice(channelId);
      },
    });
    return;
  }
  // one voice at a time: out of lobby voice (the server ends it for your other devices too)
  gameVoiceHooks.drop?.();
  if (room) await leaveVoice(false);
  if (!window.isSecureContext) {
    vset({ error: "Voice and video need a secure (https://) connection in a browser. Use the desktop app, or open Llamble through its HTTPS address." });
    return;
  }
  clearTimeout(rejoinTimer);
  rejoinStarted = 0;
  rejoinBackoff.reset();
  wanted = channelId;
  await connect(channelId, false);
}

function scheduleRejoin(channelId: string, restarting = false) {
  if (wanted !== channelId) return;
  // the first try after the drop: the server restarting means a longer random wait
  const first = !rejoinStarted;
  if (!rejoinStarted) rejoinStarted = Date.now();
  if (Date.now() - rejoinStarted > 3 * 60_000) {
    wanted = null;
    releaseCallAudio("voice");
    rejoinStarted = 0;
    vset({ channelId: null, status: "idle", error: "Lost the voice connection to the server. Click the room to rejoin." });
    bump();
    return;
  }
  vset({ channelId, status: "reconnecting", speaking: [] });
  const ms = first && (restarting || serverRestarting()) ? rejoinBackoff.restarting() : rejoinBackoff.next();
  rejoinAt = Date.now() + ms;
  clearTimeout(rejoinTimer);
  rejoinTimer = window.setTimeout(() => connect(channelId, true), ms);
}

// network back or the app on screen while waiting to rejoin: try in a moment
function rejoinSoon() {
  const s = vget();
  if (room || !wanted || s.status !== "reconnecting" || s.channelId !== wanted) return;
  const ms = rejoinBackoff.soon();
  if (rejoinAt - Date.now() <= ms) return;
  const cid = wanted;
  rejoinAt = Date.now() + ms;
  clearTimeout(rejoinTimer);
  rejoinTimer = window.setTimeout(() => connect(cid, true), ms);
}
if (typeof window !== "undefined") {
  window.addEventListener("online", rejoinSoon);
  document.addEventListener("visibilitychange", () => document.visibilityState === "visible" && rejoinSoon());
}

async function connect(channelId: string, rejoining: boolean) {
  if (wanted !== channelId) return;
  // a call (DM or party) starts like a phone call: your mic on and their sound on, whatever
  // mute you last left a server voice room with
  const kind = useStore.getState().channels[channelId]?.kind;
  if (!rejoining && (kind === "dm" || kind === "party") && (vget().muted || vget().deafened || vget().friendsOnly)) {
    vset({ muted: false, deafened: false, friendsOnly: false });
    localStorage.setItem("llamble.muted", "0");
    localStorage.setItem("llamble.deafened", "0");
    localStorage.setItem("llamble.friendsOnly", "0");
  }
  vset({ channelId, status: rejoining ? "reconnecting" : "connecting", error: null, camera: false, screen: false, speaking: [] });
  await refreshDevices();
  let info: { url: string; token: string; can_speak: boolean; can_video: boolean; held?: boolean };
  vset({ step: "Asking your server to join" });
  try {
    // a request on a connection that died in the background can hang for ~40s: give up after
    // 8s and try once more (that one gets a fresh connection)
    const ask = () =>
      Promise.race([
        api(`/api/channels/${channelId}/voice`, { method: "POST" }),
        new Promise<never>((_, no) => setTimeout(() => no(Object.assign(new Error("timed out"), { slow: true })), 8000)),
      ]);
    info = await ask().catch((e) => (e?.slow ? (checkGateway(), ask()) : Promise.reject(e)));
  } catch (e: any) {
    // server unreachable (restarting, network blip): keep trying; a real refusal stops
    if (rejoining && (e?.status === undefined || e.status >= 500)) return scheduleRejoin(channelId);
    wanted = null;
    releaseCallAudio("voice");
    vset({ channelId: null, status: "idle", error: e.message });
    return;
  }
  if (wanted !== channelId) {
    // hung up (or the call ended) while the server was still letting us in: it has us in the
    // room now, so tell it we left, or we'd sit in it on everyone's screens
    if (wanted === null) api("/api/voice/leave", { method: "POST" }).catch(() => {});
    return;
  }
  const r = new Room({
    // a call ends only when someone hangs up: opening a link, switching apps or the page
    // starting to unload must never take you out of it
    disconnectOnPageLeave: false,
    reconnectPolicy,
    // the desktop app keeps full video while minimized (a show may be recording)
    // bandwidth saver: video nobody's looking at isn't sent (video tiles re-attach when the app
    // comes back, so a paused video always restarts; see Tile)
    adaptiveStream: prefs.bool("videoSaver") ? { pauseVideoInBackground: !window.llambleNative } : false,
    dynacast: true,
    audioCaptureDefaults: audioCapture(),
    videoCaptureDefaults: { deviceId: prefs.get("videoInput") || undefined, resolution: cameraResolution() },
    publishDefaults: {
      audioPreset: { maxBitrate: sentBitrate() },
      dtx: micSound().trimSilence,
      red: micSound().repairPackets,
      videoCodec: "vp9",
      backupCodec: true,
      videoSimulcastLayers: cameraLayers(),
      screenShareEncoding: ScreenSharePresets.h1080fps30.encoding,
    },
    audioOutput: prefs.get("audioOutput") ? { deviceId: prefs.get("audioOutput") } : undefined,
  });
  room = r;
  r.on(RoomEvent.TrackSubscribed, (track, pub, p) => {
    // someone's video/stream you haven't chosen to watch: don't download it
    if (!wantTrack(p.identity, pub.source)) {
      (pub as RemoteTrackPublication).setSubscribed(false);
      bump();
      return;
    }
    attachAudio(track, p);
    bump();
  })
    .on(RoomEvent.TrackPublished, (pub, p) => {
      if (!wantTrack(p.identity, pub.source)) pub.setSubscribed(false);
      bump();
    })
    .on(RoomEvent.TrackUnsubscribed, (track) => {
      track.detach().forEach((el) => el.remove());
      bump();
    })
    .on(RoomEvent.ParticipantConnected, () => {
      if (!quiet("other")) sounds.join();
      if (vget().friendsOnly) applyListeners();
      bump();
    })
    .on(RoomEvent.ParticipantDisconnected, (p) => {
      if (!quiet("other")) sounds.leave();
      audioBox.querySelectorAll(`audio[data-uid="${p.identity}"]`).forEach((e) => e.remove());
      bump();
    })
    // the server's word on who's talking (a little late) is only used when we can't listen here
    .on(RoomEvent.ActiveSpeakersChanged, (speakers: Participant[]) => !localSpeaking && vset({ speaking: speakers.map((s) => s.identity) }))
    .on(RoomEvent.TrackMuted, bump)
    .on(RoomEvent.TrackUnmuted, bump)
    .on(RoomEvent.LocalTrackPublished, () => {
      if (vget().friendsOnly) applyListeners();
      bump();
    })
    .on(RoomEvent.LocalTrackUnpublished, (pub) => {
      if (vget().friendsOnly) applyListeners();
      if (pub.source === Track.Source.ScreenShare) {
        vset({ screen: false });
        syncServerState();
      }
      bump();
    })
    .on(RoomEvent.ConnectionStateChanged, (st) => {
      if (st === ConnectionState.Reconnecting) vset({ status: "reconnecting" });
      else if (st === ConnectionState.Connected) vset({ status: "connected" });
    })
    .on(RoomEvent.Disconnected, (reason?: DisconnectReason) => {
      if (room !== r) return;
      room = null;
      audioBox.innerHTML = "";
      bump();
      // dropped by the network or a server restart: rejoin by ourselves
      if (wanted === channelId && reason !== DisconnectReason.CLIENT_INITIATED && reason !== DisconnectReason.DUPLICATE_IDENTITY && reason !== DisconnectReason.PARTICIPANT_REMOVED) {
        console.warn("voice dropped, rejoining", reason);
        scheduleRejoin(channelId, reason === DisconnectReason.SERVER_SHUTDOWN);
        return;
      }
      wanted = null;
      const why = reason === DisconnectReason.DUPLICATE_IDENTITY ? "You joined voice from another device." : reason === DisconnectReason.PARTICIPANT_REMOVED ? offWhy(channelId) ?? "You were removed from the voice room." : null;
      stopSpeaking();
      localSpeaking = false;
      vset({ channelId: null, status: "idle", camera: false, screen: false, speaking: [], error: why });
    })
    .on(RoomEvent.MediaDevicesChanged, () => {
      refreshDevices().then(recoverMic);
    })
    .on(RoomEvent.MediaDevicesError, (e: Error) => vset({ error: "Microphone/camera error: " + e.message }))
    // browsers can refuse to play sound until the page is clicked
    .on(RoomEvent.AudioPlaybackStatusChanged, () => vset({ audioBlocked: !r.canPlaybackAudio }));

  // Android app: open the mic before anyone's voice starts playing, so voices play as call
  // sound and not media sound (callaudio.ts)
  if (info.can_speak) await holdCallAudio("voice", audioCapture());
  if (room !== r) return;
  vset({ step: "Connecting to the voice server" });
  try {
    await r.connect(info.url, info.token, { autoSubscribe: true });
    localSpeaking = startSpeaking(r, (ids) => vset({ speaking: ids }));
  } catch (e: any) {
    if (room === r) room = null;
    if (rejoining) return scheduleRejoin(channelId);
    wanted = null;
    releaseCallAudio("voice");
    vset({ channelId: null, status: "idle", error: "Couldn't connect to voice: " + (e?.message || e) });
    api("/api/voice/leave", { method: "POST" }).catch(() => {});
    return;
  }
  if (room !== r) return;
  rejoinStarted = 0;
  rejoinBackoff.opened();
  vset({ status: "connected", canSpeak: info.can_speak, held: !!info.held, canVideo: info.can_video, audioBlocked: !r.canPlaybackAudio });
  if (!r.canPlaybackAudio) r.startAudio().then(() => vset({ audioBlocked: !r.canPlaybackAudio })).catch(() => {});
  if (!rejoining) sounds.join();
  if (info.can_speak) {
    try {
      startPtt();
      await setMic(r, !vget().muted && !vget().deafened);
    } catch (e: any) {
      micError(e);
    }
  }
  syncServerState();
  bump();
}

// A plain browser tab being closed (not hidden or switched away from: that keeps the call) hangs
// up right away, instead of everyone seeing you "in" the call until the voice server notices.
// The desktop and Android apps keep their own calls going, so this is only for browsers.
if (typeof window !== "undefined" && !window.llambleNative && !isAndroidApp) {
  window.addEventListener("pagehide", (e) => {
    if ((e as PageTransitionEvent).persisted || !room) return;
    const r = room;
    api("/api/voice/leave", { method: "POST", keepalive: true }).catch(() => {});
    r.disconnect().catch(() => {});
  });
}

export async function leaveVoice(notify = true) {
  voiceHooks.leave?.();
  // "Leave voice" leaves whatever you're in (lobby voice too); moving rooms (notify off) doesn't
  if (notify) gameVoiceHooks.drop?.();
  wanted = null;
  // the phone stops capturing its screen too
  if (appSound) {
    appSound.stop();
    appSound = null;
  }
  if (phoneCap) {
    phoneCap.stop();
    phoneCap = null;
  }
  clearTimeout(rejoinTimer);
  rejoinStarted = 0;
  rejoinBackoff.reset();
  const r = room;
  room = null;
  capturedFacing = null;
  audioBox.innerHTML = "";
  stopSpeaking();
  localSpeaking = false;
  releaseCallAudio("voice");
  vset({ channelId: null, status: "idle", camera: false, screen: false, speaking: [], held: false, peopleMuted: false, screensMuted: false });
  stopPtt();
  if (r) {
    await r.disconnect();
    sounds.leave();
  }
  if (notify) api("/api/voice/leave", { method: "POST" }).catch(() => {});
  bump();
}

export async function toggleMute() {
  const s = vget();
  let muted = !s.muted;
  let deafened = s.deafened;
  if (!muted && deafened) deafened = false; // unmuting also undeafens
  vset({ muted, deafened });
  localStorage.setItem("llamble.muted", muted ? "1" : "0");
  localStorage.setItem("llamble.deafened", deafened ? "1" : "0");
  applyDeafen();
  muted ? sounds.mute() : sounds.unmute();
  if (room && s.canSpeak) await setMic(room, !muted).then(() => !muted && vset({ error: null })).catch(micError);
  if (room) syncServerState();
  bump();
}

export async function toggleDeafen() {
  const s = vget();
  const deafened = !s.deafened;
  vset({ deafened });
  localStorage.setItem("llamble.deafened", deafened ? "1" : "0");
  applyDeafen();
  deafened ? sounds.mute() : sounds.unmute();
  if (room && s.canSpeak) await setMic(room, !deafened && !s.muted).catch(micError);
  if (room) syncServerState();
  bump();
}

/** Phones: front ("user") or back ("environment") camera. */
export let cameraFacing: "user" | "environment" = "user";
const isPhone = isAndroidApp || /Android|iPhone|iPad/.test(navigator.userAgent);

/** The facing the camera track we have was captured with (null: none yet). Turning the camera
 *  off only mutes it, and turning it on again re-opens the SAME camera, so a different facing
 *  needs a fresh track. */
let capturedFacing: "user" | "environment" | null = null;

/** Switch between the front and back camera (phones). Turning the camera off and on again used
 *  to re-open the camera it already had (the old track's settings win when it un-mutes), so the
 *  picture jumped and came back the same: now the old camera track is dropped and a new one is
 *  opened facing the other way. */
export async function flipCamera() {
  cameraFacing = cameraFacing === "user" ? "environment" : "user";
  if (room && vget().camera) {
    await dropCameraTrack();
    vset({ camera: false });
    await toggleCamera();
  } else bump();
}

/** Stop and unpublish the camera track (not just mute it). */
async function dropCameraTrack() {
  const t = room?.localParticipant.getTrackPublication(Track.Source.Camera)?.track;
  if (room && t) await room.localParticipant.unpublishTrack(t, true).catch(() => {});
  capturedFacing = null;
}

/** Phones name their cameras ("camera2 1, facing back"): pick by name when we can, since some
 *  phones ignore the facing we ask for. Names show only once the camera has been allowed. */
async function cameraFor(facing: "user" | "environment"): Promise<string | undefined> {
  try {
    const cams = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "videoinput" && d.label);
    const want = facing === "user" ? /front|user|selfie/i : /back|rear|environment|world/i;
    return cams.find((d) => want.test(d.label))?.deviceId;
  } catch {
    return undefined;
  }
}

async function cameraOptions() {
  if (!isPhone || prefs.get("videoInput")) return { deviceId: prefs.get("videoInput") || undefined, resolution: cameraResolution() };
  const id = await cameraFor(cameraFacing);
  return id ? { deviceId: { exact: id }, resolution: cameraResolution() } : { facingMode: cameraFacing, resolution: cameraResolution() };
}

/** Turn the camera off and on again (it stops when Android puts the app in the background). */
export async function restartCamera() {
  if (!room || !vget().camera) return;
  await toggleCamera();
  await toggleCamera();
}

export async function toggleCamera() {
  if (!room) return;
  const on = !vget().camera;
  try {
    // flipped while the camera was off: the muted track is the old camera
    if (on && isPhone && capturedFacing && capturedFacing !== cameraFacing) await dropCameraTrack();
    const codec = on ? await pickCodec("camera") : "vp8";
    const publish = { videoSimulcastLayers: cameraLayers(), videoCodec: codec, backupCodec: needsBackup(codec) };
    const opts = await cameraOptions();
    try {
      await room.localParticipant.setCameraEnabled(on, opts, publish);
    } catch (e) {
      // the camera picked by name went away: ask for the facing instead
      if (!on || !("deviceId" in opts) || typeof opts.deviceId !== "object") throw e;
      await room.localParticipant.setCameraEnabled(on, { facingMode: cameraFacing, resolution: cameraResolution() }, publish);
    }
    if (on && !capturedFacing) capturedFacing = cameraFacing;
    vset({ camera: on });
    if (on) {
      syncCameraFx();
      watchEncoder("camera", codec);
    } else useEncoder.setState({ camera: undefined });
  } catch (e: any) {
    vset({ error: "Camera unavailable: " + e.message });
  }
  syncServerState();
  bump();
}

export type ShareQuality = "720p30" | "1080p30" | "1080p60" | "1440p30" | "1440p60" | "2160p30" | "2160p60" | "native";

export const SHARE_ORDER: ShareQuality[] = ["720p30", "1080p30", "1080p60", "1440p30", "1440p60", "2160p30", "2160p60", "native"];
export const SHARE_LABELS: Record<ShareQuality, string> = {
  "720p30": "720p · 30 fps",
  "1080p30": "1080p · 30 fps (text & code)",
  "1080p60": "1080p · 60 fps (games & video)",
  "1440p30": "1440p · 30 fps",
  "1440p60": "1440p · 60 fps",
  "2160p30": "4K · 30 fps",
  "2160p60": "4K · 60 fps",
  native: "Match my screen (up to 4K · 60 fps)",
};
const CAMERA_ORDER = ["360p", "720p", "1080p", "2160p"];

/** Is this screen-share quality within the server's limit? */
/** Your default from Settings → Voice & Video, lowered to the server's limit if needed. */
export function defaultShareQuality(): ShareQuality {
  const saved = (localStorage.getItem("llamble.shareQuality") as ShareQuality) || "1080p30";
  if (SHARE_ORDER.includes(saved) && shareAllowed(saved)) return saved;
  const ok = SHARE_ORDER.filter((q) => q !== "native" && shareAllowed(q));
  return ok[ok.length - 1] || "720p30";
}

export function setDefaultShareQuality(q: ShareQuality) {
  localStorage.setItem("llamble.shareQuality", q);
}

export function shareAllowed(q: ShareQuality): boolean {
  const max = (useStore.getState().config.media?.max_share || "native") as ShareQuality;
  return SHARE_ORDER.indexOf(q) <= SHARE_ORDER.indexOf(max);
}

export function cameraAllowed(q: string): boolean {
  const max = useStore.getState().config.media?.max_camera || "2160p";
  return CAMERA_ORDER.indexOf(q) <= CAMERA_ORDER.indexOf(max);
}

/** The camera resolution to use: your choice, capped by the server. */
function cameraResolution() {
  let q = prefs.get("cameraQuality", "720p");
  while (!cameraAllowed(q) && CAMERA_ORDER.indexOf(q) > 0) q = CAMERA_ORDER[CAMERA_ORDER.indexOf(q) - 1];
  return (q === "2160p" ? VideoPresets.h2160 : q === "1080p" ? VideoPresets.h1080 : q === "360p" ? VideoPresets.h360 : VideoPresets.h720).resolution;
}

/** Smaller copies sent alongside a big camera picture, so people on slow links still get video. */
function cameraLayers() {
  const h = cameraResolution().height;
  return h >= 2160 ? [VideoPresets.h360, VideoPresets.h1080] : h >= 1080 ? [VideoPresets.h360, VideoPresets.h720] : [VideoPresets.h180, VideoPresets.h360];
}

/** Resolution, frame rate and bitrate for a screen-share choice. */
function sharePreset(q: ShareQuality): { width: number; height: number; fps: number; bitrate: number } {
  if (q === "native") {
    const dpr = window.devicePixelRatio || 1;
    let w = Math.round(screen.width * dpr);
    let h = Math.round(screen.height * dpr);
    const k = Math.min(1, 3840 / w, 2160 / h);
    w = Math.round(w * k);
    h = Math.round(h * k);
    // about 0.04 bits per pixel per frame: 4K60 ~ 20 Mbps, 1440p60 ~ 9 Mbps, 1080p60 ~ 5 Mbps
    return { width: w, height: h, fps: 60, bitrate: Math.round(Math.max(3_000_000, Math.min(22_000_000, w * h * 60 * 0.04))) };
  }
  const [res, fps] = q.split("p").map(Number) as [number, number];
  const dims: Record<number, [number, number]> = { 720: [1280, 720], 1080: [1920, 1080], 1440: [2560, 1440], 2160: [3840, 2160] };
  const [width, height] = dims[res];
  const rate: Record<string, number> = { "720p30": 2_000_000, "1080p30": 3_000_000, "1080p60": 6_000_000, "1440p30": 8_000_000, "1440p60": 12_000_000, "2160p30": 14_000_000, "2160p60": 20_000_000 };
  return { width, height, fps, bitrate: rate[q] };
}

/** What sound a screen share carries: none, just the shared app (or the game), or everything on the PC. */
export type ShareSound = "off" | "app" | "all";

export async function startScreenShare(sourceId: string, sound: boolean | ShareSound, quality: ShareQuality) {
  const mode: ShareSound = sound === true ? "app" : sound === false ? "off" : sound;
  const audio = mode !== "off";
  if (!room) return;
  while (!shareAllowed(quality) && SHARE_ORDER.indexOf(quality) > 0) quality = SHARE_ORDER[SHARE_ORDER.indexOf(quality) - 1];
  if (isAndroidApp) return startPhoneShare(quality);
  // Windows: take just the shared program's sound (or the game's) instead of the whole PC's
  const app = audio ? await startAppAudio(sourceId, mode === "all" ? "all" : "app") : null;
  // a window that shows another window on top of itself (Godot's running game): share the
  // screen it's on, cropped to it (the sound still comes from the window's program)
  const areaScreen = await areaFor(sourceId);
  await window.llambleNative?.setScreenSource({ id: areaScreen ?? sourceId, audio: audio && !app });
  const p = sharePreset(quality);
  // a game: keep the frame rate steady (let sharpness give way first), tell the encoder it's
  // motion, and give it more room; documents and desktops keep sharp text instead
  const key = (id?: string) => (id || "").split(":").slice(0, 2).join(":");
  const isGame = useGames.getState().list.some((g) => g.sourceId && key(g.sourceId) === key(sourceId));
  if (isGame) p.bitrate = Math.round(p.bitrate * 1.4);
  // People with smaller screens or slower connections get a lighter copy: VP9 sends
  // layers inside one stream; H.264 (Chromebooks) sends separate smaller copies.
  const codec = await pickCodec("screen");
  const layers =
    p.height > 1080
      ? [new VideoPreset(1280, 720, 1_500_000, 15), new VideoPreset(1920, 1080, 4_000_000, Math.min(30, p.fps))]
      : [new VideoPreset(1280, 720, 1_200_000, 15)];
  screenOpts = { screenShareEncoding: { maxBitrate: p.bitrate, maxFramerate: p.fps }, screenShareSimulcastLayers: layers };
  try {
    await room.localParticipant.setScreenShareEnabled(
      true,
      {
        // game/app sound: stereo and untouched. Voice processing (echo cancelling, noise
        // suppression, auto volume) is for microphones only: on game sound it pushes the game
        // down whenever someone talks.
        // restrictOwnAudio leaves Llamble's own playback (the call's voices) out of the capture,
        // so sharing can never echo people back at themselves.
        audio: audio && !app
          ? ({ echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2, restrictOwnAudio: true } as any)
          : false,
        resolution: { width: p.width, height: p.height, frameRate: p.fps },
        contentHint: isGame || p.fps >= 60 ? "motion" : "detail",
        selfBrowserSurface: "exclude",
        systemAudio: audio && !app ? "include" : "exclude",
      },
      // AV1/H.264 on the graphics card when it can, else VP9 (see encoder.ts)
      // shared sound goes out as stereo Opus at music quality, without the voice-call
      // tricks (DTX cuts "silence", RED doubles packets) that suit speech, not game audio
      { ...screenOpts, videoCodec: codec, backupCodec: needsBackup(codec), forceStereo: true, dtx: false, red: false, audioPreset: { maxBitrate: shareAudioBitrate() }, degradationPreference: isGame || p.fps >= 60 ? "maintain-framerate" : "maintain-resolution" },
    );
    if (app && room) {
      await room.localParticipant.publishTrack(new LocalAudioTrack(app.track, undefined, false), {
        source: Track.Source.ScreenShareAudio,
        forceStereo: true,
        dtx: false,
        red: false,
        audioPreset: { maxBitrate: shareAudioBitrate() },
      });
      appSound = app;
    } else app?.stop();
    if (areaScreen) {
      const vt = room.localParticipant.getTrackPublication(Track.Source.ScreenShare)?.track as LocalVideoTrack | undefined;
      if (vt) await cropToWindow(vt).catch((e) => console.warn("[llamble] couldn't crop to the window", e));
    }
    watchEncoder("screen", codec);
    vset({ screen: true, pickerOpen: false, shareSound: app?.what ?? (audio ? "pc" : null) });
    const t = room.localParticipant.getTrackPublication(Track.Source.ScreenShare)?.track?.mediaStreamTrack;
    if (t) watchForBlack(t);
  } catch (e: any) {
    app?.stop();
    vset({ error: "Screen share failed: " + e.message, pickerOpen: false });
  }
  syncServerState();
  bump();
}

/** The shared program's sound, fed from llamble-helper.exe through the page's audio engine. */
let appSound: NativeSound | null = null;
async function startAppAudio(sourceId: string, mode: "app" | "all"): Promise<NativeSound | null> {
  appSound?.stop();
  appSound = null;
  return startNativeSound("share", sourceId, mode);
}

let screenOpts: Record<string, unknown> = {};


/**
 * A few seconds after publishing, look at what's really encoding the video. If an
 * automatically chosen hardware codec ended up on the CPU, send the same video again
 * with the next codec (viewers see a short blip, nothing to click).
 */
async function watchEncoder(kind: VideoKind, codec: VideoCodec) {
  const r = room;
  const source = kind === "camera" ? Track.Source.Camera : Track.Source.ScreenShare;
  const track = r?.localParticipant.getTrackPublication(source)?.track as LocalVideoTrack | undefined;
  if (!r || !track) return;
  const next = await verifyEncoder(kind, track, codec);
  if (!next || room !== r || r.localParticipant.getTrackPublication(source)?.track !== track) return;
  console.info(`[llamble] ${codec} was encoding on the CPU; switching ${kind} to ${next}`);
  try {
    await r.localParticipant.unpublishTrack(track, false);
    await r.localParticipant.publishTrack(track, {
      source,
      ...(kind === "camera" ? { videoSimulcastLayers: cameraLayers() } : screenOpts),
      videoCodec: next,
      backupCodec: needsBackup(next),
    });
    watchEncoder(kind, next);
  } catch (e) {
    console.warn("codec switch failed", e);
  }
}

function isChromeOS(): boolean {
  return /\bCrOS\b/.test(navigator.userAgent);
}

/** A shared screen that only ever sends black (Android apps on ChromeOS, protected video). */
function watchForBlack(track: MediaStreamTrack) {
  const v = document.createElement("video");
  v.muted = true;
  v.srcObject = new MediaStream([track]);
  v.play().catch(() => {});
  const c = document.createElement("canvas");
  c.width = 32;
  c.height = 18;
  const g = c.getContext("2d", { willReadFrequently: true });
  let black = 0;
  const t = setInterval(() => {
    if (track.readyState !== "live" || !g) return clearInterval(t);
    if (v.readyState < 2) return;
    g.drawImage(v, 0, 0, 32, 18);
    const d = g.getImageData(0, 0, 32, 18).data;
    let sum = 0;
    for (let i = 0; i < d.length; i += 4) sum += d[i] + d[i + 1] + d[i + 2];
    black = sum / (d.length / 4) < 6 ? black + 1 : 0;
    if (black === 4) {
      vset({
        error: isChromeOS()
          ? "Your shared screen is coming through black. ChromeOS usually can't capture Android apps (like Roblox from the Play Store), even with Entire screen. Chrome tabs and windows share fine. To share Roblox, play it on a PC with the Windows app."
          : "Your shared screen is coming through black. Some apps and protected videos block screen capture. Try sharing a different window, or your whole screen.",
      });
      clearInterval(t);
    }
  }, 1000);
  setTimeout(() => clearInterval(t), 20000);
}

// ---- Android app: the phone's screen (see phonescreen.ts)
let phoneCap: PhoneCapture | null = null;

async function startPhoneShare(quality: ShareQuality) {
  const r = room;
  if (!r || phoneCap) return;
  // phones send at most 1080p, 30 frames a second
  const p = sharePreset(quality === "native" || SHARE_ORDER.indexOf(quality) > SHARE_ORDER.indexOf("1080p30") ? "1080p30" : quality);
  const fps = Math.min(p.fps, 30);
  vset({ error: null });
  let cap: PhoneCapture;
  try {
    cap = await startPhoneCapture({ width: p.width, height: p.height, fps, bitrate: Math.min(p.bitrate * 2, 8_000_000), audio: true });
  } catch (e: any) {
    if (!/wasn't started|cancel/i.test(e.message)) vset({ error: "Screen share failed: " + e.message });
    return;
  }
  if (room !== r) return cap.stop();
  phoneCap = cap;
  cap.video.contentHint = "motion";
  const codec = await pickCodec("screen");
  screenOpts = { screenShareEncoding: { maxBitrate: p.bitrate, maxFramerate: fps }, screenShareSimulcastLayers: [new VideoPreset(1280, 720, 1_200_000, 15)] };
  try {
    await r.localParticipant.publishTrack(new LocalVideoTrack(cap.video, undefined, false), { source: Track.Source.ScreenShare, ...screenOpts, videoCodec: codec, backupCodec: needsBackup(codec) });
    if (cap.audio)
      await r.localParticipant.publishTrack(new LocalAudioTrack(cap.audio, undefined, false), {
        source: Track.Source.ScreenShareAudio,
        forceStereo: true,
        dtx: false,
        red: false,
        audioPreset: { maxBitrate: shareAudioBitrate() },
      });
    watchEncoder("screen", codec);
    vset({ screen: true, pickerOpen: false });
  } catch (e: any) {
    vset({ error: "Screen share failed: " + e.message });
    await stopScreenShare();
    return;
  }
  syncServerState();
  bump();
}
// ended from Android's side (its own "stop sharing" control)
window.addEventListener("llamble-phone-share-ended", () => {
  if (phoneCap) stopScreenShare();
});

export async function stopScreenShare() {
  if (!room) return;
  if (phoneCap) {
    const cap = phoneCap;
    phoneCap = null;
    for (const src of [Track.Source.ScreenShare, Track.Source.ScreenShareAudio]) {
      const t = room.localParticipant.getTrackPublication(src)?.track;
      if (t) await room.localParticipant.unpublishTrack(t, true).catch(() => {});
    }
    cap.stop();
  }
  if (appSound) {
    const t = room.localParticipant.getTrackPublication(Track.Source.ScreenShareAudio)?.track;
    if (t) await room.localParticipant.unpublishTrack(t, true).catch(() => {});
    appSound.stop();
    appSound = null;
  }
  await room.localParticipant.setScreenShareEnabled(false).catch(() => {});
  stopArea();
  vset({ screen: false, shareSound: null });
  useEncoder.setState({ screen: undefined });
  syncServerState();
  bump();
}

export async function applyDevicePrefs() {
  if (!room) return;
  const ai = prefs.get("audioInput");
  const ao = prefs.get("audioOutput");
  const vi = prefs.get("videoInput");
  if (ai) await room.switchActiveDevice("audioinput", ai).catch(() => {});
  if (vi) await room.switchActiveDevice("videoinput", vi).catch(() => {});
  if (ao) {
    await room.switchActiveDevice("audiooutput", ao).catch(() => {});
    audioBox.querySelectorAll("audio").forEach((a: any) => a.setSinkId?.(ao).catch(() => {}));
  }
}

/** Phones and tablets (Android Chrome, iOS) can't share their screen from a browser. */
export function canShareScreen(): boolean {
  return !!window.llambleNative || canPhoneShare() || typeof navigator.mediaDevices?.getDisplayMedia === "function";
}

export function localParticipant(): LocalParticipant | null {
  return room?.localParticipant ?? null;
}

export function participants(): Participant[] {
  if (!room) return [];
  return [room.localParticipant as LocalParticipant, ...Array.from(room.remoteParticipants.values())];
}

export function connectionQuality(): string {
  return room?.localParticipant.connectionQuality ?? "unknown";
}

/** Bring the microphone back if its device went away (unplugged headset, Windows switching the default, driver reset). */
let micFails = 0;
async function recoverMic() {
  const r = room;
  const s = vget();
  // only while the call itself is up: after the app was in the background (Android back
  // button, screen off) the call reconnects first, and the mic can't go out until it has
  if (!r || s.status !== "connected" || r.state !== ConnectionState.Connected || !s.canSpeak || s.muted || s.deafened || hushed) return;
  const pub = r.localParticipant.getTrackPublication(Track.Source.Microphone);
  const live = pub?.track?.mediaStreamTrack?.readyState === "live";
  if (live) return (micFails = 0);
  try {
    const pub = r.localParticipant.getTrackPublication(Track.Source.Microphone);
    if (pub?.track) await r.localParticipant.unpublishTrack(pub.track, true);
    await setMic(r, true);
    micFails = 0;
    if (/microphone/i.test(vget().error || "")) vset({ error: null });
    console.warn("microphone restarted");
  } catch (e: any) {
    // tried again every few seconds; only say so if it keeps failing (about 20 s)
    micFails++;
    console.warn("microphone restart failed", e);
    if (micFails >= 4) micError(e);
  }
}
// cheap watchdog: a mic track can end without any device event
window.setInterval(recoverMic, 5000);

// After the chat connection comes back (or the server restarted), make sure the server
// still lists us in the call we're in, so others don't see us drop out.
// Watch Party: the server gave a held guest their mic back
onEvent((t, d) => {
  if (t !== "WATCH_TALK" || d.channel_id !== vget().channelId) return;
  vset({ held: false, canSpeak: !!d.can_speak, ...(d.stage ? { canVideo: !!d.can_video } : {}) });
  // a show: sent back to the audience (or muted): what you were sending stops
  if (d.stage && !d.can_speak && room) setMic(room, false).catch(() => {});
  if (d.stage && !d.can_video) {
    if (vget().camera) toggleCamera().catch(() => {});
    if (vget().screen) stopScreenShare().catch(() => {});
  }
  syncServerState();
  // the voice server needs a moment to apply the new permission before the mic can go out
  const r = room;
  if (r && d.can_speak && !vget().muted && !vget().deafened) setTimeout(() => room === r && setMic(r, true).catch(() => {}), 600);
});

onEvent((t, d) => {
  if (t !== "READY" || !room || !wanted || vget().status !== "connected") return;
  const me = d?.user?.id;
  if (me && !(d.voice_states || []).some((v: any) => v.user_id === me && v.channel_id === wanted)) {
    api(`/api/channels/${wanted}/voice`, { method: "POST" })
      .then(() => syncServerState())
      .catch(() => {});
  }
});

/** Explain why the microphone didn't start, in words people can act on. */
function micError(e: any) {
  const name = e?.name || "";
  const msg =
    name === "NotAllowedError" || /permission/i.test(e?.message || "")
      ? "Your browser blocked the microphone. Click the lock/settings icon next to the address, allow Microphone, then mute and unmute."
      : name === "NotFoundError"
        ? "No microphone found. Plug one in or pick one in Settings → Voice & Video."
        : name === "NotReadableError"
          ? "The microphone is busy or failed to start (another app may be using it)."
          : "Microphone unavailable: " + (e?.message || e);
  vset({ error: msg });
}

/** Turn call audio on after the browser blocked it (must run from a click). */
export async function enableAudio() {
  if (!room) return;
  try {
    await room.startAudio();
  } catch {}
  vset({ audioBlocked: !room.canPlaybackAudio });
}

/** The voice you're in was turned off for the whole instance: the words for it (null: it's on). */
function offWhy(cid: string): string | null {
  const kind = useStore.getState().channels[cid]?.kind;
  const off =
    kind === "voice" ? !featureOn("voice_rooms") && "Voice rooms were" :
    kind === "stage" ? !featureOn("shows") && "Shows were" :
    kind === "watch" ? useStore.getState().config.watch?.on === false && "Watch Parties were" :
    kind === "party" ? (!featureOn("parties") ? "Parties were" : !featureOn("calls") && "Calls were") :
    kind === "dm" ? (!featureOn("dms") ? "DMs were" : !featureOn("calls") && "Calls were") : false;
  return off ? `${off} turned off on this instance.` : null;
}

// Turned off for the whole instance: leave the voice you're in (and say why), or stop sending
// your camera or screen. The server does the same to apps that don't.
useStore.subscribe((s, was) => {
  if (s.config === was.config) return;
  const why = vget().channelId ? offWhy(vget().channelId!) : null;
  if (why) return void leaveVoice().then(() => vset({ error: why }));
  if (!featureOn("cameras", s) && vget().camera) toggleCamera();
  if (!featureOn("screens", s) && vget().screen && s.channels[vget().channelId || ""]?.kind !== "watch") stopScreenShare();
});

// After the gateway reconnects (server restart/update), make sure the server still
// lists us in our voice channel; if it forgot, announce ourselves again so everyone
// sees us in the channel list.
onEvent((t, d) => {
  if (t !== "READY") return;
  const s = vget();
  if (!room || s.status !== "connected" || !s.channelId) return;
  const meId = d?.user?.id;
  const listed = (d?.voice_states || []).some((v: any) => v.user_id === meId && v.channel_id === s.channelId);
  if (!listed) {
    api(`/api/channels/${s.channelId}/voice`, { method: "POST" })
      .then(() => syncServerState())
      .catch(() => {});
  }
});

// ---------------------------------------------------------------- camera effects
// Effects run only while one is picked; switching everything off drops the processor.
let fxBusy = false;
async function syncCameraFx() {
  if (fxBusy || !room) return;
  const track = room.localParticipant.getTrackPublication(Track.Source.Camera)?.track as LocalVideoTrack | undefined;
  if (!track) return;
  fxBusy = true;
  try {
    const fx = await import("./camerafx");
    const want = fx.fxActive();
    const has = track.getProcessor()?.name === "llamble-camerafx";
    if (want && !has) await track.setProcessor(new fx.CameraFxProcessor());
    else if (!want && has) await track.stopProcessor();
  } catch (e: any) {
    vset({ error: "Camera effects failed to start: " + (e?.message || e) });
  } finally {
    fxBusy = false;
  }
}
import("./camerafx").then((fx) => fx.useFx.subscribe(() => syncCameraFx()));

// ---------------------------------------------------------------- choosing what to watch
// Screen shares aren't downloaded until you click "Watch"; cameras show
// unless you hide them. Your choices last for the call (per person and per kind).

/** your choice per person+kind for this call: true = watch, false = hide */
export const useWatch = create<Record<string, boolean>>(() => ({}));
const wkey = (identity: string, kind: "screen" | "camera") => identity + "|" + kind;
const kindOf = (src: Track.Source) => (src === Track.Source.ScreenShare || src === Track.Source.ScreenShareAudio ? "screen" : src === Track.Source.Camera ? "camera" : null);

/** Something outside the call view needs this person's video (a recording, a pop-out). */
const needed = new Set<string>();
export function needVideo(identity: string, kind: "screen" | "camera", on: boolean) {
  const k = wkey(identity, kind);
  if (on) needed.add(k);
  else needed.delete(k);
  applyWatch(identity, kind);
}

export function watching(identity: string, kind: "screen" | "camera"): boolean {
  const k = wkey(identity, kind);
  const choice = useWatch.getState()[k];
  if (choice !== undefined) return choice;
  return kind === "camera" ? prefs.bool("autoWatchCameras", true) : prefs.bool("autoWatchStreams", false);
}

function wantTrack(identity: string, src: Track.Source): boolean {
  const kind = kindOf(src);
  if (!kind) return true; // microphones: always
  return watching(identity, kind) || needed.has(wkey(identity, kind));
}

function applyWatch(identity: string, kind: "screen" | "camera") {
  const p = room?.remoteParticipants.get(identity);
  if (!p) return;
  const sources = kind === "screen" ? [Track.Source.ScreenShare, Track.Source.ScreenShareAudio] : [Track.Source.Camera];
  for (const src of sources) {
    const pub = p.getTrackPublication(src) as RemoteTrackPublication | undefined;
    if (pub) pub.setSubscribed(wantTrack(identity, src));
  }
  bump();
}

/** Watch / stop watching someone's screen share or camera. */
export function setWatching(identity: string, kind: "screen" | "camera", on: boolean) {
  useWatch.setState({ [wkey(identity, kind)]: on });
  applyWatch(identity, kind);
}

// a new call starts with the defaults again
useVoice.subscribe((v, prev) => {
  if (v.channelId !== prev.channelId) useWatch.setState({}, true);
});

/** Call sound must not stall when a phone's screen goes off or the app goes to the background:
 *  resume paused players and a suspended mic chain (the Android app also nudges this). */
export function wakeAudio() {
  if (!room) return;
  // everyone's voice must be playing: re-attach a voice whose player went missing, and ask
  // for one that isn't coming in (a call answered while something else held the phone's sound
  // could leave you hearing nobody while they heard you)
  room.remoteParticipants.forEach((p) => {
    for (const src of [Track.Source.Microphone, Track.Source.ScreenShareAudio]) {
      const pub = p.getTrackPublication(src) as RemoteTrackPublication | undefined;
      if (!pub) continue;
      if (src === Track.Source.Microphone && !pub.isSubscribed) pub.setSubscribed(true);
      const t = pub.track as RemoteTrack | undefined;
      if (t && t.kind === Track.Kind.Audio && t.attachedElements.length === 0) attachAudio(t, p);
    }
  });
  audioBox.querySelectorAll("audio").forEach((a) => {
    if (a.paused) a.play().catch(() => {});
  });
  if (!room.canPlaybackAudio) room.startAudio().then(() => vset({ audioBlocked: !room?.canPlaybackAudio })).catch(() => {});
  import("./micfx").then((m) => m.wakeMicContext()).catch(() => {});
}
if (isAndroidApp) {
  onAndroid((m) => {
    if (m.event === "audio-wake") wakeAudio();
    if (m.event === "resume" || m.event === "audio-wake") window.dispatchEvent(new Event("llamble-video-kick"));
    // Android stops the camera while the app is in the background: start it again on return
    if (m.event === "resume" && vget().camera) restartCamera();
  });
}
setInterval(() => {
  if (!room) return;
  wakeAudio();
  callHealth();
}, 3000);

// A call where someone's voice still isn't coming through after a few seconds of the fixes
// above gets reconnected by itself (quietly, at most every 30 s): before, the way out was
// hanging up and calling again.
let badSince = 0;
let lastFix = 0;
function callHealth() {
  const r = room;
  const s = vget();
  if (!r || s.status !== "connected" || !s.channelId) return (badSince = 0);
  let bad = false;
  r.remoteParticipants.forEach((p) => {
    const pub = p.getTrackPublication(Track.Source.Microphone) as RemoteTrackPublication | undefined;
    if (pub && !pub.isMuted && (!pub.track || pub.track.attachedElements.length === 0)) bad = true;
  });
  if (!bad) return (badSince = 0);
  const now = Date.now();
  if (!badSince) badSince = now;
  if (now - badSince < 8000 || now - lastFix < 30_000) return;
  badSince = 0;
  lastFix = now;
  console.warn("someone's voice isn't coming through: reconnecting the call");
  const cid = s.channelId;
  room = null;
  audioBox.innerHTML = "";
  r.disconnect().catch(() => {});
  wanted = cid;
  connect(cid, true);
}
document.addEventListener("visibilitychange", () => room && wakeAudio());

// The mic stopping on its own: Safari (iPhone) turns it off when the page goes to the
// background, the screen locks or another app takes the sound, and it stays off. When the page
// is back (or every few seconds in a call) a mic that should be on but whose track ended or was
// cut is turned back on; if the browser wants a tap for that, a bar asks for one.
let fixingMic = false;
async function checkMic(byTap = false) {
  const r = room;
  const s = useVoice.getState();
  // muted, deafened or push-to-talk silence the mic on purpose: not "stopped"
  if (!r || s.status !== "connected" || s.muted || s.deafened || (s as any).ptt || !s.canSpeak || fixingMic) return;
  if (document.hidden && !byTap) return;
  const pub = r.localParticipant.getTrackPublication(Track.Source.Microphone);
  const t = pub?.track?.mediaStreamTrack;
  // `muted` here is the browser cutting the source (not our mute, which only disables it)
  // only a mic we had that stopped (never one that wasn't allowed: no asking again and again)
  const dead = !!pub && (!t || t.readyState === "ended" || t.muted);
  if (!dead) {
    if (s.micStopped) vset({ micStopped: false });
    return;
  }
  fixingMic = true;
  try {
    await setMic(r, false);
    await setMic(r, true);
    const t2 = r.localParticipant.getTrackPublication(Track.Source.Microphone)?.track?.mediaStreamTrack;
    vset({ micStopped: !t2 || t2.readyState === "ended" });
  } catch {
    vset({ micStopped: true });
  } finally {
    fixingMic = false;
  }
}
/** The bar's "Turn it back on" (a tap is what Safari wants). */
export const restartMic = () => checkMic(true);
document.addEventListener("visibilitychange", () => !document.hidden && setTimeout(() => checkMic(), 400));
window.addEventListener("focus", () => setTimeout(() => checkMic(), 400));
setInterval(() => checkMic(), 5000);
