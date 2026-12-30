// The staff log: what staff did, on this instance, in one server, or your own lines. The server
// decides who sees which lines (stafflog.rs); nobody can change them.
import React, { useEffect, useState } from "react";
import { api, session } from "../api";
import { androidSave, isAndroidApp } from "../android";
import { daysFrom, everyWords, nameOf, pill, shortDay, useDuties, type Duty, type Who } from "../duties";
import { useStore } from "../store";
import { closeModal, openModal, toast } from "../ui";
import { Avatar } from "./common";
import { StaffRow } from "./StaffDuties";

export interface LogFilter {
  who?: string;
  kind?: string;
}
interface Line {
  id: number;
  at: number;
  by: Who | null;
  to: Who | null;
  standing: string;
  guild: { id: string; name: string } | null;
  kind: string;
  text: string;
  note: string;
  reason: string;
  tone: string;
  duty: { title: string; kind: string; late: boolean } | null;
}
interface Page {
  lines: Line[];
  more: boolean;
  next: number | null;
  keep_days: number;
  people?: Who[];
  you?: string;
  places?: { id: string; name: string }[];
}

const KINDS: [string, string, boolean?][] = [
  ["people", "People"],
  ["messages", "Messages"],
  ["reports", "Reports"],
  ["roles", "Roles"],
  ["spaces", "Spaces"],
  ["settings", "Settings"],
  ["duties", "Duties"],
  // (the instance's own)
  ["accounts", "Accounts", true],
  ["backups", "Backups", true],
];
const DAYS: [number, string][] = [
  [7, "Last 7 days"],
  [30, "Last 30 days"],
  [90, "Last 90 days"],
  [0, "Everything kept"],
];
const KEEP: [number, string][] = [
  [90, "90 days"],
  [180, "6 months"],
  [365, "1 year"],
  [730, "2 years"],
  [3650, "10 years"],
];

function dayHead(t: number): string {
  const n = daysFrom(t);
  if (n === 0) return "Today";
  if (n === -1) return "Yesterday";
  const y = new Date(t).getFullYear() === new Date().getFullYear() ? {} : ({ year: "numeric" } as const);
  return new Date(t).toLocaleDateString([], { weekday: "long", month: "short", day: "numeric", ...y });
}

const pathOf = (guildId?: string, mine?: boolean) => (mine ? "/api/staff-log/mine" : guildId ? `/api/guilds/${guildId}/staff-log` : "/api/admin/staff-log");

