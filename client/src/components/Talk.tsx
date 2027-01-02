// Talk: Quick dial (yours to arrange) and the Inbox (what's there, what's waiting first).
import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import { familyOnly, useFeature } from "../features";
import { useAllowed } from "../limits";
import { isUnread, selectChannel, useStore } from "../store";
import { addPerson, loadDial, loadInbox, openChat, openDm, orderPins, setDial, used, useTalkLists, dmWith, type InboxRow } from "../talk";
import type { Channel, User } from "../types";
import { closeModal, openMenu, openModal, toast } from "../ui";
import { useVoice } from "../voice";
import { fmtMs } from "../voicemsg";
import { openTalk } from "../walkie";
import { Avatar, Icon, PartyAvatar } from "./common";
import { useMayInvite } from "./Friends";
import { VoicemailInbox } from "./VoiceMessage";
import { useCallsIn } from "./Sidebar";
import { useReach, WalkieButton } from "./Walkie";

type Kind = "person" | "party";
interface Entry {
  id: string;
  kind: Kind;
  name: string;
  channel?: Channel;
  user?: User;
  pinned: number | null;
  uses: number;
}

const statusWord = (p: string | undefined) => (!p || p === "offline" ? "Offline" : p === "idle" ? "Away" : p === "dnd" ? "Do not disturb" : "Online");
export const peopleCount = (c?: Channel) => ((c?.recipients?.length ?? 0) === 1 ? "1 person" : `${c?.recipients?.length ?? 0} people`);
const partyName = (c: Channel) => c.name || (c.recipients ?? []).map((r) => r.display_name).join(", ");

function useEntries(): Entry[] {
  const dial = useTalkLists((t) => t.dial);
  const channels = useStore((s) => s.channels);
  const users = useStore((s) => s.users);
  const me = useStore((s) => s.me?.id);
  const blocked = useStore((s) => s.blocked);
  const dmsOn = useFeature("dms");
  const partiesOn = useFeature("parties");
  const family = useStore((s) => (familyOnly(s) ? s.family : null));
  // read when Talk opens, and again if it was dropped (the practice tour swaps the world)
  useEffect(() => {
    loadDial();
  }, []);
  useEffect(() => {
    if (!dial) loadDial();
  }, [dial]);
  return useMemo(() => {
    const out: Entry[] = [];
    const person = (id: string) => {
      const user = users[id] ?? family?.find((u) => u.id === id);
      if (!user || id === me || blocked.includes(id)) return;
      out.push({ id, kind: "person", name: user.display_name, user, channel: dmWith(id, channels), pinned: dial?.[id]?.pinned ?? null, uses: dial?.[id]?.uses ?? 0 });
    };
    if (family) {
      // DMs are off here except between kids and parents: they're all listed, nobody else
      family.forEach((u) => person(u.id));
    } else if (dmsOn) {
      for (const d of Object.values(dial ?? {})) if (d.on && !channels[d.id]) person(d.id);
    }
    if (partiesOn)
      for (const c of Object.values(channels))
        if (c.kind === "party" && !dial?.[c.id]?.off) out.push({ id: c.id, kind: "party", name: partyName(c), channel: c, pinned: dial?.[c.id]?.pinned ?? null, uses: dial?.[c.id]?.uses ?? 0 });
    return out;
  }, [dial, channels, users, me, blocked, dmsOn, partiesOn, family]);
}

async function channelOf(e: Entry) {
  return e.channel?.id ?? (await openDm(e.id));
}

