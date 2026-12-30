// What's new on screen: the card after an update, Settings → What's new, and "Show me", which
// points at the real thing. The rest is whatsnew.ts.
import { useEffect, useRef, useState } from "react";
import { useCalls } from "../calls";
import { useGames } from "../gamehub";
import { Markdown } from "../markdown";
import { useIsPhone } from "../phone";
import { currentChannelId, useStore } from "../store";
import { useTour } from "../tutorial";
import { useUI } from "../ui";
import { useVoice } from "../voice";
import { useTalk } from "../walkie";
import { endGuide, go, markSeen, noteText, setCards, showMe, useFreshNotes, useGuide, useMyNotes, useWhatsNew, type Note } from "../whatsnew";
import { Icon, Toggle } from "./common";
import { GuideCard, sectionRect } from "./Tutorial";

export const NoteIcon = ({ n }: { n: Note }) => <span className="wn-icon">{/^\w+$/.test(n.icon) ? <Icon name={n.icon} size={19} /> : n.icon}</span>;

/** In the middle of something: a call, a game, the tutorial, setup, or any window. */
function useBusy() {
  const voice = useVoice((v) => !!v.channelId);
  const call = useCalls((c) => !!(c.incoming || c.outgoing || c.answering || c.noAnswer || c.missedSome || c.missed || c.keepParty));
  const game = useGames((g) => !!(g.frame || g.lobby));
  const tour = useTour((t) => t.active);
  const guide = useGuide((g) => !!g.note);
  const talk = useTalk((t) => !!t.channelId);
  const ui = useUI((u) => !!(u.modals.length || u.menu || u.lightbox || u.selecting));
  const setup = useStore((s) => !!s.setup && s.setup.step !== "done");
  return voice || call || game || tour || guide || talk || ui || setup;
}

