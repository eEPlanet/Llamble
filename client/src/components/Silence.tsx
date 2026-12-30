// The bell next to your name, its popup, the bar while something is silenced, and
// Settings, Silence. What it does is silence.ts and the server's silence.rs.
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { isAndroidApp } from "../android";
import { useFeature } from "../features";
import { ALL, capital, clock, morning7, names, saveSilence, silence, unsilence, useNow, useSilence, when, type Now, type QuietTime, type Through, type WalkieQuiet, type What } from "../silence";
import { useStore } from "../store";
import { openModal } from "../ui";
import { Avatar, Icon, Toggle } from "./common";
import { nameOf, PhoneThrough, Row, Seg } from "./Walkie";

/** What there is to silence on this instance. */
function useHas() {
  const calls = useFeature("calls");
  const walkie = useStore((s) => !!s.config.walkie?.on);
  return { calls, walkie };
}
const howLong = (n: Now) => (n.why === "status" ? "Your status is Do Not Disturb" : `${n.why === "time" ? n.name + ": until " : "Until "}${n.until ? when(n.until) : "you turn it off"}`);
/** Under my name, in place of "Online". */
export const silencedLine = (n: Now) => (n.until ? `Silenced to ${when(n.until)}` : "Silenced");

function Ticks({ w, set }: { w: What; set: (w: What) => void }) {
  const has = useHas();
  const tick = (on: boolean, title: string, desc: string, flip: What) => (
    <label className="sil-tick">
      <input type="checkbox" checked={on} onChange={() => set(flip)} />
      <span>
        <b>{title}</b>
        <span className="muted small">{desc}</span>
      </span>
    </label>
  );
  return (
    <div className="sil-ticks">
      {has.calls && tick(w.calls, "Calls", "They show as missed calls", { ...w, calls: !w.calls })}
      {has.walkie && tick(w.walkie !== "no", "Walkie", w.walkie === "ring" ? "Rings, never out loud" : w.walkie === "headphones" ? "Out loud only through headphones" : "Saved in Voicemail", { ...w, walkie: w.walkie === "no" ? "save" : "no" })}
      {tick(w.messages, "Messages", "No sound or pop-up", { ...w, messages: !w.messages })}
      {tick(w.other, "Other sounds", "People joining and leaving, apps, duties", { ...w, other: !w.other })}
    </div>
  );
}

const LONG: [string, () => number][] = [
  ["1 hour", () => Date.now() + 3_600_000],
  ["4 hours", () => Date.now() + 4 * 3_600_000],
  ["Until morning", morning7],
  ["Until I turn it off", () => -1],
];

export function SilenceBell() {
  const now = useNow();
  const [at, setAt] = useState<DOMRect | null>(null);
  return (
    <>
      <button className={"icon-btn sil-bell" + (now.why ? " on" : "")} aria-label="Silence" aria-haspopup="dialog" aria-expanded={!!at} title={now.why ? "Something is silenced" : "Silence calls, messages and more"} onClick={(e) => setAt(e.currentTarget.getBoundingClientRect())}>
        <Icon name={now.why ? "bellOff" : "bell"} size={18} />
      </button>
      {at && createPortal(<Popup at={at} now={now} close={() => setAt(null)} />, document.body)}
    </>
  );
}

function Popup({ at, now, close }: { at: DOMRect; now: Now; close: () => void }) {
  const has = useHas();
  const saved = useSilence((s) => s.p.pick);
  const [open, setOpen] = useState(false);
  const [pick, setPick] = useState(saved);
  const [long, setLong] = useState(0);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const back = document.activeElement as HTMLElement | null;
    box.current?.focus();
    const key = (e: KeyboardEvent) => e.key === "Escape" && (e.stopPropagation(), close());
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("keydown", key, true);
      back?.focus?.();
    };
  }, []);
  const go = (w: What) => (silence(w, LONG[long][1](), open), close());
  // (what's turned off on this instance can't be ticked, so it doesn't count as a pick)
  const some = names(pick, has);
  return (
    <div className="sil-back" onClick={close}>
      <div className="sil-pop" ref={box} tabIndex={-1} role="dialog" aria-modal="true" aria-label="Silence" style={{ "--x": `${Math.min(at.left, window.innerWidth - 340)}px`, "--y": `${window.innerHeight - at.top + 8}px` } as React.CSSProperties} onClick={(e) => e.stopPropagation()}>
        <div className="sil-head">
          <b>Silence</b>
          <button className="icon-btn" title="Quiet times, and who gets through" aria-label="Silence settings" onClick={() => (close(), openModal({ kind: "userSettings", tab: "silence" }))}>
            <Icon name="gear" size={18} />
          </button>
        </div>
        {now.why && (
          <div className="sil-is">
            <span className="grow">
              <b>{capital(names(now.what, has))} silenced</b>
              <span className="muted small">{howLong(now)}</span>
            </span>
            <button className="btn small" onClick={() => (unsilence(), close())}>
              Turn off
            </button>
          </div>
        )}
        <div className="sil-long" role="group" aria-label="For how long">
          {LONG.map(([t], i) => (
            <button key={t} type="button" className={i === long ? "on" : ""} aria-pressed={i === long} onClick={() => setLong(i)}>
              {t}
            </button>
          ))}
        </div>
        {!open && (
          <button className="btn primary sil-go" onClick={() => go(ALL)}>
            <Icon name="bellOff" size={18} /> Silence all
          </button>
        )}
        <button type="button" className="sil-more" aria-expanded={open} onClick={() => setOpen(!open)}>
          Choose what to silence
          <span className={"sil-chev" + (open ? " up" : "")}>
            <Icon name="chevron" size={18} />
          </span>
        </button>
        {open && (
          <>
            <Ticks w={pick} set={setPick} />
            <p className="muted small">People you let through can still reach you. Alarms you set still go off.</p>
            <button className="btn primary sil-go" disabled={some === "nothing"} onClick={() => go(pick)}>
              <Icon name="bellOff" size={18} /> Silence {some}
            </button>
          </>
        )}
      </div>
    </div>
  );
}

