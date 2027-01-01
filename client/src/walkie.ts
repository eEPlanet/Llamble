// Walkie: hold a button and talk, and it plays on the other person's phone (server: walkie.rs,
// which decides for each person whether it plays, rings or is only saved).
//
// This is the app's side: my settings and where the button works, the hold-to-talk recorder,
// and what comes in while the app is open. In the Android app the phone itself plays what comes
// in (Walkie.java), with the app open or closed, because only it knows about silent, Do Not
// Disturb, headphones and phone calls.
import { create } from "zustand";
import { api, media, upload } from "./api";
import { androidSend, isAndroidApp } from "./android";
import { useStore } from "./store";
import { toast } from "./ui";
import { sendVoice, startRecording, type Recording } from "./voicemsg";

export interface WalkieChoice {
  how: "loud" | "ring" | "block";
}
export interface WalkiePrefs {
  mode: "off" | "on";
  places: Record<string, WalkieChoice>;
  others: "ring" | "block";
  follow_phone: boolean;
  wait_call: boolean;
  headphones: boolean;
  volume: number;
  max_secs: number;
  in_a_row: number;
}
export interface KidWalkie {
  on: boolean;
  loud: "parents" | "family" | "approved" | "none";
  parents_through: boolean;
  can_turn_off: boolean;
}

interface WalkieState {
  prefs: WalkiePrefs | null;
  /** DM or party -> longest message there, in seconds (not there: no button) */
  reach: Record<string, number>;
  kid: KidWalkie | null;
  limit: string | null;
}
export const useWalkie = create<WalkieState>(() => ({ prefs: null, reach: {}, kid: null, limit: null }));

export const walkieOn = () => !!useStore.getState().config.walkie?.on;
const absorb = (d: any) => useWalkie.setState({ prefs: d.prefs, reach: d.off ? {} : d.reach, kid: d.kid ?? null, limit: d.limit ?? null });

let loading = 0;
/** My settings and which buttons work. A burst of changes asks once. */
export function loadWalkie() {
  if (!walkieOn()) return useWalkie.setState({ reach: {} });
  clearTimeout(loading);
  loading = window.setTimeout(() => api("/api/walkie").then(absorb).catch(() => {}), 150);
}

export async function saveWalkie(patch: Partial<WalkiePrefs>) {
  const before = useWalkie.getState().prefs;
  if (before) useWalkie.setState({ prefs: { ...before, ...patch } });
  try {
    absorb(await api("/api/walkie", { method: "PATCH", body: patch }));
  } catch (e: any) {
    useWalkie.setState({ prefs: before });
    toast(e.message, "error");
  }
}

// ---------------------------------------------------------------- talking

interface TalkState {
  /** the DM or party the talk screen is open for */
  channelId: string | null;
  phase: "idle" | "opening" | "talking" | "sending";
  /** slid away from the button: letting go throws it away */
  away: boolean;
  urgent: boolean;
  /** the last one sent from this screen */
  sentId: string | null;
  /** put aside: a bar at the top takes you back */
  minimized: boolean;
}
export const useTalk = create<TalkState>(() => ({ channelId: null, phase: "idle", away: false, urgent: false, sentId: null, minimized: false }));

let rec: Recording | null = null;
// each hold has a number: letting go before the microphone opened ends that hold, not the next
let hold = 0;
export const talkLevel = () => rec?.level() ?? 0;
export const talkMs = () => rec?.ms() ?? 0;
let limit = 0;

export function openTalk(channelId: string) {
  if (useTalk.getState().channelId !== channelId) useTalk.setState({ channelId, urgent: false, sentId: null, away: false });
  useTalk.setState({ minimized: false });
}
export function closeTalk() {
  letGo(true);
  useTalk.setState({ channelId: null, urgent: false, sentId: null, away: false, phase: "idle", minimized: false });
}

/** Open the Walkie screen for a chat, as soon as the chats have loaded. */
export function openWalkieWhenReady(channelId: string) {
  let left = 60;
  const go = () => {
    if (useStore.getState().channels[channelId]) openTalk(channelId);
    else if (left--) setTimeout(go, 500);
  };
  go();
}

