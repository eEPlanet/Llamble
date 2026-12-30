// Staff duties: the ones you hold, kept live, and the words for when they come round (see the
// server's duties.rs). The pages are in components/StaffDuties.tsx and components/StaffLog.tsx.
import { create } from "zustand";
import { api } from "./api";
import { can, guildPerms, onEvent, useStore } from "./store";
import { P } from "./types";
import { closeModal, openModal } from "./ui";

export interface Who {
  id: string;
  username: string;
  display_name: string;
  avatar_file_id: string | null;
  standing?: string;
}
export type Every = "day" | "weekday" | "week" | "month" | "quarter";
export interface Duty {
  id: string;
  kind: string;
  title: string;
  guild: { id: string; name: string } | null;
  who: Who;
  cover: Who | null;
  covering: Who | null;
  from: Who;
  every: Every;
  on_day: number;
  on_month: number;
  time: string;
  tz: string;
  remind: boolean;
  tell: boolean;
  tell_after_days: number;
  opens: Record<string, boolean>;
  status: "late" | "done" | "due";
  late_since: number | null;
  late_days: number | null;
  due_at: number | null;
  last_done_at: number | null;
  waiting: number | null;
  waiting_since: number | null;
  done_30: number;
  of_30: number;
  mine: boolean;
  can_mark: boolean;
  can_skip: boolean;
  can_change: boolean;
}
export interface DutyList {
  duties: Duty[];
  kinds: { id: string; title: string; done: string }[];
  can_give: boolean;
}

export const dutiesPath = (guildId?: string | null) => (guildId ? `/api/guilds/${guildId}/duties` : "/api/admin/duties");
export const nameOf = (u: { display_name?: string; username?: string } | null | undefined) => u?.display_name || u?.username || "Someone";

/** `rev` goes up whenever a duty you can see changed, so an open page asks again. */
export const useDuties = create<{ mine: Duty[]; rev: number }>(() => ({ mine: [], rev: 0 }));

export async function loadMyDuties() {
  try {
    useDuties.setState({ mine: (await api<{ duties: Duty[] }>("/api/duties/mine")).duties });
  } catch {}
}
/** After a change made here: your own list and any open page. */
export function dutiesChanged() {
  useDuties.setState((s) => ({ rev: s.rev + 1 }));
  loadMyDuties();
}

let wired = false;
export function wireDuties() {
  if (wired) return;
  wired = true;
  onEvent((t) => {
    if (t === "READY") loadMyDuties();
    else if (t === "DUTIES_UPDATE") dutiesChanged();
  });
  if (useStore.getState().me) loadMyDuties();
}

// ------------------------------------------------------------------ who sees which page

const STAFF = P.ADMINISTRATOR | P.MANAGE_GUILD | P.MANAGE_ROLES | P.MANAGE_CHANNELS | P.MANAGE_MESSAGES | P.KICK | P.BAN;
const GIVERS = P.ADMINISTRATOR | P.MANAGE_GUILD | P.MANAGE_ROLES | P.MANAGE_CHANNELS;
/** Has a staff log to read in this server (their own lines at least). */
export const hasStaffLog = (guildId: string) => (guildPerms(guildId) & STAFF) !== 0;
/** Can give duties in this server to the people below them. */
export const canGiveDuties = (guildId: string) => (guildPerms(guildId) & GIVERS) !== 0;
/** Something in Server Settings is for them. */
export const canOpenServerSettings = (guildId: string) => hasStaffLog(guildId) || can(guildId, P.BAN);

/** Where a ready-made duty is done. */
export function openDuty(d: { kind: string; guild?: { id: string } | null }) {
  closeModal();
  if (d.kind === "reports") openModal({ kind: "userSettings", tab: "reports" });
  else if (d.kind === "joins" && d.guild) openModal({ kind: "serverSettings", guildId: d.guild.id, tab: "requests" });
  else if (d.kind === "backups") openModal({ kind: "userSettings", tab: "backups" });
  else openModal({ kind: "userSettings", tab: "duties" });
}
/** What the button that goes there says. */
export const OPEN_WORDS: Record<string, string> = { reports: "Open the reports", joins: "Open the requests", backups: "Open Backups" };

