// Staff duties: the page for whoever gives them (instance and server settings), the window that
// gives one, "My duties", marking one done, and a duty's history.
import React, { useEffect, useState } from "react";
import { api, TZ } from "../api";
import { clock, dayName, dutiesChanged, dutiesPath, everyWords, nameOf, nth, openDuty, pill, shortDay, stateWords, useDuties, type Duty, type DutyList, type Every, type Who } from "../duties";
import { closeModal, openModal, toast } from "../ui";

const Pill = ({ d }: { d: Duty }) => {
  const p = pill(d);
  return <span className={"duty-pill " + p.tone}>{p.text}</span>;
};
const Dot = ({ tone }: { tone: string }) => <span className={"log-dot " + tone} aria-hidden />;
const cap = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
const join = (...parts: (string | false | null | undefined)[]) => parts.filter(Boolean).join(" · ");

/** One line of the staff pages: a dot, a title with a quiet line under it, and what's at the end. */
export function StaffRow({ tone, title, sub, children }: { tone: string; title: React.ReactNode; sub: React.ReactNode; children?: React.ReactNode }) {
  return (
    <div className="staff-row">
      <Dot tone={tone} />
      <div className="staff-row-text">
        <b>{title}</b>
        <small>{sub}</small>
      </div>
      <div className="staff-row-end">{children}</div>
    </div>
  );
}

// ------------------------------------------------------------------ the page

export function StaffDuties({ guildId }: { guildId?: string }) {
  const rev = useDuties((s) => s.rev);
  const [list, setList] = useState<DutyList | null>(null);
  const [error, setError] = useState("");
  const [who, setWho] = useState("");
  useEffect(() => {
    let on = true;
    api<DutyList>(dutiesPath(guildId))
      .then((l) => on && (setList(l), setError("")))
      .catch((e) => on && setError(e.message));
    return () => {
      on = false;
    };
  }, [guildId, rev]);
  const people = [...new Map((list?.duties || []).map((d) => [d.who.id, d.who])).values()].sort((a, b) => nameOf(a).localeCompare(nameOf(b)));
  // someone whose last duty just went: back to everyone
  const picked = people.some((p) => p.id === who) ? who : "";
  const shown = (list?.duties || []).filter((d) => !picked || d.who.id === picked);
  const late = shown.filter((d) => d.status === "late").sort((a, b) => (a.late_since || 0) - (b.late_since || 0));
  const rest = shown.filter((d) => d.status !== "late");
  const remind = (d: Duty) =>
    api(`/api/duties/${d.id}/remind`, { method: "POST" })
      .then(() => toast(`${nameOf(d.covering || d.who)} got a reminder`))
      .catch((e) => toast(e.message, "error"));
  const row = (d: Duty) => (
    <StaffRow
      key={d.id}
      tone={pill(d).tone}
      title={d.title}
      sub={join(nameOf(d.who), d.covering && `${nameOf(d.covering)} is covering`, everyWords(d), stateWords(d))}
    >
      <Pill d={d} />
      {d.status === "late" && d.can_change && !d.mine ? (
        <button className="btn small" onClick={() => remind(d)}>
          Remind
        </button>
      ) : (
        <button className="btn small" onClick={() => openModal({ kind: "dutyHistory", id: d.id })}>
          History
        </button>
      )}
      {d.can_change && (
        <button className="btn small" onClick={() => openModal({ kind: "giveDuty", guildId, dutyId: d.id })}>
          Edit
        </button>
      )}
    </StaffRow>
  );
  return (
    <div className="staff-page">
      <h2>Staff duties</h2>
      <p className="muted small">Things you've asked people to look after. They get a reminder, and you see whether each one was done.</p>
      <div className="staff-bar">
        {list?.can_give && (
          <button className="btn primary" onClick={() => openModal({ kind: "giveDuty", guildId })}>
            + Give a duty
          </button>
        )}
        {people.length > 1 && (
          <select aria-label="Whose duties" value={picked} onChange={(e) => setWho(e.target.value)}>
            <option value="">Everyone</option>
            {people.map((p) => (
              <option key={p.id} value={p.id}>
                {nameOf(p)}
              </option>
            ))}
          </select>
        )}
      </div>
      {error && <p className="form-error">{error}</p>}
      {late.length > 0 && (
        <>
          <div className="profile-section">Needs a look</div>
          {late.map(row)}
        </>
      )}
      {rest.length > 0 && (
        <>
          <div className="profile-section">On track</div>
          {rest.map(row)}
        </>
      )}
      {list && !list.duties.length && <p className="muted staff-empty">No duties yet.{list.can_give ? " Give one to someone, or to yourself." : ""}</p>}
    </div>
  );
}

