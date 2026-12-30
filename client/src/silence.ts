// Silence: the bell next to your name (server: silence.rs, which decides what rings a person's
// phone and open apps). This is the app's side: turning it on and off, and what's silenced this
// minute, so the app's own sounds and pop-ups keep to it too.
import { useEffect, useState } from "react";
import { create } from "zustand";
import { api } from "./api";
import { sendGateway } from "./gateway";
import { useStore } from "./store";
import type { Channel } from "./types";
import { toast } from "./ui";

export type WalkieQuiet = "no" | "save" | "ring" | "headphones";
export interface What {
  calls: boolean;
  walkie: WalkieQuiet;
  messages: boolean;
  /** people joining and leaving, apps, duties */
  other: boolean;
}
export interface QuietTime {
  name: string;
  on: boolean;
  /** days it starts on, 0 = Sunday */
  days: number[];
  start: string;
  end: string;
  what: What;
}
export type Through = "never" | "urgent" | "always";
export interface SilencePrefs {
  /** the bell: 0 off, -1 until I turn it off, otherwise until then */
  until: number;
  what: What;
  pick: What;
  times: QuietTime[];
  skip: number;
  through: Record<string, Through>;
  others: Through;
  tz: string;
}
export const ALL: What = { calls: true, walkie: "save", messages: true, other: true };
export const NONE: What = { calls: false, walkie: "no", messages: false, other: false };
const START: SilencePrefs = { until: 0, what: ALL, pick: { ...NONE, calls: true, walkie: "save" }, times: [], skip: 0, through: {}, others: "never", tz: "" };

export const useSilence = create<{ p: SilencePrefs }>(() => ({ p: START }));
export const absorbSilence = (p: SilencePrefs | undefined) => useSilence.setState({ p: p ?? START });

const TZ = Intl.DateTimeFormat().resolvedOptions().timeZone;
export async function saveSilence(patch: Partial<SilencePrefs>) {
  const before = useSilence.getState().p;
  absorbSilence({ ...before, ...patch });
  try {
    absorbSilence(await api("/api/silence", { method: "PATCH", body: { ...patch, tz: TZ } }));
  } catch (e: any) {
    absorbSilence(before);
    toast(e.message, "error");
  }
}

// ---------------------------------------------------------------- what's silenced now

const RANK: Record<WalkieQuiet, number> = { save: 0, ring: 1, headphones: 2, no: 3 };
const add = (a: What, b: What): What => ({
  calls: a.calls || b.calls,
  messages: a.messages || b.messages,
  other: a.other || b.other,
  walkie: RANK[b.walkie] < RANK[a.walkie] ? b.walkie : a.walkie,
});
const at = (s: string) => Number(s.slice(0, 2)) * 60 + Number(s.slice(3));

/** When this time ends, if it's running at `now`; otherwise 0. */
export function runningUntil(t: QuietTime, now: Date): number {
  const [a, z, min, day] = [at(t.start), at(t.end), now.getHours() * 60 + now.getMinutes(), now.getDay()];
  if (!t.on) return 0;
  const today = a < z ? min >= a && min < z && t.days.includes(day) : min >= a && t.days.includes(day);
  const fromYesterday = a >= z && min < z && t.days.includes((day + 6) % 7);
  if (!today && !fromYesterday) return 0;
  const end = new Date(now);
  end.setHours(Math.floor(z / 60), z % 60, 0, 0);
  if (end <= now) end.setDate(end.getDate() + 1);
  return end.getTime();
}