/** The button went down: the microphone opens now, and closes when it's let go. */
export async function press(channelId: string) {
  if (rec || useTalk.getState().phase !== "idle") return;
  openTalk(channelId);
  const mine = ++hold;
  stopWalkie(); // talking over someone: their voice would be in the recording
  useTalk.setState({ phase: "opening", away: false });
  try {
    const r = await startRecording(() => letGo(false));
    if (mine !== hold) return r.cancel(); // let go while it was opening
    rec = r;
    useTalk.setState({ phase: "talking" });
    navigator.vibrate?.(30);
    tone([740, 988]); // "you can talk now"
    const secs = useWalkie.getState().reach[channelId] || 30;
    limit = window.setTimeout(() => letGo(false), secs * 1000);
  } catch {
    if (mine !== hold) return;
    useTalk.setState({ phase: "idle" });
    toast("Couldn't use the microphone", "error");
  }
}

export async function letGo(throwAway: boolean) {
  clearTimeout(limit);
  hold++;
  const r = rec;
  rec = null;
  const { channelId, urgent, phase } = useTalk.getState();
  if (!r) {
    if (phase === "opening") useTalk.setState({ phase: "idle", away: false });
    return;
  }
  if (throwAway || !channelId) {
    r.cancel();
    return useTalk.setState({ phase: "idle", away: false });
  }
  useTalk.setState({ phase: "sending", away: false });
  const out = await r.stop();
  if (!out) {
    toast("Hold the button while you talk");
    return useTalk.setState({ phase: "idle" });
  }
  const id = await sendWalkie(channelId, out.audio, out.ms, urgent);
  useTalk.setState({ phase: "idle", urgent: false, ...(id ? { sentId: id } : {}) });
}

async function sendWalkie(channelId: string, audio: Blob, ms: number, urgent: boolean): Promise<string | null> {
  let file: string;
  try {
    const ext = audio.type.includes("wav") ? "wav" : audio.type.includes("ogg") ? "ogg" : audio.type.includes("mp4") ? "m4a" : "webm";
    file = (await upload(audio, `Walkie ${new Date().toLocaleString()}.${ext}`)).id;
    const m = await api(`/api/channels/${channelId}/messages`, { body: { content: "", attachments: [{ id: file }], voice: { duration_ms: ms, urgent, walkie: true } } });
    return m.id;
  } catch (e: any) {
    if (e.status === 409) {
      // it's off for them (since the button was drawn): what was said isn't lost
      loadWalkie();
      const { openModal } = await import("./ui");
      openModal({ kind: "confirm", title: "Walkie is off", body: e.message, confirmLabel: "Send as a voice message", onConfirm: () => sendVoice(channelId, audio, ms, false) });
    } else toast(e.message || "Couldn't send it", "error");
    return null;
  }
}

// ---------------------------------------------------------------- what comes in

export interface WalkieIn {
  how: "loud" | "ring";
  through: boolean;
  headphones: boolean;
  urgent: boolean;
  wait_call: boolean;
  volume: number;
  from: string;
  title: string;
  channel_id: string;
  message_id: string;
  file_id: string;
  duration_ms: number;
  can_talk: boolean;
}
interface InState {
  /** waiting for a tap, newest last */
  waiting: WalkieIn[];
  playing: WalkieIn | null;
}
export const useWalkieIn = create<InState>(() => ({ waiting: [], playing: null }));

const became = (id: string, state: "heard" | "rang" | "saved", live = false) => api(`/api/walkie/${id}/state`, { body: { state, live } }).catch(() => {});
let line: WalkieIn[] = [];
let player: HTMLAudioElement | null = null;
let lastTouch = Date.now();
for (const e of ["pointerdown", "keydown", "mousemove"]) window.addEventListener(e, () => (lastTouch = Date.now()), { passive: true, capture: true });
const here = () => document.visibilityState === "visible" && Date.now() - lastTouch < 120_000;

/** The Walkie sound (made here: no file). */
function tone(freqs: number[], vol = 0.12): Promise<void> {
  return new Promise((done) => {
    try {
      const c = new AudioContext();
      freqs.forEach((f, i) => {
        const o = c.createOscillator();
        const g = c.createGain();
        const t = c.currentTime + i * 0.1;
        o.type = "triangle";
        o.frequency.value = f;
        g.gain.setValueAtTime(0, t);
        g.gain.linearRampToValueAtTime(vol, t + 0.01);
        g.gain.exponentialRampToValueAtTime(0.0001, t + 0.16);
        o.connect(g).connect(c.destination);
        o.start(t);
        o.stop(t + 0.18);
      });
      setTimeout(() => (c.close().catch(() => {}), done()), freqs.length * 100 + 90);
    } catch {
      done();
    }
  });
}