/** Message, Walkie, Call: the same three on every row that stands for someone you can reach. */
export function RowActions({ userId, channel, name, dialId }: { userId?: string; channel?: Channel; name: string; dialId: string }) {
  const unread = useStore((s) => !!channel && isUnread(channel, s));
  const callsOn = useFeature("calls");
  const callsHere = useCallsIn(channel?.id ?? "");
  const mayCall = channel ? callsHere : callsOn;
  const inThis = useVoice((v) => !!channel && v.channelId === channel.id);
  const walkieOn = useStore((s) => !!s.config.walkie?.on);
  const chan = async () => channel?.id ?? (userId ? await openDm(userId) : null);
  const call = async (urgent: boolean) => {
    const id = await chan();
    if (!id) return;
    const c = await import("../calls");
    used(dialId);
    if (inThis) c.showCallScreen();
    else if (urgent) c.urgentCall({ channelId: id, name });
    else c.startCall(id);
  };
  return (
    <span className="qd-acts" onClick={(e) => e.stopPropagation()} onContextMenu={(e) => e.stopPropagation()}>
      <button
        type="button"
        className="row-msg"
        title={`Message ${name}`}
        aria-label={`Message ${name}`}
        onClick={async () => {
          const id = await chan();
          if (id) (used(dialId), openChat(id));
        }}
      >
        <Icon name="chat" size={16} />
        {unread && <i className="qd-dot" />}
      </button>
      {walkieOn && (
        // (a gap where they can't be walkied, so the buttons stay in their columns)
        <span className="qd-wk" onPointerUpCapture={() => used(dialId)}>
          {channel && <WalkieButton channelId={channel.id} name={name} />}
        </span>
      )}
      {mayCall && (
        <button
          type="button"
          className={"row-call" + (inThis ? " live" : "")}
          title={inThis ? "Back to the call" : `Call ${name}`}
          aria-label={inThis ? "Back to the call" : `Call ${name}`}
          onClick={() => call(false)}
          onContextMenu={(e) => {
            e.preventDefault();
            openMenu(e, [{ label: "Call", onClick: () => void call(false) }, { label: "Urgent call", danger: true, onClick: () => void call(true) }]);
          }}
        >
          <Icon name="phone" size={16} />
        </button>
      )}
    </span>
  );
}

const showProfile = (e: { kind: Kind; id: string }) => openModal(e.kind === "party" ? { kind: "partyPage", partyId: e.id } : { kind: "profile", userId: e.id, guildId: null });

function menuFor(e: Entry, pins: string[]) {
  const at = pins.indexOf(e.id);
  const move = (by: number) => {
    const next = [...pins];
    next.splice(at, 1);
    next.splice(at + by, 0, e.id);
    orderPins(next);
  };
  return [
    { label: e.pinned != null ? "Unpin" : "Pin to the top", onClick: () => void setDial(e.id, { pinned: e.pinned == null }) },
    ...(at > 0 ? [{ label: "Move up", onClick: () => move(-1) }] : []),
    ...(at >= 0 && at < pins.length - 1 ? [{ label: "Move down", onClick: () => move(1) }] : []),
    { label: e.kind === "party" ? "Party page" : "Profile", onClick: () => showProfile(e) },
    { label: "Take off quick dial", danger: true, onClick: () => void setDial(e.id, { on: false }) },
  ];
}