/** While something is silenced: what, until when, and a way out. */
export function SilenceBar() {
  const now = useNow();
  const has = useHas();
  if (!now.why) return null;
  return (
    <div className="sil-bar" role="status">
      <span className="grow">
        <b>{capital(names(now.what, has))} silenced</b>
        <span className="muted small">{howLong(now)}</span>
      </span>
      <button className="btn small" onClick={() => unsilence()}>
        Turn off
      </button>
    </div>
  );
}

// ---------------------------------------------------------------- settings

const DAY = ["S", "M", "T", "W", "T", "F", "S"];
const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const daysLine = (d: number[]) => {
  const k = d.join("");
  return k === "0123456" ? "Every day" : k === "12345" ? "Monday to Friday" : k === "06" ? "Weekends" : d.map((x) => DAYS[x]).join(", ") || "No days";
};
const HOW: Partial<Record<WalkieQuiet, string>> = { ring: "Walkie only rings", headphones: "Walkie through headphones only" };
function whatLine(w: What, has: { calls: boolean; walkie: boolean }) {
  const soft = has.walkie ? HOW[w.walkie] : undefined;
  if (!soft) return capital(names(w, has));
  const rest = names({ ...w, walkie: "no" }, has);
  return (rest === "nothing" ? "" : capital(rest) + ". ") + soft;
}

function TimeEditor({ t, save, cancel, remove }: { t: QuietTime; save: (t: QuietTime) => void; cancel: () => void; remove?: () => void }) {
  const [e, setE] = useState(t);
  const has = useHas();
  const set = (p: Partial<QuietTime>) => setE({ ...e, ...p });
  const nothing = names(e.what, has) === "nothing";
  return (
    <div className="wk-edit">
      <label>
        Name
        <input value={e.name} maxLength={40} onChange={(x) => set({ name: x.target.value })} />
      </label>
      <div className="wk-days" role="group" aria-label="Days it starts on">
        {DAY.map((d, i) => (
          <button type="button" key={i} className={e.days.includes(i) ? "on" : ""} aria-label={DAYS[i]} aria-pressed={e.days.includes(i)} onClick={() => set({ days: e.days.includes(i) ? e.days.filter((x) => x !== i) : [...e.days, i].sort() })}>
            {d}
          </button>
        ))}
      </div>
      <div className="wk-times">
        <label>
          From
          <input type="time" value={e.start} onChange={(x) => x.target.value && set({ start: x.target.value })} />
        </label>
        <label>
          To
          <input type="time" value={e.end} onChange={(x) => x.target.value && set({ end: x.target.value })} />
        </label>
      </div>
      <Ticks w={e.what} set={(what) => set({ what })} />
      {has.walkie && e.what.walkie !== "no" && (
        <div className="sil-wk">
          <span className="small">Walkie then:</span>
        <Seg
          label="What Walkie does then"
          v={e.what.walkie}
          of={[
            ["save", "Save silently"],
            ["ring", "Only ring"],
            ["headphones", "Headphones only"],
          ]}
          set={(walkie: WalkieQuiet) => set({ what: { ...e.what, walkie } })}
        />
        </div>
      )}
      {e.start > e.end && <p className="muted small">Runs past midnight. The days are the ones it starts on.</p>}
      {e.start === e.end && <p className="muted small">The same time twice means the whole day.</p>}
      {!e.days.length && <p className="muted small">Pick at least one day.</p>}
      {nothing && <p className="muted small">Pick at least one thing to silence.</p>}
      <div className="row gap">
        <button className="btn small primary" disabled={!e.days.length || nothing} onClick={() => save({ ...e, name: e.name.trim() || "Quiet" })}>
          Save
        </button>
        <button className="btn small" onClick={cancel}>
          Cancel
        </button>
        {remove && (
          <button className="btn small danger" onClick={remove}>
            Delete
          </button>
        )}
      </div>
    </div>
  );
}