export async function onWalkie(n: WalkieIn) {
  if (isAndroidApp) {
    // with Llamble closed or behind something else, its listener already heard it
    if (document.visibilityState === "visible") androidSend("walkie", { notice: JSON.stringify(n) });
    return;
  }
  const { useVoice } = await import("./voice");
  const busy = useVoice.getState().status !== "idle" || useTalk.getState().phase !== "idle";
  // a computer can't tell headphones from speakers, so "headphones only" waits for a tap
  if (n.how === "loud" && !n.headphones && !(busy && n.wait_call)) {
    // whichever device they're using plays it; a phone nearby gets the first go otherwise
    if (!here()) await new Promise((r) => setTimeout(r, 1500));
    const r = await api(`/api/walkie/${n.message_id}/claim`, { method: "POST" }).catch(() => ({ play: true }));
    if (!r.play) return;
    line.push(n);
    return next();
  }
  waitForTap(n, !busy || n.through);
}

function waitForTap(n: WalkieIn, sound: boolean) {
  useWalkieIn.setState((s) => ({ waiting: [...s.waiting.filter((w) => w.message_id !== n.message_id), n].slice(-5) }));
  if (sound) tone([660, 880, 660, 880], n.through ? 0.3 : 0.14);
  became(n.message_id, "rang");
  window.llambleNative?.flash();
}

async function next() {
  if (player || useWalkieIn.getState().playing) return;
  const n = line.shift();
  if (!n) return;
  useWalkieIn.setState({ playing: n });
  await tone([988, 740], 0.12);
  if (useWalkieIn.getState().playing !== n) return next();
  const ok = await play(n);
  // a browser that hasn't been clicked in yet won't play by itself: ring instead
  if (!ok) waitForTap(n, false);
}

/** Play one now. False: it couldn't start. */
function play(n: WalkieIn, live = true): Promise<boolean> {
  return new Promise((done) => {
    const a = new Audio(media(`/api/files/${n.file_id}`));
    player = a;
    a.volume = n.through ? 1 : Math.max(0.1, Math.min(1, n.volume / 100));
    let started = false;
    const end = (ok: boolean) => {
      if (player === a) {
        player = null;
        useWalkieIn.setState({ playing: null });
        next();
      }
      done(ok);
    };
    a.onplaying = () => {
      if (started) return;
      started = true;
      became(n.message_id, "heard", live);
    };
    a.onended = () => end(true);
    a.onpause = () => end(true);
    a.onerror = () => end(started);
    a.play().catch(() => end(started));
  });
}

export function hear(n: WalkieIn) {
  stopWalkie();
  useWalkieIn.setState((s) => ({ waiting: s.waiting.filter((w) => w.message_id !== n.message_id), playing: n }));
  play(n, false);
}

/** Play these one after another (the ones you missed), marking each heard. Stops at Stop. */
export function playRow(list: { id: string; file: string; urgent: boolean }[]) {
  stopWalkie();
  const run = ++row;
  const step = (i: number) => {
    const n = list[i];
    if (!n || run !== row) return void useWalkieRow.setState({ playing: null });
    const a = new Audio(media(`/api/files/${n.file}`));
    player = a;
    useWalkieRow.setState({ playing: n.id });
    let heard = false;
    const next = () => {
      if (player === a) player = null;
      step(i + 1);
    };
    a.onplaying = () => {
      if (heard) return;
      heard = true;
      became(n.id, "heard");
      window.dispatchEvent(new CustomEvent("llamble-voicemail-heard", { detail: n.id }));
    };
    a.onended = next;
    a.onerror = next;
    a.onpause = () => {
      if (a.ended) return;
      row++;
      if (player === a) player = null;
      useWalkieRow.setState({ playing: null });
    };
    a.play().catch(next);
  };
  step(0);
}
let row = 0;
export const useWalkieRow = create<{ playing: string | null }>(() => ({ playing: null }));

/** Stop what's playing (the rest of the line is dropped too: it's all in the chat). */
export function stopWalkie() {
  line = [];
  if (player) player.pause();
  else useWalkieIn.setState({ playing: null });
  if (isAndroidApp) androidSend("walkie-stop");
}

export const later = (id: string) => useWalkieIn.setState((s) => ({ waiting: s.waiting.filter((w) => w.message_id !== id) }));