export function WhatsNewCard() {
  const notes = useFreshNotes();
  const on = useWhatsNew((s) => !!s.w?.cards);
  const busy = useBusy();
  const phone = useIsPhone();
  const inChat = useStore((s) => !!currentChannelId(s));
  const main = useStore((s) => s.mobileMain);
  // a phone's card covers the bottom, where a chat's message box is: wait until they leave it
  const wait = !on || busy || !notes.length || (phone && inChat && main);
  const [show, setShow] = useState(false);
  useEffect(() => {
    if (wait) return setShow(false);
    const t = setTimeout(() => setShow(true), 1500);
    return () => clearTimeout(t);
  }, [wait]);
  if (!show || wait) return null;
  const done = () => markSeen(notes.map((n) => n.id));
  const one = notes.length === 1 ? notes[0] : null;
  const some = notes.length > 5 ? notes.slice(0, 4) : notes;
  return (
    <div className={"wn-card" + (phone ? " phone" : "") + (inChat ? " in-chat" : "")} role="region" aria-label="What's new">
      <div className="row center-v">
        <span className="wn-kicker grow">What's new</span>
        <button className="icon-btn tiny" title="Close" aria-label="Close" onClick={done}>
          <Icon name="x" size={14} />
        </button>
      </div>
      {one ? (
        <>
          <Picture n={one} />
          <h3>{one.headline}</h3>
          {noteText(one).map((t) => (
            <p key={t}>
              <Markdown text={t} guildId={null} />
            </p>
          ))}
        </>
      ) : (
        <>
          <h3>{notes.length} new things since you were last here</h3>
          {some.map((n) => (
            <div key={n.id} className="wn-row">
              <NoteIcon n={n} />
              <span className="grow">
                <b>{n.title}</b> <For n={n} />
                <small>{n.short}</small>
              </span>
              <button className="btn small" onClick={() => showMe(n)}>
                Show me
              </button>
            </div>
          ))}
          {notes.length > some.length && <p className="muted small">The rest are in Settings, What's new.</p>}
        </>
      )}
      <div className="wn-foot">
        <button className={"btn" + (one ? "" : " primary")} onClick={done}>
          Got it
        </button>
        {one && (
          <button className="btn primary" onClick={() => showMe(one)}>
            Show me
          </button>
        )}
      </div>
    </div>
  );
}

const For = ({ n }: { n: Note }) => (n.who ? <span className="wn-for">{{ master: "Instance owner", admin: "Instance admins", server: "Server admins" }[n.who]}</span> : null);

/** Walkie gets a small drawing of what it does; other notes their icon. */
function Picture({ n }: { n: Note }) {
  if (n.id !== "walkie") return null;
  return (
    <div className="wn-pic" aria-hidden>
      <span className="wn-hold">
        <Icon name="walkie" size={28} />
      </span>
      <i />
      <i />
      <i />
      <span className="wn-phone">
        <Icon name="bell" size={18} />
      </span>
    </div>
  );
}

/** Settings → What's new. */
export function WhatsNewPage() {
  const notes = useMyNotes();
  const freshNow = useFreshNotes();
  const w = useWhatsNew((s) => s.w);
  // looking at the page is seeing them; they stay marked New until it's closed
  const [marked, setMarked] = useState<string[]>([]);
  const ids = freshNow.map((n) => n.id).join();
  useEffect(() => {
    if (!ids) return;
    setMarked((m) => [...m, ...ids.split(",")]);
    markSeen(ids.split(","));
  }, [ids]);
  if (!w) return <p className="muted">Nothing here yet.</p>;
  const month = (n: Note) => new Date(w.notes[n.id].at).toLocaleDateString([], { month: "long", year: "numeric" });
  return (
    <div className="wn-page">
      <h2>What's new</h2>
      <p className="muted small">What changed in Llamble, newest first. Show me takes you there and points at what it does.</p>
      <div className="perm-row">
        <div>
          <div className="bold">Show me new things when Llamble updates</div>
          <div className="muted small">A small card, once, never during a call or a game. Off: they wait here</div>
        </div>
        <Toggle on={w.cards} onChange={setCards} />
      </div>
      {notes.map((n, i) => (
        <div key={n.id}>
          {(!i || month(n) !== month(notes[i - 1])) && <div className="profile-section">{month(n)}</div>}
          <div className="wn-row">
            <NoteIcon n={n} />
            <span className="grow">
              <b>{n.title}</b> {marked.includes(n.id) && <span className="wn-new">New</span>} <For n={n} />
              <small>{n.short}</small>
              <small className="wn-when">{new Date(w.notes[n.id].at).toLocaleDateString([], { month: "short", day: "numeric" })}</small>
            </span>
            <button className="btn small" onClick={() => showMe(n)}>
              Show me
            </button>
          </div>
        </div>
      ))}
    </div>
  );
}

/** "Show me": a spotlight on the real thing, and a card that says what it does. */
export function NoteGuide() {
  const { note, index, dir } = useGuide();
  const phone = useIsPhone();
  const menuOpen = useUI((u) => !!u.menu);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const stop = note?.stops[index];
  const latest = useRef({ note, index, dir });
  latest.current = { note, index, dir };

  useEffect(() => {
    setRect(null);
    if (!note || !stop) return;
    let found = false;
    let gone = 0;
    const look = () => {
      const el = [...document.querySelectorAll<HTMLElement>(stop.at)].find((e) => e.getBoundingClientRect().height > 0);
      if (el) {
        gone = 0;
        if (!found) {
          found = true;
          bring(el);
        }
        return setRect(sectionRect(el));
      }
      // not on this person's page: on to the next one. It was there and they closed the page
      // (or went somewhere else): they've had enough.
      if (++gone < (found ? 5 : 12)) return;
      const c = latest.current;
      if (found) return endGuide();
      const next = c.index + c.dir;
      if (c.note && next >= 0) go(c.note, next, c.dir);
      else endGuide();
    };
    look();
    const t = setInterval(look, 150);
    return () => clearInterval(t);
  }, [note, index]);

  // Escape ends the tour, and leaves them on the page it opened
  useEffect(() => {
    if (!note) return;
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      e.preventDefault();
      endGuide();
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [!!note]);

  if (!note || !stop || !rect) return null;
  const last = index === note.stops.length - 1;
  return (
    <GuideCard rect={rect} phone={phone} aside={menuOpen} id={note.id + index}>
      <div className="tut-top">
        <span className="tut-count">
          {note.title}
          {note.stops.length > 1 && ` · ${index + 1} of ${note.stops.length}`}
        </span>
        <button className="icon-btn tiny" title="Close" aria-label="Close" onClick={endGuide}>
          <Icon name="x" size={14} />
        </button>
      </div>
      <h3>{stop.title}</h3>
      <p>{stop.text}</p>
      <div className="tut-buttons">
        {index > 0 && (
          <button className="btn small" onClick={() => go(note, index - 1, -1)}>
            Back
          </button>
        )}
        <button className="btn small primary" onClick={() => (last ? endGuide() : go(note, index + 1, 1))}>
          {last ? "Done" : "Next"}
        </button>
      </div>
    </GuideCard>
  );
}

/** Scroll it into view: in the middle, or from its top when it's long. */
function bring(el: HTMLElement) {
  const r = sectionRect(el);
  el.scrollIntoView({ block: r.height > window.innerHeight * 0.4 ? "start" : "center" });
}

/** The dot on the settings gear: something new they haven't looked at. */
export function WhatsNewDot() {
  return useFreshNotes().length ? <span className="wn-dot" title="Something new" /> : null;
}