export function SilenceSettings() {
  const p = useSilence((s) => s.p);
  const has = useHas();
  const now = useNow();
  const channels = useStore((s) => s.channels);
  const users = useStore((s) => s.users);
  const me = useStore((s) => s.me);
  const [editing, setEditing] = useState<number | null>(null);
  // (changing the times also forgets that one was turned off for today)
  const times = (list: QuietTime[]) => (setEditing(null), saveSilence({ times: list, skip: 0 }));
  const places = Object.values(channels)
    .filter((c) => (c.kind === "dm" && !c.recipients?.some((r) => r.is_bot && r.id !== me?.id)) || c.kind === "party")
    .sort((a, b) => Number(b.id in p.through) - Number(a.id in p.through) || (b.last_message_id ?? "").localeCompare(a.last_message_id ?? ""));
  const pick = (v: Through, set: (t: Through) => void, label: string) => (
    <select value={v} aria-label={label} onChange={(e) => set(e.target.value as Through)}>
      <option value="never">Never</option>
      <option value="urgent">When it's urgent</option>
      <option value="always">Always</option>
    </select>
  );
  return (
    <div className="wk-settings sil-settings">
      <h2>Silence</h2>
      <p className="muted small">Tap the bell next to your name to silence everything, or just some things, for a while. What you silence isn't lost: calls show as missed, and messages wait for you.</p>
      <p className={"wk-now" + (now.why ? "" : " ok")} role="status">
        <b>Right now</b> {now.why ? `${capital(names(now.what, has))} silenced. ${howLong(now)}.` : "Nothing is silenced."}
      </p>
      {now.why && (
        <button className="btn small" style={{ marginTop: 8 }} onClick={() => unsilence()}>
          Turn off
        </button>
      )}
      <div className="profile-section" id="silence-times">
        Quiet times
      </div>
      {p.times.map((t, i) =>
        editing === i ? (
          <TimeEditor key={i} t={t} save={(x) => times(p.times.map((y, j) => (j === i ? x : y)))} cancel={() => setEditing(null)} remove={() => times(p.times.filter((_, j) => j !== i))} />
        ) : (
          <Row key={i} title={t.name} desc={`${daysLine(t.days)}, ${t.start === t.end ? "all day" : `${clock(t.start)} to ${clock(t.end)}`}. ${whatLine(t.what, has)}`}>
            <span className="row" style={{ gap: 10 }}>
              <button className="btn small" onClick={() => setEditing(i)}>
                Edit
              </button>
              <Toggle on={t.on} onChange={(on) => times(p.times.map((y, j) => (j === i ? { ...y, on } : y)))} />
            </span>
          </Row>
        ),
      )}
      {editing === -1 ? (
        <TimeEditor t={{ name: "Nights", on: true, days: [0, 1, 2, 3, 4, 5, 6], start: "22:00", end: "07:00", what: { ...ALL, other: false } }} save={(x) => times([...p.times, x])} cancel={() => setEditing(null)} />
      ) : (
        <button className="btn small wk-add" onClick={() => setEditing(-1)}>
          + Add a quiet time
        </button>
      )}
      {(has.calls || has.walkie) && (
        <>
          <div className="profile-section" id="silence-through">
            Who still gets through
          </div>
          <p className="muted small">
            Their {[has.calls && "calls", has.walkie && "Walkie"].filter(Boolean).join(" and ")} reach you while silenced here, and when your phone itself is on silent.
            {me?.is_kid && " A parent's calls always reach you."}
          </p>
          {places.map((c) => {
            const u = c.kind === "dm" ? users[c.recipients?.find((r) => r.id !== me?.id)?.id ?? ""] : undefined;
            const name = nameOf(c, me?.id);
            return (
              <div key={c.id} className="wk-who">
                {u ? <Avatar user={u} size={36} /> : <div className="avatar-fallback round party-av">{name.slice(0, 2).toUpperCase()}</div>}
                <span className="grow wk-name">
                  <b className="ellipsis">{name}</b>
                  <span className="muted small">{c.kind === "dm" ? "Direct message" : `Party of ${c.recipients?.length ?? 0}`}</span>
                </span>
                {pick(p.through[c.id] ?? p.others, (t) => saveSilence({ through: { ...p.through, [c.id]: t } }), `${name} gets through`)}
              </div>
            );
          })}
          <Row title="Everyone else" desc="People and parties you haven't picked, and new ones">
            {pick(p.others, (others) => saveSilence({ others }), "Everyone else gets through")}
          </Row>
          {isAndroidApp && <PhoneThrough on={p.others !== "never" || Object.values(p.through).some((t) => t !== "never")} />}
        </>
      )}
      <p className="muted small" style={{ marginTop: 16 }}>
        Do Not Disturb, in the menu on your name, silences everything until you change it.
      </p>
    </div>
  );
}