export function StaffLog({ guildId, mine, filter }: { guildId?: string; mine?: boolean; filter?: LogFilter }) {
  const me = useStore((s) => s.me)!;
  const guild = useStore((s) => (guildId ? s.guilds[guildId] : undefined));
  const rev = useDuties((s) => s.rev);
  const [who, setWho] = useState(filter?.who || "");
  const [kind, setKind] = useState(filter?.kind || "");
  const [days, setDays] = useState(30);
  const [place, setPlace] = useState("");
  const [page, setPage] = useState<Page | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const base = pathOf(guildId, mine);
  const query = (more: Record<string, string> = {}) => new URLSearchParams({ days: String(days), ...(who && { who }), ...(kind && { kind }), ...(place && { place }), ...more }).toString();
  useEffect(() => {
    let on = true;
    api<Page>(`${base}?${query()}`)
      .then((p) => on && (setPage(p), setError("")))
      .catch((e) => on && setError(e.message));
    return () => {
      on = false;
    };
  }, [base, who, kind, days, place, rev]);
  const older = async () => {
    if (!page?.next) return;
    setBusy(true);
    try {
      const p = await api<Page>(`${base}?${query({ before: String(page.next) })}`);
      setPage({ ...page, lines: [...page.lines, ...p.lines], more: p.more, next: p.next });
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };
  const saveFile = async () => {
    setBusy(true);
    try {
      const r = await fetch(`${session.server}${base}?${query({ format: "csv" })}`, { headers: { Authorization: `Bearer ${session.token}` } });
      if (!r.ok) throw new Error("That didn't work. Try again.");
      const blob = await r.blob();
      const d = new Date();
      const file = `staff log ${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}.csv`;
      if (isAndroidApp) await androidSave(blob, file);
      else {
        const a = document.createElement("a");
        a.href = URL.createObjectURL(blob);
        a.download = file;
        document.body.appendChild(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(a.href), 30_000);
      }
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };
  const keep = (n: number) =>
    api("/api/admin/staff-log/keep", { method: "PUT", body: { days: n } })
      .then(() => page && setPage({ ...page, keep_days: n }))
      .catch((e) => toast(e.message, "error"));

  const person = (u: Who | null, l: Line) => {
    if (!u) return null;
    const name = nameOf(u);
    if (mine || (guildId && !l.standing && u.id !== me.id)) return <span>{name}</span>;
    return (
      <button className="log-name" onClick={() => openModal({ kind: "staffPerson", guildId, userId: u.id })}>
        {name}
      </button>
    );
  };
  const sub = (l: Line) => {
    const bits: React.ReactNode[] = [];
    if (!l.by) bits.push(l.to ? <>By itself, {l.text.startsWith("Reminder sent") ? "to" : "about"} {person(l.to, l)}</> : "By itself");
    else bits.push(<>{person(l.by, l)}{l.standing ? `, ${l.standing}` : ""}</>);
    if (!guildId && l.guild && !l.text.includes(`“${l.guild.name}”`)) bits.push(`in ${l.guild.name}`);
    if (l.note) bits.push(l.note);
    if (l.reason) bits.push(`reason: “${l.reason}”`);
    if (l.duty) bits.push(l.duty.kind === "backups" || l.kind === "duties" ? (l.duty.late ? "duty done late" : "duty done on time") : `duty done${l.duty.late ? " late" : ""}: ${l.duty.title.charAt(0).toLowerCase()}${l.duty.title.slice(1)}`);
    return bits.map((b, i) => (
      <React.Fragment key={i}>
        {i > 0 && " · "}
        {b}
      </React.Fragment>
    ));
  };
  const days_: [string, Line[]][] = [];
  for (const l of page?.lines || []) {
    const h = dayHead(l.at);
    if (days_[days_.length - 1]?.[0] === h) days_[days_.length - 1][1].push(l);
    else days_.push([h, [l]]);
  }
  const top = page?.you === "Master Admin" || page?.you === "Owner" || (!!guildId && guild?.owner_id === me.id);
  const people = page?.people || [];
  return (
    <div className="staff-page">
      <h2>{mine ? "My log" : "Staff log"}</h2>
      <p className="muted small">{mine ? "What the staff log says about you, here and in every server." : guildId ? `What staff did in ${guild?.name || "this server"}.` : "What staff did on this instance."} Nobody can change or clear it.</p>
      <div className="staff-bar">
        {!mine && (
          <select aria-label="Who" value={who} onChange={(e) => setWho(e.target.value)}>
            <option value="">Everyone</option>
            {people.map((p) => (
              <option key={p.id} value={p.id}>
                {nameOf(p)}
              </option>
            ))}
            {who && !people.some((p) => p.id === who) && <option value={who}>{nameOf(useStore.getState().users[who])}</option>}
          </select>
        )}
        <select aria-label="What" value={kind} onChange={(e) => setKind(e.target.value)}>
          <option value="">Everything</option>
          {KINDS.filter((k) => !guildId || !k[2]).map(([k, n]) => (
            <option key={k} value={k}>
              {n}
            </option>
          ))}
        </select>
        <select aria-label="How far back" value={days} onChange={(e) => setDays(Number(e.target.value))}>
          {DAYS.map(([n, w]) => (
            <option key={n} value={n}>
              {w}
            </option>
          ))}
        </select>
        {!guildId && !!page?.places?.length && (
          <select aria-label="Where" value={place} onChange={(e) => setPlace(e.target.value)}>
            <option value="">Everywhere</option>
            <option value="here">The instance itself</option>
            {page.places.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        )}
      </div>
      {error && <p className="form-error">{error}</p>}
      {days_.map(([h, ls]) => (
        <section key={h}>
          <h3 className="log-day">{h}</h3>
          {ls.map((l) => (
            <StaffRow key={l.id} tone={{ good: "green", warn: "amber", bad: "red" }[l.tone] || "gray"} title={l.text} sub={sub(l)}>
              <time className="log-time" dateTime={new Date(l.at).toISOString()}>
                {new Date(l.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}
              </time>
            </StaffRow>
          ))}
        </section>
      ))}
      {page && !page.lines.length && <p className="muted staff-empty">Nothing here{who || kind || place || days ? " with these filters" : " yet"}.</p>}
      {page?.more && (
        <button className="btn" disabled={busy} onClick={older}>
          Show older
        </button>
      )}
      {page && !mine && (
        <>
          <p className="muted small log-foot">
            {top
              ? `You see everyone because you're the ${guildId ? "Owner" : "Master Admin"}. ${guildId ? "Other staff" : "Admins"} see their own lines and the people below them.`
              : "You see your own lines and the people below you."}{" "}
            Words from private messages are never copied here.
          </p>
          <div className="log-tools">
            <button className="btn link log-save" disabled={busy} onClick={saveFile}>
              Save as a file
            </button>
            {!guildId && page.you === "Master Admin" && (
              <span className="muted small log-keep">
                Lines are kept for
                <select aria-label="How long lines are kept" value={page.keep_days} onChange={(e) => keep(Number(e.target.value))}>
                  {(KEEP.some(([n]) => n === page.keep_days) ? KEEP : [...KEEP, [page.keep_days, `${page.keep_days} days`] as [number, string]]).map(([n, w]) => (
                    <option key={n} value={n}>
                      {w}
                    </option>
                  ))}
                </select>
              </span>
            )}
          </div>
        </>
      )}
    </div>
  );
}

// ------------------------------------------------------------------ one person

interface Person {
  user: Who;
  standing: string;
  since: number | null;
  guild: { id: string; name: string } | null;
  sums: { text: string; note: string }[];
  duties: Duty[];
  can_give: boolean;
}

export function StaffPerson({ guildId, userId }: { guildId?: string; userId: string }) {
  const [p, setP] = useState<Person | null>(null);
  const [error, setError] = useState("");
  const users = useStore((s) => s.users);
  useEffect(() => {
    api(`${pathOf(guildId)}/people/${userId}`).then(setP).catch((e) => setError(e.message));
  }, [guildId, userId]);
  const seeAll = () => {
    closeModal();
    closeModal(); // the settings page under it opens again with their name picked
    openModal(guildId ? { kind: "serverSettings", guildId, tab: "stafflog", log: { who: userId } } : { kind: "userSettings", tab: "stafflog", log: { who: userId } });
  };
  const since = p?.since ? ` since ${new Date(p.since).toLocaleDateString([], { month: "short", day: "numeric", ...(new Date(p.since).getFullYear() !== new Date().getFullYear() ? { year: "numeric" } : {}) })}` : "";
  return (
    <div className="modal staff-person">
      {p ? (
        <>
          <div className="rs-who">
            <Avatar user={users[userId] || (p.user as any)} size={48} />
            <div>
              <h2>{nameOf(p.user)}</h2>
              <div className="muted small">
                {p.guild ? `${p.standing || "Not"} in ${p.guild.name}${p.standing ? since : " now"}` : `${p.standing || "Member"} on this instance${since && `, here${since}`}`}
              </div>
            </div>
          </div>
          {p.duties.length > 0 && <div className="profile-section">Duties</div>}
          {p.duties.map((d) => (
            <StaffRow key={d.id} tone={pill(d).tone} title={d.title} sub={d.of_30 > 1 ? `${everyWords(d)} · ${d.done_30} of the last ${d.of_30} done` : everyWords(d) + (d.last_done_at ? ` · last done ${shortDay(d.last_done_at)}` : "")}>
              <span className={"duty-pill " + pill(d).tone}>{pill(d).text}</span>
            </StaffRow>
          ))}
          <div className="profile-section">Last 30 days</div>
          {p.sums.map((s) => (
            <StaffRow key={s.text} tone="gray" title={s.text} sub={s.note} />
          ))}
          {!p.sums.length && <p className="muted staff-empty">Nothing in the log.</p>}
        </>
      ) : (
        <p className={error ? "form-error" : "muted"}>{error || "Loading…"}</p>
      )}
      <div className="modal-foot">
        <button className="btn link" onClick={p ? seeAll : closeModal}>
          {p ? "See every line" : "Close"}
        </button>
        {p?.can_give && (
          <button className="btn primary" onClick={() => (closeModal(), openModal({ kind: "giveDuty", guildId, who: userId }))}>
            Give a duty
          </button>
        )}
      </div>
    </div>
  );
}