export interface Now {
  what: What;
  /** what makes it quiet: my status, the bell, or a time (its name); null: nothing does */
  why: "status" | "bell" | "time" | null;
  name: string;
  /** when it's over (0: when I turn it off) */
  until: number;
  /** the quiet times running now end then */
  timesEnd: number;
}
export function silencedNow(p: SilencePrefs, status: string, d = new Date()): Now {
  const ms = d.getTime();
  let what = NONE;
  const running = ms < p.skip ? [] : p.times.map((t) => [t, runningUntil(t, d)] as const).filter(([, end]) => end);
  for (const [t] of running) what = add(what, t.what);
  const bell = p.until === -1 || p.until > ms;
  if (bell) what = add(what, p.what);
  if (status === "dnd") what = ALL;
  const timesEnd = Math.max(0, ...running.map(([, end]) => end));
  if (status === "dnd") return { what, why: "status", name: "", until: 0, timesEnd };
  if (bell) return { what, why: "bell", name: "", until: p.until === -1 ? 0 : p.until, timesEnd };
  if (running.length) return { what, why: "time", name: running[0][0].name, until: timesEnd, timesEnd };
  return { what, why: null, name: "", until: 0, timesEnd };
}
const current = () => silencedNow(useSilence.getState().p, useStore.getState().myStatus.status);
export const quiet = (k: "calls" | "messages" | "other") => current().what[k];

/** The same, kept up to date on screen: it can start and end by itself. */
export function useNow(): Now {
  const p = useSilence((s) => s.p);
  const status = useStore((s) => s.myStatus.status);
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 5000);
    return () => clearInterval(t);
  }, []);
  return silencedNow(p, status);
}

/** Does this person get through here with something urgent? (As the server works it out.) */
export function urgentGetsThrough(ch: Channel | undefined, from: string): boolean {
  const { p } = useSilence.getState();
  const s = useStore.getState();
  if (s.me?.is_kid && s.family.some((u) => u.id === from)) return true;
  let rule = ch && p.through[ch.id];
  if (!rule && ch?.kind !== "dm") {
    const dm = Object.values(s.channels).find((c) => c.kind === "dm" && c.recipients?.some((r) => r.id === from));
    rule = dm && p.through[dm.id];
  }
  return (rule ?? p.others) !== "never";
}

// ---------------------------------------------------------------- on and off

function backOnline() {
  if (useStore.getState().myStatus.status === "dnd") sendGateway("presence", { status: "online" });
}
export function silence(what: What, until: number, picked: boolean) {
  backOnline(); // what they choose here replaces the everything of Do Not Disturb
  return saveSilence({ what, until, ...(picked ? { pick: what } : {}) });
}
/** Everything that's silencing right now stops: the bell, the status, and today's running time. */
export function unsilence() {
  const { timesEnd } = current();
  backOnline();
  return saveSilence({ until: 0, ...(timesEnd ? { skip: timesEnd } : {}) });
}

/** The next morning at 7:00, on this device's clock (before 6 AM that's still today). */
export function morning7() {
  const d = new Date();
  if (d.getHours() >= 6) d.setDate(d.getDate() + 1);
  d.setHours(7, 0, 0, 0);
  return d.getTime();
}

// ---------------------------------------------------------------- words

export const clock = (s: string) => {
  const [h, m] = s.split(":").map(Number);
  return new Date(2000, 0, 1, h, m).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
};
/** "6:42 PM", or "Thu 7:00 AM" when it isn't today */
export const when = (t: number) =>
  new Date(t).toLocaleString([], { ...(new Date(t).toDateString() === new Date().toDateString() ? {} : { weekday: "short" as const }), hour: "numeric", minute: "2-digit" });
/** "Calls, Walkie and messages" ("Everything" when it's all of them) */
export function names(w: What, has: { calls: boolean; walkie: boolean }): string {
  const all = [has.calls && "calls", has.walkie && "Walkie", "messages", "other sounds"].filter(Boolean);
  const on = [has.calls && w.calls && "calls", has.walkie && w.walkie !== "no" && "Walkie", w.messages && "messages", w.other && "other sounds"].filter(Boolean) as string[];
  if (on.length === all.length) return "everything";
  return on.length < 2 ? (on[0] ?? "nothing") : on.slice(0, -1).join(", ") + " and " + on[on.length - 1];
}
export const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