/** Press and hold a row: the menu; hold a pinned row and move: drag it where you want it. */
function useHoldRow(e: Entry, pins: string[], drag: { start: (id: string) => void; over: (x: number, y: number) => void; end: (moved: boolean) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const st = useRef<{ x: number; y: number; timer: number; held: boolean; moved: boolean; touch: boolean } | null>(null);
  const swallow = useRef(false);
  useEffect(() => {
    // a finger that has picked a row up drags the row, not the list
    const el = ref.current;
    const stop = (ev: TouchEvent) => st.current?.held && ev.preventDefault();
    el?.addEventListener("touchmove", stop, { passive: false });
    return () => el?.removeEventListener("touchmove", stop);
  }, []);
  const done = (ev: React.PointerEvent | null) => {
    const s = st.current;
    st.current = null;
    if (!s) return;
    clearTimeout(s.timer);
    if (!s.held) return;
    swallow.current = true;
    setTimeout(() => (swallow.current = false), 400);
    drag.end(s.moved);
    if (!s.moved && s.touch && ev) openMenu(ev, menuFor(e, pins));
  };
  return {
    ref,
    onPointerDown: (ev: React.PointerEvent) => {
      if (ev.button !== 0 || (ev.target as Element).closest(".qd-acts")) return;
      const el = ev.currentTarget as HTMLElement;
      const id = ev.pointerId;
      const touch = ev.pointerType !== "mouse";
      const s = { x: ev.clientX, y: ev.clientY, timer: 0, held: false, moved: false, touch };
      if (touch)
        s.timer = window.setTimeout(() => {
          s.held = true;
          el.setPointerCapture?.(id);
          navigator.vibrate?.(30);
          if (e.pinned != null) drag.start(e.id);
        }, 420);
      st.current = s;
    },
    onPointerMove: (ev: React.PointerEvent) => {
      const s = st.current;
      if (!s) return;
      const far = Math.hypot(ev.clientX - s.x, ev.clientY - s.y) > 8;
      if (!s.held) {
        if (!far) return;
        if (s.touch || e.pinned == null) return done(null); // scrolling
        s.held = true;
        (ev.currentTarget as HTMLElement).setPointerCapture?.(ev.pointerId);
        drag.start(e.id);
      }
      if (far) s.moved = true;
      if (e.pinned != null && s.moved) drag.over(ev.clientX, ev.clientY);
    },
    onPointerUp: done,
    onPointerCancel: () => done(null),
    onClickCapture: (ev: React.MouseEvent) => {
      if (swallow.current) (ev.preventDefault(), ev.stopPropagation());
    },
    onContextMenu: (ev: React.MouseEvent) => {
      ev.preventDefault();
      if (!st.current?.touch) openMenu(ev, menuFor(e, pins));
    },
  };
}

function DialRow({ e, pins, drag, dragging }: { e: Entry; pins: string[]; drag: Parameters<typeof useHoldRow>[2]; dragging: boolean }) {
  const presence = useStore((s) => (e.kind === "person" ? s.presences[e.id] : undefined));
  const live = useStore((s) => (e.user ? s.users[e.id] ?? e.user : undefined));
  const hold = useHoldRow(e, pins, drag);
  const sub = e.kind === "party" ? peopleCount(e.channel) : statusWord(presence);
  return (
    <div className={"dm-row qd-row" + (dragging ? " dragging" : "")} data-qd={e.id} data-cid={e.channel?.id} onClick={() => showProfile(e)} {...hold}>
      {e.kind === "person" ? (
        <Avatar user={live} size={36} status />
      ) : (
        <PartyAvatar iconId={e.channel?.icon_file_id} />
      )}
      <div className="grow qd-name">
        <div className="ellipsis">{e.kind === "person" ? live?.display_name : e.name}</div>
        <div className="muted small ellipsis">{sub}</div>
      </div>
      <RowActions userId={e.kind === "person" ? e.id : undefined} channel={e.channel} name={e.name} dialId={e.id} />
    </div>
  );
}

type Filter = "all" | "person" | "party";

export function QuickDial() {
  const entries = useEntries();
  const loaded = useTalkLists((t) => !!t.dial);
  const partiesOn = useFeature("parties");
  const dmsOn = useFeature("dms");
  const bot = useStore((s) => (dmsOn ? s.config.bot : undefined));
  const family = useStore((s) => familyOnly(s));
  const isKid = useStore((s) => !!s.me?.is_kid);
  const mayAdd = useMayAdd();
  const [filter, setFilter] = useState<Filter>((localStorage.getItem("llamble.dialFilter") as Filter) || "all");
  const pick = (f: Filter) => (localStorage.setItem("llamble.dialFilter", f), setFilter(f));
  const pinnedAll = entries.filter((e) => e.pinned != null).sort((a, b) => a.pinned! - b.pinned!);
  // while one is being dragged, this is the order on screen
  const [order, setOrder] = useState<{ id: string; ids: string[] } | null>(null);
  const orderRef = useRef(order);
  orderRef.current = order;
  const drag = {
    start: (id: string) => setOrder({ id, ids: pinnedAll.map((e) => e.id) }),
    over: (x: number, y: number) => {
      const to = document.elementFromPoint(x, y)?.closest("[data-qd]")?.getAttribute("data-qd");
      setOrder((o) => {
        if (!o || !to || to === o.id || !o.ids.includes(to)) return o;
        const ids = o.ids.filter((i) => i !== o.id);
        ids.splice(o.ids.indexOf(to), 0, o.id);
        return { ...o, ids };
      });
    },
    end: (moved: boolean) => {
      const o = orderRef.current;
      setOrder(null);
      if (o && moved) orderPins(o.ids);
    },
  };
  const shown = (list: Entry[]) => list.filter((e) => filter === "all" || !partiesOn || e.kind === filter);
  const pinned = order ? (order.ids.map((id) => pinnedAll.find((e) => e.id === id)).filter(Boolean) as Entry[]) : shown(pinnedAll);
  const others = shown(entries.filter((e) => e.pinned == null)).sort((a, b) => b.uses - a.uses || a.name.localeCompare(b.name));
  const pins = pinnedAll.map((e) => e.id);
  const row = (e: Entry) => <DialRow key={e.id} e={e} pins={pins} drag={drag} dragging={order?.id === e.id} />;
  const parties = entries.some((e) => e.kind === "party");
  return (
    <div className="channel-scroll qd-list">
      {partiesOn && (dmsOn || family) && (
        <div className="qd-top">
          <select className="qd-filter" aria-label="Show" value={filter} onChange={(e) => pick(e.target.value as Filter)}>
            <option value="all">All</option>
            <option value="person">People</option>
            <option value="party">Parties</option>
          </select>
        </div>
      )}
      {pinned.length > 0 && <div className="dm-section">📌 Pinned</div>}
      {pinned.map(row)}
      {pinned.length > 0 && others.length > 0 && <div className="dm-section">Others · most used first</div>}
      {others.map(row)}
      {bot && filter !== "party" && (
        <div
          className="dm-row qd-row"
          onClick={async () => selectChannel("@me", (await api("/api/bot/dm", { method: "POST" })).id)}
        >
          <div className="avatar-fallback round bot-av">
            <Icon name="bot" size={18} />
          </div>
          <span>Chat with {bot.name}</span>
        </div>
      )}
      {family && <p className="muted small pad">{isKid ? "Only parents. Nobody else can message you here, and you can't message anyone else." : "Only your kids: DMs are turned off on this instance."}</p>}
      {loaded && entries.length === 0 && !family && (
        <div className="qd-empty">
          <p className="muted small">Nobody on quick dial yet. The people you put here are one tap away.</p>
          {mayAdd && (
            <button className="btn" onClick={addSheet}>
              + Add person or party
            </button>
          )}
        </div>
      )}
      {filter === "party" && !parties && <p className="muted small pad">A party is a few people talking at once, with its own messages and calls.</p>}
      {partiesOn && !parties && entries.length > 0 && filter === "all" && (
        <button className="btn small link qd-hint" onClick={() => openModal({ kind: "party" })}>
          Start a party to talk with several people at once
        </button>
      )}
    </div>
  );
}

const useWays = () => {
  const dmsOn = useFeature("dms");
  const partiesOn = useFeature("parties");
  const mayDm = useStore((s) => !s.limits || s.limits.dms !== "none") && dmsOn;
  const mayStart = useAllowed("make_parties") && partiesOn;
  return { person: mayDm, party: mayStart };
};
export const useMayAdd = () => {
  const w = useWays();
  return w.person || w.party;
};
export const addSheet = () => openModal({ kind: "talkAdd" });

/** "+ Add person or party": mostly picking ones you have. Inviting someone new and making a
 *  party are at the bottom. */
export function TalkAddModal() {
  const ways = useWays();
  const mayInvite = useMayInvite();
  const friends = useStore((s) => s.friends);
  const users = useStore((s) => s.users);
  const channels = useStore((s) => s.channels);
  const partiesOn = useFeature("parties");
  const me = useStore((s) => s.me)!;
  const dial = useTalkLists((t) => t.dial);
  const [q, setQ] = useState("");
  const [picked, setPicked] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const has = (text: string) => !q || text.toLowerCase().includes(q.toLowerCase());
  const parties = useMemo(
    () => (partiesOn ? Object.values(channels).filter((c) => c.kind === "party" && has(partyName(c))) : []),
    [channels, partiesOn, q],
  );
  const people = useMemo(() => {
    if (!ways.person) return [];
    const all = new Map<string, User>();
    Object.values(users).forEach((u) => all.set(u.id, u));
    Object.values(friends).forEach((f) => f.state === "friend" && all.set(f.user.id, { ...f.user, ...users[f.user.id] }));
    return [...all.values()]
      .filter((u) => u.id !== me.id && !u.is_bot && !dial?.[u.id]?.on && has(u.display_name + " " + u.username))
      .sort((a, b) => Number(friends[b.id]?.state === "friend") - Number(friends[a.id]?.state === "friend") || a.display_name.localeCompare(b.display_name));
  }, [friends, users, me.id, dial, q, ways.person]);
  const toggle = (id: string) => setPicked((p) => (p.includes(id) ? p.filter((x) => x !== id) : [...p, id]));
  const add = async () => {
    setBusy(true);
    for (const id of picked) await (channels[id] ? setDial(id, { on: true }) : addPerson(id));
    closeModal();
    toast(picked.length === 1 ? "Added to your quick dial" : `${picked.length} added to your quick dial`);
  };
  const tick = (id: string) => <input type="checkbox" checked={picked.includes(id)} onChange={() => toggle(id)} />;
  return (
    <div className="modal party-modal dial-add">
      <h2>Add to quick dial</h2>
      <input className="party-search" value={q} placeholder={partiesOn ? "Find people and parties" : "Find someone"} onChange={(e) => setQ(e.target.value)} />
      <div className="party-people">
        {parties.length > 0 && <div className="dm-section">Parties</div>}
        {parties.map((c) => {
          const there = !dial?.[c.id]?.off;
          return (
            <label key={c.id} className={"party-person" + (picked.includes(c.id) ? " on" : "")}>
              {there ? <span className="muted small">On it</span> : tick(c.id)}
              <PartyAvatar iconId={c.icon_file_id} size={28} />
              <span className="grow ellipsis">{partyName(c)}</span>
              <span className="muted small">{peopleCount(c)}</span>
            </label>
          );
        })}
        {people.length > 0 && <div className="dm-section">People</div>}
        {people.map((u) => (
          <label key={u.id} className={"party-person" + (picked.includes(u.id) ? " on" : "")}>
            {tick(u.id)}
            <Avatar user={u} size={28} status />
            <span className="grow ellipsis">{u.display_name}</span>
            {friends[u.id]?.state === "friend" && <span className="muted small">friend</span>}
          </label>
        ))}
        {people.length === 0 && parties.length === 0 && <p className="muted small pad">Nobody else to add.</p>}
      </div>
      <div className="modal-actions">
        <span className="grow" />
        <button className="btn" onClick={() => closeModal()}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !picked.length} onClick={add}>
          {picked.length > 1 ? `Add ${picked.length}` : "Add"}
        </button>
      </div>
      {(mayInvite || ways.party) && (
        <div className="dial-add-more">
          {mayInvite && (
            <button className="btn small link" onClick={() => (closeModal(), openModal({ kind: "llambleInvite" }))}>
              Invite someone to Llamble
            </button>
          )}
          {ways.party && (
            <button className="btn small link" onClick={() => (closeModal(), openModal({ kind: "party" }))}>
              Create a party
            </button>
          )}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- inbox

type Chip = "all" | "walkie" | "voicemail" | "voice" | "party";

const when = (at: number) => {
  const d = new Date(at);
  const today = new Date();
  if (d.toDateString() === today.toDateString()) return d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (d.toDateString() === new Date(today.getTime() - 86_400_000).toDateString()) return "Yesterday";
  return d.toLocaleDateString([], { month: "short", day: "numeric" });
};

function InboxLine({ row, chip }: { row: InboxRow; chip: Chip }) {
  const ch = useStore((s) => s.channels[row.channel_id]);
  const me = useStore((s) => s.me?.id);
  const users = useStore((s) => s.users);
  const unread = useStore((s) => !!ch && isUnread(ch, s));
  const mentions = useStore((s) => s.mentions[row.channel_id] || 0);
  const other = ch?.kind === "dm" ? ch.recipients?.find((r) => r.id !== me) : undefined;
  const user = other ? users[other.id] ?? other : undefined;
  const walkieReach = useReach(row.channel_id);
  if (!ch) return null;
  const item = chip === "walkie" ? row.walkie! : chip === "voice" ? row.voice! : row.new_walkie && row.walkie ? row.walkie : row.new_voicemail && row.voicemail ? row.voicemail : row.last;
  const name = ch.kind === "party" ? partyName(ch) : user?.display_name ?? "Unknown";
  const who = item.author_id === me ? "You: " : ch.kind === "party" ? `${users[item.author_id]?.display_name ?? "Someone"}: ` : "";
  const len = item.duration_ms ? ` · ${fmtMs(item.duration_ms)}` : "";
  const line =
    item.type === "walkie"
      ? row.new_walkie > 0
        ? `${row.new_walkie} new Walkie`
        : `${who}Walkie${len}`
      : item.type === "voicemail"
        ? `${who}Voicemail${len}`
        : item.type === "voice"
          ? `${who}Voice message${len}`
          : item.type === "file"
            ? `${who}Sent a file`
            : `${who}${item.text}`;
  const waiting = unread || row.new_walkie + row.new_voicemail > 0;
  const n = mentions || row.new_walkie + row.new_voicemail;
  // what's waiting decides where a tap goes: Walkies play on the Walkie screen
  const open = () => (item.type === "walkie" && walkieReach ? openTalk(ch.id) : openChat(ch.id));
  return (
    <div className={"dm-row qd-row ib-row" + (waiting ? " unread" : "")} data-cid={ch.id} onClick={open}>
      <span
        onClick={(e) => {
          e.stopPropagation();
          showProfile(ch.kind === "party" ? { kind: "party", id: ch.id } : { kind: "person", id: other!.id });
        }}
      >
        {ch.kind === "party" ? (
          <PartyAvatar iconId={ch.icon_file_id} />
        ) : (
          <Avatar user={user} size={36} status />
        )}
      </span>
      <div className="grow qd-name">
        <div className="ellipsis">{name}</div>
        <div className="small ellipsis ib-line">
          {item.type === "walkie" && <Icon name="walkie" size={13} />}
          {item.type === "voicemail" && <Icon name="phone" size={13} />}
          {item.type === "voice" && <Icon name="mic" size={13} />}
          <span className="ellipsis">{line}</span>
        </div>
      </div>
      <span className="ib-side">
        <span className="muted small">{when(item.at)}</span>
        {waiting && (n > 0 ? <span className="badge inline">{n}</span> : <i className="qd-dot" />)}
      </span>
    </div>
  );
}

export function Inbox() {
  const rows = useTalkLists((t) => t.inbox);
  const walkieOn = useStore((s) => !!s.config.walkie?.on);
  const callsOn = useFeature("calls");
  const partiesOn = useFeature("parties");
  const [chip, setChip] = useState<Chip>("all");
  // anything new or read in a DM or party: ask again
  const sig = useStore((s) =>
    Object.values(s.channels)
      .filter((c) => c.kind === "dm" || c.kind === "party")
      .map((c) => `${c.id}:${c.last_message_id}:${isUnread(c, s) ? 1 : 0}`)
      .join(),
  );
  useEffect(() => {
    loadInbox();
  }, [sig]);
  useEffect(() => {
    const again = () => loadInbox();
    window.addEventListener("llamble-voicemail", again);
    window.addEventListener("llamble-voicemail-heard", again);
    return () => {
      window.removeEventListener("llamble-voicemail", again);
      window.removeEventListener("llamble-voicemail-heard", again);
    };
  }, []);
  const channels = useStore((s) => s.channels);
  const unread = useStore((s) => (rows ?? []).filter((r) => s.channels[r.channel_id] && isUnread(s.channels[r.channel_id], s)).map((r) => r.channel_id).join());
  const chips: [Chip, string, boolean][] = [
    ["all", "All", true],
    ["walkie", "Walkie", walkieOn],
    ["voicemail", "Voicemail", callsOn],
    ["voice", "Voice msgs", true],
    ["party", "Parties", partiesOn],
  ];
  const kind = chips.some(([c, , on]) => c === chip && on) ? chip : "all";
  const list = (rows ?? [])
    .filter((r) => channels[r.channel_id])
    .filter((r) => (kind === "walkie" ? r.walkie : kind === "voice" ? r.voice : kind === "party" ? channels[r.channel_id].kind === "party" : true))
    .sort((a, b) => b.last.id.localeCompare(a.last.id));
  const waiting = (r: InboxRow) => r.new_walkie + r.new_voicemail > 0 || unread.split(",").includes(r.channel_id);
  const first = list.filter(waiting);
  const rest = list.filter((r) => !waiting(r));
  const line = (r: InboxRow) => <InboxLine key={r.channel_id} row={r} chip={kind} />;
  return (
    <>
      <div className="ib-chips" role="group" aria-label="Show">
        {chips.filter(([, , on]) => on).map(([c, label]) => (
          <button key={c} className={"ib-chip" + (kind === c ? " on" : "")} aria-pressed={kind === c} onClick={() => setChip(c)}>
            {label}
          </button>
        ))}
      </div>
      {kind === "voicemail" ? (
        <VoicemailInbox />
      ) : (
        <div className="channel-scroll qd-list">
          {rows === null && <p className="muted small pad">Loading…</p>}
          {first.length > 0 && <div className="dm-section">Waiting on you</div>}
          {first.map(line)}
          {first.length > 0 && rest.length > 0 && <div className="dm-section">Earlier</div>}
          {rest.map(line)}
          {rows !== null && list.length === 0 && <p className="muted small pad">Nothing here yet.</p>}
        </div>
      )}
    </>
  );
}