// ------------------------------------------------------------------ words

const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
export const dayName = (i: number) => DAYS[i] ?? "";
export const nth = (n: number) => `${n}${n % 10 === 1 && n !== 11 ? "st" : n % 10 === 2 && n !== 12 ? "nd" : n % 10 === 3 && n !== 13 ? "rd" : "th"}`;
export const clock = (hhmm: string) => {
  const [h, m] = hhmm.split(":").map(Number);
  return new Date(2020, 0, 1, h, m).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
};
type When = Pick<Duty, "every" | "on_day">;
export function everyWords(d: When): string {
  switch (d.every) {
    case "day":
      return "every day";
    case "weekday":
      return "every weekday";
    case "week":
      return `every ${dayName(d.on_day)}`;
    case "month":
      return d.on_day === 1 ? "first of the month" : d.on_day === 31 ? "last of the month" : `${nth(d.on_day)} of the month`;
    default:
      return "every 3 months";
  }
}

const startOfDay = (t: number) => new Date(t).setHours(0, 0, 0, 0);
/** Whole days from today: 0 today, 1 tomorrow, -1 yesterday. */
export const daysFrom = (t: number, now = Date.now()) => Math.round((startOfDay(t) - startOfDay(now)) / 86_400_000);
const year = (t: number) => (new Date(t).getFullYear() === new Date().getFullYear() || Math.abs(daysFrom(t)) < 60 ? {} : ({ year: "numeric" } as const));
export const shortDay = (t: number) => new Date(t).toLocaleDateString([], { weekday: "short", month: "short", day: "numeric", ...year(t) });
/** "Sunday" within the last week, else "Dec 12". */
export const sinceDay = (t: number) => {
  const n = daysFrom(t);
  return n === 0 ? "today" : n === -1 ? "yesterday" : n > -7 ? new Date(t).toLocaleDateString([], { weekday: "long" }) : new Date(t).toLocaleDateString([], { month: "short", day: "numeric", ...year(t) });
};

const WAITING: Record<string, [string, string]> = { reports: ["report", "reports"], joins: ["person", "people"] };
export function waitingWords(kind: string, n: number): string {
  const [one, many] = WAITING[kind] || ["thing", "things"];
  return `${n} ${n === 1 ? one : many} waiting`;
}

export function pill(d: Duty): { text: string; tone: "red" | "green" | "amber" } {
  if (d.status === "late") return { text: d.late_days ? `${d.late_days} day${d.late_days === 1 ? "" : "s"} late` : "Late", tone: "red" };
  if (d.status === "done") return { text: "Done", tone: "green" };
  if (!d.due_at) return { text: "Due", tone: "amber" };
  const n = daysFrom(d.due_at);
  if (n <= 0) return { text: "Due today", tone: "amber" };
  if (n === 1) return { text: "Due tomorrow", tone: "amber" };
  return { text: `Due ${n < 7 ? new Date(d.due_at).toLocaleDateString([], { weekday: "long" }) : new Date(d.due_at).toLocaleDateString([], { month: "short", day: "numeric" })}`, tone: "amber" };
}

/** The end of a duty's second line: what's waiting, else when it was last done or comes next. */
export function stateWords(d: Duty): string {
  if (d.waiting) return waitingWords(d.kind, d.waiting) + (d.waiting_since ? ` since ${sinceDay(d.waiting_since)}` : "");
  if (d.status === "done" && d.last_done_at) return `last done ${shortDay(d.last_done_at)}`;
  if (d.status === "late" && d.late_since) return `was due ${shortDay(d.late_since)}`;
  return d.due_at ? `next ${shortDay(d.due_at)}` : "";
}
