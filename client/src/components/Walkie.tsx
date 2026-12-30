// Walkie on screen: the button on Talk rows and in a chat, the hold-to-talk screen, what's
// coming in, and Settings → Walkie. The rest is walkie.ts.
import { useEffect, useRef, useState } from "react";
import { androidSend, isAndroidApp, onAndroid } from "../android";
import { fmtMs } from "../voicemsg";
import { closeTalk, hear, later, letGo, loadWalkie, openTalk, press, saveWalkie, stopWalkie, talkLevel, talkMs, morning7, useTalk, useWalkie, useWalkieIn, type KidWalkie, type WalkieChoice, type WalkieMute, type WalkiePrefs } from "../walkie";
import { useStore } from "../store";
import type { Channel, Message } from "../types";
import { Avatar, Icon, Toggle } from "./common";

const nameOf = (ch: Channel | undefined, me?: string) => (!ch ? "" : ch.kind === "party" ? ch.name : (ch.recipients?.find((r) => r.id !== me)?.display_name ?? "them"));

/** Hold it to talk, tap it for the big button. `down` puts the finger on it. */
function useHold(channelId: string) {
  const at = useRef<{ x: number; y: number; t: number } | null>(null);
  const [talking, setTalking] = useState(false);
  return {
    talking,
    onPointerDown: (e: React.PointerEvent) => {
      if (e.button > 0) return;
      e.stopPropagation();
      e.preventDefault();
      (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
      at.current = { x: e.clientX, y: e.clientY, t: Date.now() };
      setTalking(true);
      press(channelId);
    },
    onPointerMove: (e: React.PointerEvent) => {
      if (!at.current) return;
      const away = Math.hypot(e.clientX - at.current.x, e.clientY - at.current.y) > 110;
      if (useTalk.getState().away !== away) useTalk.setState({ away });
    },
    onPointerUp: (e: React.PointerEvent) => {
      if (!at.current) return;
      e.stopPropagation();
      const quick = Date.now() - at.current.t < 350;
      at.current = null;
      setTalking(false);
      letGo(quick || useTalk.getState().away); // a tap only opens the big button
    },
    onPointerCancel: () => {
      at.current = null;
      setTalking(false);
      letGo(true);
    },
    onContextMenu: (e: React.MouseEvent) => (e.preventDefault(), e.stopPropagation()),
    onClick: (e: React.MouseEvent) => e.stopPropagation(),
    // a keyboard holds it with Space or Enter
    onKeyDown: (e: React.KeyboardEvent) => {
      if ((e.key !== " " && e.key !== "Enter") || e.repeat) return;
      e.preventDefault();
      e.stopPropagation();
      press(channelId);
    },
    onKeyUp: (e: React.KeyboardEvent) => {
      if (e.key !== " " && e.key !== "Enter") return;
      e.preventDefault();
      letGo(false);
    },
  };
}

/** Can I talk to them over Walkie here? */
export const useReach = (channelId: string) => {
  const on = useStore((s) => !!s.config.walkie?.on);
  const reach = useWalkie((w) => w.reach[channelId]);
  return on && !!reach;
};

/** The Walkie button beside Call on a Talk row, and at the top of a DM or party. */
export function WalkieButton({ channelId, name, head }: { channelId: string; name: string; head?: boolean }) {
  const ok = useReach(channelId);
  const { talking, ...hold } = useHold(channelId);
  if (!ok) return null;
  return (
    <button type="button" className={(head ? "icon-btn wk-head" : "row-walkie") + (talking ? " on" : "")} title={`Walkie ${name}: hold and talk`} aria-label={`Walkie ${name}: hold and talk`} {...hold}>
      <Icon name="walkie" size={head ? 20 : 17} />
    </button>
  );
}

const SAID: Record<string, string> = { played: "Played out loud", heard: "Heard", rang: "Rang their phone", saved: "Saved for later" };

/** What became of one I sent: one line for a DM, a line each in a party. */
export function WalkieReceipts({ msg, big }: { msg: Message; big?: boolean }) {
  const users = useStore((s) => s.users);
  const [, tick] = useState(0);
  const fresh = Date.now() - msg.created_at < 12_000;
  useEffect(() => {
    if (!fresh) return;
    const t = setTimeout(() => tick((x) => x + 1), 12_500 - (Date.now() - msg.created_at));
    return () => clearTimeout(t);
  }, [fresh, msg.created_at]);
  const to = Object.entries(msg.voice?.walkie?.to ?? {});
  // no phone or app answered in a while: it waits for them, like the other saved ones
  const say = (st: string) => (st === "sent" ? (fresh ? "Sent" : SAID.saved) : SAID[st]);
  if (to.length === 1) return <span className={"wk-said" + (["heard", "played"].includes(to[0][1]) ? " ok" : "")}>{say(to[0][1])}</span>;
  return (
    <span className={"wk-said" + (big ? " wk-list" : "")}>
      {to.map(([id, st], i) => (
        <span key={id} className={st === "heard" || st === "played" ? "ok" : ""}>
          {!big && i > 0 && " · "}
          {users[id]?.display_name ?? "Someone"}: {say(st).toLowerCase()}
        </span>
      ))}
    </span>
  );
}

/** The screen while you hold the button, or after a tap on it: a face, a big button, and what
 *  became of the last one. */
export function WalkieTalk() {
  const { channelId, phase, away, urgent, sentId } = useTalk();
  const ch = useStore((s) => (channelId ? s.channels[channelId] : undefined));
  const me = useStore((s) => s.me?.id);
  const user = useStore((s) => (ch?.kind === "dm" ? s.users[ch.recipients?.find((r) => r.id !== me)?.id ?? ""] : undefined));
  const sent = useStore((s) => (channelId && sentId ? s.messages[channelId]?.find((m) => m.id === sentId) : undefined));
  const ok = useReach(channelId ?? "");
  const secs = useWalkie((w) => w.reach[channelId ?? ""] ?? 30);
  const hold = useHold(channelId ?? "");
  const [ms, setMs] = useState(0);
  const [bars, setBars] = useState<number[]>(() => Array(21).fill(0));
  useEffect(() => {
    if (phase !== "talking") return setBars(Array(21).fill(0));
    const t = setInterval(() => {
      setMs(talkMs());
      setBars((b) => [...b.slice(1), Math.min(1, talkLevel() * 2.5)]);
    }, 70);
    return () => clearInterval(t);
  }, [phase]);
  useEffect(() => {
    if (!channelId) return;
    const key = (e: KeyboardEvent) => e.key === "Escape" && closeTalk();
    const hide = () => document.visibilityState === "hidden" && letGo(true); // never record unseen
    window.addEventListener("keydown", key);
    document.addEventListener("visibilitychange", hide);
    // messages of a chat that isn't open aren't kept: load it, so what became of mine shows
    if (!useStore.getState().messages[channelId]) import("../api").then(({ api }) => api(`/api/channels/${channelId}/messages?limit=50`).then((l: Message[]) => useStore.getState().messages[channelId] || useStore.setState((s) => ({ messages: { ...s.messages, [channelId]: [...l].reverse() } }))).catch(() => {}));
    return () => {
      window.removeEventListener("keydown", key);
      document.removeEventListener("visibilitychange", hide);
    };
  }, [channelId]);
  if (!channelId || !ch) return null;
  const name = nameOf(ch, me);
  const talking = phase === "talking";
  const line = talking ? (away ? "Let go to throw it away" : "Talk now") : phase === "opening" ? "Opening the microphone…" : phase === "sending" ? "Sending…" : sent ? null : ok ? (ch.kind === "party" ? "Everyone here who has Walkie on hears it" : "Hold the button and talk") : "Walkie is off for them right now";
  return (
    <div className="call-screen wk-screen" role="dialog" aria-label={`Walkie ${name}`}>
      <button className="icon-btn wk-close" aria-label="Close" onClick={closeTalk}>
        <Icon name="x" size={22} />
      </button>
      <div className="call-card">
        {user ? <Avatar user={user} size={96} /> : <div className="avatar-fallback round party-av wk-party">{name.slice(0, 2).toUpperCase()}</div>}
        <div className="call-name">{name}</div>
        <div className={"wk-line" + (talking ? (away ? " bad" : " ok") : "")} aria-live="polite">
          {line ?? (sent && <WalkieReceipts msg={sent} big />)}
        </div>
        <div className="wk-bars" aria-hidden>
          {bars.map((b, i) => (
            <i key={i} style={{ height: `${Math.max(8, b * 100)}%` }} />
          ))}
        </div>
        <div className="wk-time">{talking ? `${fmtMs(ms)} of ${fmtMs(secs * 1000)}` : " "}</div>
        <button type="button" className={"wk-big" + (talking ? " on" : "") + (away ? " away" : "") + (urgent ? " urgent" : "")} disabled={!ok || phase === "sending"} aria-label={`Hold to talk to ${name}`} {...{ ...hold, talking: undefined }}>
          <Icon name={away ? "trash" : "walkie"} size={64} stroke={1.8} />
        </button>
        <b>{talking ? "Let go when you're done" : "Hold to talk"}</b>
        <span className="muted small">{talking ? "Slide away to throw it out" : "The microphone is only on while you hold it"}</span>
        <button type="button" className={"vrec-urgent" + (urgent ? " on" : "")} aria-pressed={urgent} onClick={() => useTalk.setState({ urgent: !urgent })}>
          {urgent ? "Urgent: gets through if they allow it" : "Mark urgent"}
        </button>
      </div>
    </div>
  );
}

/** What's coming in while the app is open (the Android app shows its own). */
export function WalkieIncoming() {
  const { waiting, playing } = useWalkieIn();
  const users = useStore((s) => s.users);
  const talk = useTalk((t) => t.channelId);
  if (!waiting.length && !playing) return null;
  const answer = (id: string) => (stopWalkie(), openTalk(id));
  return (
    <div className="wk-in" role="status">
      {playing && (
        <div className={"wk-card live" + (playing.urgent ? " urgent" : "")}>
          <Avatar user={users[playing.from]} size={40} />
          <span className="grow">
            <b>{playing.title}</b>
            <span className="wk-said ok">Talking now</span>
          </span>
          {playing.can_talk && talk !== playing.channel_id && (
            <button className="btn small green" onClick={() => answer(playing.channel_id)}>
              Answer
            </button>
          )}
          <button className="btn small" onClick={stopWalkie}>
            Stop
          </button>
        </div>
      )}
      {waiting.map((w) => (
        <div key={w.message_id} className={"wk-card" + (w.urgent ? " urgent" : "")}>
          <Avatar user={users[w.from]} size={40} />
          <span className="grow">
            <b>{w.title}</b>
            <span className="muted small">Walkie, {fmtMs(w.duration_ms)}</span>
          </span>
          <button className="btn small primary" onClick={() => hear(w)}>
            <Icon name="play" size={14} /> Play
          </button>
          <button className="icon-btn" aria-label="Later" title="Later (it's in Voicemail)" onClick={() => later(w.message_id)}>
            <Icon name="x" size={16} />
          </button>
        </div>
      ))}
    </div>
  );
}

// ---------------------------------------------------------------- settings

export function Seg<T extends string | number>({ v, of, set, label }: { v: T; of: [T, string][]; set: (v: T) => void; label: string }) {
  return (
    <div className="rs-seg" role="group" aria-label={label}>
      {of.map(([k, name]) => (
        <button type="button" key={String(k)} className={v === k ? "on" : ""} aria-pressed={v === k} onClick={() => v !== k && set(k)}>
          {name}
        </button>
      ))}
    </div>
  );
}

function Row({ title, desc, children }: { title: string; desc?: string; children: React.ReactNode }) {
  return (
    <div className="perm-row">
      <div>
        <div className="bold">{title}</div>
        {desc && <div className="muted small">{desc}</div>}
      </div>
      {children}
    </div>
  );
}

const DAY = ["S", "M", "T", "W", "T", "F", "S"];
const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const THEN: [WalkieMute["then"], string][] = [
  ["save", "Save silently"],
  ["ring", "Ring"],
  ["headphones", "Headphones only"],
];
const clock = (s: string) => {
  const [h, m] = s.split(":").map(Number);
  return new Date(2000, 0, 1, h, m).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
};
const daysLine = (d: number[]) => {
  const k = d.join("");
  return k === "0123456" ? "Every day" : k === "12345" ? "Monday to Friday" : k === "06" ? "Weekends" : d.map((x) => DAYS[x]).join(", ") || "No days";
};

function MuteEditor({ m, save, cancel, remove }: { m: WalkieMute; save: (m: WalkieMute) => void; cancel: () => void; remove?: () => void }) {
  const [e, setE] = useState(m);
  const set = (p: Partial<WalkieMute>) => setE({ ...e, ...p });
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
      <Seg label="During this time" v={e.then} of={THEN} set={(then) => set({ then })} />
      {e.start > e.end && <p className="muted small">Runs past midnight. The days are the ones it starts on.</p>}
      {e.start === e.end && <p className="muted small">The same time twice means the whole day.</p>}
      {!e.days.length && <p className="muted small">Pick at least one day.</p>}
      <div className="row gap">
        <button className="btn small primary" disabled={!e.days.length} onClick={() => save({ ...e, name: e.name.trim() || "Mute" })}>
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

/** The mute time it is now, if any (as the server works it out: the quietest one wins). */
function muteNow(list: WalkieMute[]): WalkieMute | undefined {
  const d = new Date();
  const day = d.getDay();
  const min = d.getHours() * 60 + d.getMinutes();
  const at = (s: string) => Number(s.slice(0, 2)) * 60 + Number(s.slice(3));
  const rank = { save: 0, ring: 1, headphones: 2 };
  return list
    .filter((m) => {
      const [a, z] = [at(m.start), at(m.end)];
      if (!m.on) return false;
      return a < z ? min >= a && min < z && m.days.includes(day) : (min >= a && m.days.includes(day)) || (min < z && m.days.includes((day + 6) % 7));
    })
    .sort((a, b) => rank[a.then] - rank[b.then])[0];
}

interface Phone {
  dnd?: boolean;
  battery?: boolean;
  full_screen?: boolean;
  /** on silent, vibrate or Do Not Disturb right now */
  quiet?: boolean;
}

/** What the Android app says about this phone. */
function usePhone(): Phone {
  const [p, setP] = useState<Phone>({});
  useEffect(() => {
    if (!isAndroidApp) return;
    const ask = () => androidSend("walkie-state");
    const off = onAndroid((m) => m.event === "walkie-state" && setP(m as any));
    ask();
    const back = () => document.visibilityState === "visible" && ask();
    document.addEventListener("visibilitychange", back);
    return () => {
      off();
      document.removeEventListener("visibilitychange", back);
    };
  }, []);
  return p;
}

/** Android: the three things only the phone's owner can allow. */
function PhoneWalkie({ p, through }: { p: Phone; through: boolean }) {
  const row = (ok: boolean | undefined, title: string, desc: string, what: string) => (
    <Row title={title} desc={desc}>
      {ok ? (
        <span className="green small bold">Allowed</span>
      ) : (
        <button className="btn small primary" onClick={() => androidSend("walkie-allow", { what })}>
          Allow
        </button>
      )}
    </Row>
  );
  return (
    <>
      <div className="profile-section">This phone</div>
      {row(p.battery, "Keep listening while the phone sleeps", "Without it, Android can hold messages back until you pick the phone up", "battery")}
      {row(p.full_screen, "Show on the lock screen", "So you can answer without unlocking", "full_screen")}
      {through && row(p.dnd, "Get through Do Not Disturb", "For the people you let through. In the next screen, turn on Override Do Not Disturb", "dnd")}
      {localStorage.getItem("llamble.notifications") === "off" && <p className="wk-warn small">Notifications are off in Llamble, so Walkie can't reach you while it's closed.</p>}
    </>
  );
}

/** What Walkie does this minute, and why, so it's never quiet without a reason on the page. */
function NowLine({ p, kid, phone, status, picked, loud, muted }: { p: WalkiePrefs; kid: boolean; phone: Phone; status: string; picked: number; loud: boolean; muted: boolean }) {
  const m = muteNow(p.mutes);
  const time = (t: number) => new Date(t).toLocaleString([], { weekday: "short", hour: "numeric", minute: "2-digit" });
  const [good, line]: [boolean, string] =
    !kid && !picked && p.others === "block"
      ? [false, "Nobody can reach you: everyone below is blocked."]
      : muted
        ? [false, `Silent until ${time(p.muted_until)}. Messages are saved in Voicemail.`]
        : p.mode === "silent"
          ? [false, "Silent until you turn it on. Messages are saved in Voicemail."]
          : status === "dnd"
            ? [false, "Your Llamble status is Do Not Disturb, so messages are saved in Voicemail."]
            : m?.then === "save"
              ? [false, `${m.name}: silent until ${clock(m.end)}. Messages are saved in Voicemail.`]
              : p.follow_phone && phone.quiet
                ? [false, "This phone is silenced, so messages are saved in Voicemail."]
                : m?.then === "ring"
                  ? [true, `${m.name}: rings instead of playing out loud until ${clock(m.end)}.`]
                  : p.headphones || m
                    ? [true, isAndroidApp ? "On. Without headphones it rings, and you tap to hear it." : "On. It rings here, and you tap to hear it."]
                    : [true, loud ? "On. It plays out loud from the ones you picked for that, and rings for the rest." : "On. It rings, and you tap to hear it. Nobody plays out loud unless you pick them."];
  const through = !kid && picked > 0 && !good && Object.values(p.places).some((c) => c.how !== "block" && c.through !== "never");
  return (
    <p className={"wk-now" + (good ? " ok" : "")} role="status">
      <b>Right now</b> {line}
      {through && " People you let through can still reach you."}
      {isAndroidApp && phone.battery === false && " Android may hold messages back while this phone sleeps: see This phone below."}
    </p>
  );
}

export function WalkieSettings() {
  const { prefs: p, kid, limit } = useWalkie();
  const channels = useStore((s) => s.channels);
  const users = useStore((s) => s.users);
  const me = useStore((s) => s.me);
  const on = useStore((s) => !!s.config.walkie?.on);
  const [editing, setEditing] = useState<number | null>(null);
  const [vol, setVol] = useState<number | null>(null);
  useEffect(loadWalkie, []);
  const reach = useWalkie((w) => w.reach);
  const status = useStore((s) => s.myStatus.status);
  const phone = usePhone();
  // a silence or a mute time can start or end while the page is open
  const [, redraw] = useState(0);
  useEffect(() => {
    const t = setInterval(() => redraw((n) => n + 1), 10_000);
    return () => clearInterval(t);
  }, []);
  if (!on) return <p className="muted">Walkie is turned off on this instance.</p>;
  if (!p) return <p className="muted">Loading…</p>;
  if (limit === "off")
    return (
      <div>
        <h2>Walkie</h2>
        <p className="muted">Walkie is turned off for your account. Ask whoever runs this instance.</p>
      </div>
    );
  const locked = !!me?.is_kid && !kid?.can_turn_off;
  const places = Object.values(channels)
    .filter((c) => (c.kind === "dm" && !c.recipients?.some((r) => r.is_bot && r.id !== me?.id)) || c.kind === "party")
    .sort((a, b) => Number(b.id in p.places) - Number(a.id in p.places) || (b.last_message_id ?? "").localeCompare(a.last_message_id ?? ""));
  const choice = (id: string): WalkieChoice => p.places[id] ?? { how: p.others, through: "never" };
  const pick = (id: string, c: Partial<WalkieChoice>) => {
    const was = p.places[id] ?? { how: p.others, through: "urgent" as const };
    saveWalkie({ places: { ...p.places, [id]: { ...was, ...c } } });
  };
  const mutes = (list: WalkieMute[]) => (setEditing(null), saveWalkie({ mutes: list }));
  const muted = p.mode === "on" && p.muted_until > Date.now();
  // Silent for a while is "on" with a time on it: it goes back on by itself
  const now = p.mode === "on" && muted ? "silent" : p.mode;
  const card = (mode: typeof p.mode, title: string, desc: string) => (
    <button type="button" className={"wk-mode" + (now === mode ? " on" : "")} aria-pressed={now === mode} onClick={() => now !== mode && saveWalkie({ mode, muted_until: 0 })}>
      <b>{title}</b>
      <span className="muted small">{desc}</span>
    </button>
  );
  return (
    <div className="wk-settings">
      <h2>Walkie</h2>
      <p className="muted small">Hold the Walkie button next to someone's name and talk. Their phone rings and they tap to hear you, or you play out loud if they picked you for that. Your microphone is only on while you hold the button.</p>
      {locked ? (
        <p className="wk-warn">{kid?.on ? "A parent turned Walkie on for you, and picks whose voice plays out loud. In quiet hours messages are saved in Voicemail." : "A parent hasn't turned Walkie on for you."}</p>
      ) : (
        <>
          <div id="walkie-modes">
          {card("on", "On", "How everyone starts. It rings and you tap to hear it, and you pick below who plays out loud by themselves")}
          {card("silent", "Silent", muted && now === "silent" ? `Until ${new Date(p.muted_until).toLocaleString([], { weekday: "short", hour: "numeric", minute: "2-digit" })}, then back on. Messages are saved in Voicemail` : "Messages are saved in Voicemail")}
          {now === "silent" && (
            <div className="wk-for" role="group" aria-label="Silent for how long">
              {(
                [
                  ["1 hour", () => Date.now() + 3_600_000],
                  ["4 hours", () => Date.now() + 4 * 3_600_000],
                  ["Until morning, 7 AM", morning7],
                ] as [string, () => number][]
              ).map(([t, until]) => (
                <button key={t} type="button" className="btn small" onClick={() => saveWalkie({ mode: "on", muted_until: until() })}>
                  {t}
                </button>
              ))}
              <button type="button" className={"btn small" + (muted ? "" : " primary")} aria-pressed={!muted} onClick={() => saveWalkie({ mode: "silent", muted_until: 0 })}>
                Until I turn it on
              </button>
            </div>
          )}
          {card("off", "Off", "Nobody can Walkie you, and you can't Walkie them")}
          </div>
        </>
      )}
      {now !== "off" && !locked && <NowLine {...{ p, kid: !!me?.is_kid, phone, status, picked: places.filter((c) => choice(c.id).how !== "block").length, loud: places.some((c) => choice(c.id).how === "loud"), muted }} />}
      {limit === "listen" && <p className="wk-warn">You can hear Walkie messages. Talking over Walkie is turned off for your account.</p>}
      {(p.mode !== "off" || locked) && (
        <>
          {!locked && (
            <>
              <div className="profile-section" id="walkie-people">Who can Walkie you</div>
              {me?.is_kid ? (
                <p className="muted small">A parent picks who can, and whose voice plays out loud.</p>
              ) : (
                <p className="muted small">Ring: you hear the Walkie sound, and tap to hear them. Gets through: they can reach you even when Walkie is Silent, at a mute time, or when your phone is silenced.</p>
              )}
              {!me?.is_kid && !places.length && <p className="muted small">Your DMs and parties show up here. Start one with someone first.</p>}
              {!me?.is_kid && places.map((c) => {
                const v = choice(c.id);
                const u = c.kind === "dm" ? users[c.recipients?.find((r) => r.id !== me?.id)?.id ?? ""] : undefined;
                const name = nameOf(c, me?.id);
                return (
                  <div key={c.id} className="wk-who">
                    {u ? <Avatar user={u} size={36} /> : <div className="avatar-fallback round party-av">{name.slice(0, 2).toUpperCase()}</div>}
                    <span className="grow wk-name">
                      <b className="ellipsis">{name}</b>
                      <span className="muted small">{v.how !== "block" && limit !== "listen" && !reach[c.id] ? (c.kind === "dm" ? "You can't Walkie them. They turned it off, or don't take it from you" : "Nobody else here takes Walkie messages in this party") : c.kind === "dm" ? "Direct message" : `Party of ${c.recipients?.length ?? 0}`}</span>
                    </span>
                    <Seg
                      label={`${name} can`}
                      v={v.how}
                      of={[
                        ["loud", "Out loud"],
                        ["ring", "Ring"],
                        ["block", "Block"],
                      ]}
                      set={(how) => pick(c.id, { how })}
                    />
                    {v.how !== "block" && (
                      <label className="wk-through" data-tour="walkie-through">
                        Gets through
                        <select value={v.through} onChange={(e) => pick(c.id, { through: e.target.value as WalkieChoice["through"] })}>
                          <option value="never">Never</option>
                          <option value="urgent">When it's urgent</option>
                          <option value="always">Always</option>
                        </select>
                      </label>
                    )}
                  </div>
                );
              })}
              {!me?.is_kid && <Row title="Everyone else" desc="People and parties you haven't picked, and new ones">
                <Seg
                  label="Everyone else can"
                  v={p.others}
                  of={[
                    ["ring", "Ring"],
                    ["block", "Block"],
                  ]}
                  set={(others) => saveWalkie({ others })}
                />
              </Row>}
              <div className="profile-section" id="walkie-mutes">Mute times</div>
              {p.mutes.map((m, i) =>
                editing === i ? (
                  <MuteEditor key={i} m={m} save={(x) => mutes(p.mutes.map((y, j) => (j === i ? x : y)))} cancel={() => setEditing(null)} remove={() => mutes(p.mutes.filter((_, j) => j !== i))} />
                ) : (
                  <Row key={i} title={m.name || "Mute"} desc={`${daysLine(m.days)}, ${m.start === m.end ? "all day" : `${clock(m.start)} to ${clock(m.end)}`}. ${THEN.find(([k]) => k === m.then)![1]}`}>
                    <span className="row gap-s">
                      <button style={{ marginRight: 10 }} className="btn small" onClick={() => setEditing(i)}>
                        Edit
                      </button>
                      <Toggle on={m.on} onChange={(v) => mutes(p.mutes.map((y, j) => (j === i ? { ...y, on: v } : y)))} />
                    </span>
                  </Row>
                ),
              )}
              {editing === -1 ? (
                <MuteEditor m={{ name: "Nights", on: true, days: [0, 1, 2, 3, 4, 5, 6], start: "22:00", end: "07:00", then: "save" }} save={(x) => mutes([...p.mutes, x])} cancel={() => setEditing(null)} />
              ) : (
                <button className="btn small wk-add" onClick={() => setEditing(-1)}>
                  + Add a mute time
                </button>
              )}
            </>
          )}
          {isAndroidApp && <PhoneWalkie p={phone} through={locked || Object.values(p.places).some((c) => c.how !== "block" && c.through !== "never")} />}
          <div className="profile-section">Always</div>
          <Row title="Follow the phone" desc="On silent, vibrate or Do Not Disturb it's saved, not played">
            <Toggle on={p.follow_phone} onChange={(follow_phone) => saveWalkie({ follow_phone })} />
          </Row>
          <Row title="Wait while I'm on a call" desc="Messages are saved. The ones that get through ring instead of talking over the call">
            <Toggle on={p.wait_call} onChange={(wait_call) => saveWalkie({ wait_call })} />
          </Row>
          <Row title="Headphones only" desc="Never out of the speaker, not even urgent ones: without headphones it rings. On a computer it always rings">
            <Toggle on={p.headphones} onChange={(headphones) => saveWalkie({ headphones })} />
          </Row>
          <Row title="Loudest it can get" desc="The ones that get through a silenced phone play at full volume">
            <span className="wk-vol">
              <input
                type="range"
                min={10}
                max={100}
                step={5}
                aria-label="Loudest it can get"
                value={vol ?? p.volume}
                onChange={(e) => setVol(Number(e.target.value))}
                onPointerUp={() => vol !== null && (saveWalkie({ volume: vol }), setVol(null))}
                onKeyUp={() => vol !== null && (saveWalkie({ volume: vol }), setVol(null))}
              />
              <b>{vol ?? p.volume}%</b>
            </span>
          </Row>
          <Row title="Longest message" desc="A longer one, in a party, rings instead">
            <select value={p.max_secs} aria-label="Longest message" onChange={(e) => saveWalkie({ max_secs: Number(e.target.value) })}>
              {[10, 20, 30, 60, 120].map((s) => (
                <option key={s} value={s}>
                  {s < 60 ? `${s} seconds` : s === 60 ? "1 minute" : "2 minutes"}
                </option>
              ))}
            </select>
          </Row>
          <Row title="In a row from one person" desc="After that they're saved, until you answer. Urgent ones don't count">
            <select value={p.in_a_row} aria-label="In a row from one person" onChange={(e) => saveWalkie({ in_a_row: Number(e.target.value) })}>
              {[1, 2, 3, 5, 10, 0].map((s) => (
                <option key={s} value={s}>
                  {s || "No limit"}
                </option>
              ))}
            </select>
          </Row>
        </>
      )}
    </div>
  );
}

/** Family → a kid: what a parent decides about Walkie. */
export function KidWalkieRows({ w, set, name }: { w: KidWalkie; set: (w: KidWalkie) => void; name: string }) {
  const on = useStore((s) => !!s.config.walkie?.on);
  if (!on) return null;
  const ch = (p: Partial<KidWalkie>) => set({ ...w, ...p });
  return (
    <>
      <Row title="Walkie" desc={`Hold to talk, and it plays on ${name}'s phone. People you haven't approved can't use it.`}>
        <Toggle on={w.on} onChange={(v) => ch({ on: v })} />
      </Row>
      {w.on && (
        <div className="sub-row wk-kid">
          <Row title="Plays out loud by itself for" desc="Everyone else you approved rings, and they tap to hear it">
            <select value={w.loud} aria-label="Plays out loud by itself for" onChange={(e) => ch({ loud: e.target.value as KidWalkie["loud"] })}>
              <option value="parents">Parents</option>
              <option value="family">Parents, brothers and sisters</option>
              <option value="approved">Everyone you approved</option>
              <option value="none">Nobody</option>
            </select>
          </Row>
          <Row title="Parents always get through" desc={`In quiet hours and when the phone is silenced. ${name} can answer a parent over Walkie then too`}>
            <Toggle on={w.parents_through} onChange={(v) => ch({ parents_through: v })} />
          </Row>
          <Row title={`${name} can turn it off`} desc="Off: only a parent can">
            <Toggle on={w.can_turn_off} onChange={(v) => ch({ can_turn_off: v })} />
          </Row>
        </div>
      )}
    </>
  );
}