// ------------------------------------------------------------------ giving one

const EVERY: [Every, string][] = [
  ["day", "Every day"],
  ["weekday", "Every weekday"],
  ["week", "Every week"],
  ["month", "Every month"],
  ["quarter", "Every 3 months"],
];
const HOURS = Array.from({ length: 24 }, (_, h) => `${String(h).padStart(2, "0")}:00`);

/** Give a duty, or change one (`dutyId`). `what` and `who` can be picked beforehand. */
export function GiveDuty({ guildId, dutyId, what: firstWhat, who: firstWho }: { guildId?: string; dutyId?: string; what?: string; who?: string }) {
  const [list, setList] = useState<DutyList | null>(null);
  const [people, setPeople] = useState<Who[] | null>(null);
  const [old, setOld] = useState<Duty | null>(null);
  const [what, setWhat] = useState(firstWhat || "");
  const [title, setTitle] = useState("");
  const [who, setWho] = useState(firstWho || "");
  const [every, setEvery] = useState<Every>("day");
  const [day, setDay] = useState(1);
  const [month, setMonth] = useState(new Date().getMonth() % 3);
  const [time, setTime] = useState("21:00");
  const [remind, setRemind] = useState(true);
  const [tell, setTell] = useState(true);
  const [lateDays, setLateDays] = useState(1);
  const [cover, setCover] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [ending, setEnding] = useState(false);
  const [canRun, setCanRun] = useState(true);
  const [canChange, setCanChange] = useState(false);
  // a copy once a week is plenty
  const pick = (w: string) => {
    setWhat(w);
    if (w === "backups" && what !== w) {
      setEvery("week");
      setDay(0);
      setLateDays(2);
    }
  };

  useEffect(() => {
    Promise.all([api<DutyList>(dutiesPath(guildId)), api<{ people: Who[] }>(dutiesPath(guildId) + "?people=1")])
      .then(([l, p]) => {
        setList(l);
        setPeople(p.people);
        const d = dutyId ? l.duties.find((x) => x.id === dutyId) : null;
        if (dutyId && !d) return setError("That duty isn't there anymore");
        if (d) {
          setOld(d);
          setWhat(d.kind);
          setTitle(d.title);
          setWho(d.who.id);
          setEvery(d.every);
          setDay(d.on_day);
          setMonth(d.on_month);
          setTime(d.time);
          setRemind(d.remind);
          setTell(d.tell);
          setLateDays(d.tell_after_days);
          setCover(d.cover?.id || "");
          setCanRun(d.opens.run !== false);
          setCanChange(!!d.opens.change);
        } else if (firstWhat === "backups") {
          setEvery("week");
          setDay(0);
          setLateDays(2);
        } else if (!firstWhat) setWhat(l.kinds[0]?.id || "custom");
      })
      .catch((e) => setError(e.message));
  }, []);

  const pickEvery = (e: Every) => {
    setEvery(e);
    setDay(e === "week" ? 5 : 1);
  };
  const save = async () => {
    setBusy(true);
    setError("");
    try {
      // the time zone is the giver's; changing something else leaves the old one alone
      const tz = old && old.time === time ? old.tz : TZ || "UTC";
      const body = { kind: what, title: title.trim(), who, cover: cover || null, every, on_day: day, on_month: month, time, tz, remind, tell, late_days: lateDays, opens: what === "backups" ? { run: canRun, change: canChange } : old?.opens };
      await api(old ? `/api/duties/${old.id}` : dutiesPath(guildId), { method: old ? "PATCH" : "POST", body });
      closeModal();
      dutiesChanged();
      const to = people?.find((p) => p.id === who);
      toast(old ? "Saved" : `${nameOf(to)} has the duty now`);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  const takeAway = async () => {
    setBusy(true);
    try {
      await api(`/api/duties/${old!.id}`, { method: "DELETE" });
      closeModal();
      dutiesChanged();
      toast("The duty is gone. What was done stays in the staff log.");
    } catch (e: any) {
      setError(e.message);
      setBusy(false);
    }
  };
  const standing = people?.find((p) => p.id === who)?.standing;
  const option = (p: Who) => (
    <option key={p.id} value={p.id}>
      {nameOf(p)}
      {p.standing ? `, ${p.standing}` : ""}
    </option>
  );
  const times = HOURS.includes(time) ? HOURS : [...HOURS, time].sort();
  if (!list || !people || (dutyId && !old))
    return (
      <div className="modal duty-modal">
        <h2>{dutyId ? "Edit a duty" : "Give a duty"}</h2>
        {error ? <div className="form-error">{error}</div> : <p className="muted">Loading…</p>}
        <div className="modal-foot">
          <button className="btn link" onClick={closeModal}>
            Close
          </button>
        </div>
      </div>
    );
  return (
    <div className="modal duty-modal">
      <h2>{old ? "Edit a duty" : "Give a duty"}</h2>
      <div className="profile-section">What</div>
      {old ? (
        old.kind !== "custom" && <b className="duty-fixed">{old.title}</b>
      ) : (
        <div className="duty-kinds" role="radiogroup" aria-label="What">
          {list.kinds.map((k) => (
            <button type="button" key={k.id} role="radio" aria-checked={what === k.id} className={"rs-tile" + (what === k.id ? " on" : "")} onClick={() => pick(k.id)}>
              <b>{k.title}</b>
              <span>{k.done}</span>
            </button>
          ))}
        </div>
      )}
      {what === "custom" && <input className="duty-title" aria-label="What the duty is" placeholder="Tidy the pinned posts" maxLength={80} value={title} onChange={(e) => setTitle(e.target.value)} />}
      <div className="profile-section">Who</div>
      <select aria-label="Who" value={who} onChange={(e) => (setWho(e.target.value), e.target.value === cover && setCover(""))}>
        <option value="">Pick someone</option>
        {people.map(option)}
      </select>
      {who && !standing && what !== "custom" && <p className="muted small duty-hint">This lets them do it even without a role: only this, and nothing else staff can do.</p>}
      {what === "backups" && (
        <>
          <div className="profile-section">What they can do</div>
          <label className="check">
            <input type="checkbox" checked disabled />
            See if backups worked, and get told when one fails
          </label>
          <label className="check">
            <input type="checkbox" checked disabled />
            Download a copy (always locked: they can't open it)
          </label>
          <label className="check">
            <input type="checkbox" checked={canRun} onChange={(e) => setCanRun(e.target.checked)} />
            Back up now
          </label>
          <label className="check">
            <input type="checkbox" checked={canChange} onChange={(e) => setCanChange(e.target.checked)} />
            Change the schedule and places
          </label>
          <p className="muted small duty-hint">Restoring, moving and the backup password stay with the Master Admin.</p>
        </>
      )}
      <div className="profile-section">How often</div>
      <div className="staff-bar">
        <select aria-label="How often" value={every} onChange={(e) => pickEvery(e.target.value as Every)}>
          {EVERY.map(([k, n]) => (
            <option key={k} value={k}>
              {n}
            </option>
          ))}
        </select>
        {every === "week" && (
          <select aria-label="Day" value={day} onChange={(e) => setDay(Number(e.target.value))}>
            {[1, 2, 3, 4, 5, 6, 0].map((d) => (
              <option key={d} value={d}>
                on {dayName(d)}
              </option>
            ))}
          </select>
        )}
        {(every === "month" || every === "quarter") && (
          <select aria-label="Day" value={day} onChange={(e) => setDay(Number(e.target.value))}>
            {Array.from({ length: 31 }, (_, i) => i + 1).map((d) => (
              <option key={d} value={d}>
                on the {d === 31 ? "last day" : nth(d)}
              </option>
            ))}
          </select>
        )}
        {every === "quarter" && (
          <select aria-label="Months" value={month} onChange={(e) => setMonth(Number(e.target.value))}>
            <option value={0}>of Jan, Apr, Jul, Oct</option>
            <option value={1}>of Feb, May, Aug, Nov</option>
            <option value={2}>of Mar, Jun, Sep, Dec</option>
          </select>
        )}
        <select aria-label="By when" value={time} onChange={(e) => setTime(e.target.value)}>
          {times.map((t) => (
            <option key={t} value={t}>
              by {clock(t)}
            </option>
          ))}
        </select>
      </div>
      <div className="profile-section">If it isn't done</div>
      <label className="check">
        <input type="checkbox" checked={remind} onChange={(e) => setRemind(e.target.checked)} />
        Remind them the next morning
      </label>
      <label className="check">
        <input type="checkbox" checked={tell} onChange={(e) => setTell(e.target.checked)} />
        <span>
          Tell me when it's{" "}
          <select className="duty-late" aria-label="Days late" value={lateDays} disabled={!tell} onChange={(e) => setLateDays(Number(e.target.value))}>
            {[...new Set([1, 2, 3, 7, lateDays])].sort((a, b) => a - b).map((n) => (
              <option key={n} value={n}>
                {n} day{n === 1 ? "" : "s"}
              </option>
            ))}
          </select>{" "}
          late
        </span>
      </label>
      <div className="profile-section">Who covers when they're away</div>
      <select aria-label="Who covers" value={cover} onChange={(e) => setCover(e.target.value)}>
        <option value="">Nobody</option>
        {people.filter((p) => p.id !== who).map(option)}
      </select>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        {old && (
          <button className={"btn rs-left " + (ending ? "red" : "link")} disabled={busy} onClick={() => (ending ? takeAway() : setEnding(true))}>
            {ending ? "Yes, take it away" : "Take it away"}
          </button>
        )}
        <button className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !who || (what === "custom" && !title.trim())} onClick={save}>
          {old ? "Save" : "Give this duty"}
        </button>
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ the person's side

export function MyDuties({ seeLog }: { seeLog: () => void }) {
  const mine = useDuties((s) => s.mine);
  return (
    <div className="staff-page">
      <h2>My duties</h2>
      {mine.map((d) => (
        <StaffRow
          key={d.id}
          tone={pill(d).tone}
          title={d.guild ? `${d.title} in ${d.guild.name}` : d.title}
          sub={join(`${cap(everyWords(d))} by ${clock(d.time)}`, d.from.id !== d.who.id && `from ${nameOf(d.from)}`, d.covering && (d.mine ? `covering for ${nameOf(d.who)}` : `${nameOf(d.covering)} is covering`), !!d.waiting && `${d.waiting} waiting`)}
        >
          <Pill d={d} />
          {d.mine && d.kind !== "custom" && (
            <button className="btn small primary" onClick={() => openDuty(d)}>
              Open
            </button>
          )}
          {d.can_mark && d.status !== "done" ? (
            <button className="btn small" onClick={() => openModal({ kind: "markDuty", duty: d })}>
              Mark done
            </button>
          ) : (
            d.can_skip &&
            d.kind !== "custom" &&
            d.status !== "done" && (
              <button className="btn small link" onClick={() => openModal({ kind: "markDuty", duty: d })}>
                Can't
              </button>
            )
          )}
        </StaffRow>
      ))}
      {!mine.length && <p className="muted staff-empty">You have no duties right now.</p>}
      <p className="muted small">The people above you can see when these are done. You can see everything the log says about you.</p>
      <button className="btn" onClick={seeLog}>
        See my log
      </button>
    </div>
  );
}

/** Mark one done by hand, or say you can't this time (all a duty that ticks itself off needs). */
export function MarkDuty({ duty }: { duty: Duty }) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const hand = duty.kind === "custom";
  const send = async (what: "done" | "cant") => {
    setBusy(true);
    setError("");
    try {
      await api(`/api/duties/${duty.id}/${what}`, { body: { note } });
      closeModal();
      dutiesChanged();
      const covers = duty.cover && !duty.covering;
      toast(what === "done" ? "Marked done" : covers ? `${nameOf(duty.cover)} covers this one` : "OK. The person above you will know.");
    } catch (e: any) {
      setError(e.message);
      setBusy(false);
    }
  };
  return (
    <div className="modal">
      <h2>{duty.title}</h2>
      <label>
        Add a note (if you want)
        <textarea rows={3} maxLength={300} value={note} onChange={(e) => setNote(e.target.value)} autoFocus />
      </label>
      {!hand && <p className="muted small">This one ticks itself off when nothing is left waiting.</p>}
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        {duty.can_skip && (
          <button className={"btn " + (hand ? "link" : "primary")} disabled={busy} onClick={() => send("cant")}>
            Can't do it this time
          </button>
        )}
        {hand && (
          <button className="btn primary" disabled={busy} onClick={() => send("done")}>
            Mark done
          </button>
        )}
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ history

interface Turn {
  due_at: number;
  state: "done" | "missed" | "skipped" | string;
  done_at: number | null;
  note: string;
  late: boolean;
  who: Who;
  done_by: Who | null;
}

export function DutyHistory({ id }: { id: string }) {
  const [h, setH] = useState<{ duty: Duty; turns: Turn[] } | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    api(`/api/duties/${id}/history`).then(setH).catch((e) => setError(e.message));
  }, [id]);
  const words = (t: Turn): [string, string] => (t.state === "done" ? [t.late ? "amber" : "green", t.late ? "Done late" : "Done"] : t.state === "missed" ? ["red", "Missed"] : ["gray", "Couldn't this time"]);
  return (
    <div className="modal duty-modal">
      <h2>{h?.duty.title || "History"}</h2>
      {h && <p className="muted small">{join(nameOf(h.duty.who), `${everyWords(h.duty)} by ${clock(h.duty.time)}`, h.duty.of_30 > 0 && `${h.duty.done_30} of ${h.duty.of_30} done in the last 30 days`)}</p>}
      {error && <div className="form-error">{error}</div>}
      <div className="duty-turns">
        {h?.turns.map((t, i) => {
          const [tone, what] = words(t);
          const by = t.done_by && t.done_by.id !== h.duty.who.id ? t.done_by : t.who.id !== h.duty.who.id ? t.who : null;
          return (
            <StaffRow key={i} tone={tone} title={what} sub={join(`due ${shortDay(t.due_at)}`, by && `by ${nameOf(by)}`, t.note && `“${t.note}”`)}>
              <span className="log-time">{t.done_at ? new Date(t.done_at).toLocaleString([], { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }) : ""}</span>
            </StaffRow>
          );
        })}
        {h && !h.turns.length && <p className="muted staff-empty">It hasn't come round yet.</p>}
      </div>
      <div className="modal-foot">
        <button className="btn primary" onClick={closeModal}>
          Close
        </button>
      </div>
    </div>
  );
}
