// Friends and parties (server: server/src/api/social.rs).
//
// Friends: ask by username, they accept; you see who's on and what they're playing.
// Parties: a small named group with its own chat and voice room, outside any server — like a
// mini server with nothing to set up. Each has its own button in the left bar.
import { useAllowed } from "../limits";
import { canCall, canMessage, featureOn, useCanCall, useCanMessage, useFeature } from "../features";
import { RowCall } from "./Sidebar";
import { WalkieButton } from "./Walkie";
import { urgentCall } from "../calls";
import { usePeopleName } from "../store";
import { useEffect, useMemo, useState } from "react";
import { api } from "../api";
import {
  currentChannelId,
  homeOf,
  isUnread,
  openFriend, openPage,
  openGuildView,
  selectChannel,
  useStore,
} from "../store";
import type { Channel, Friend, User } from "../types";
import { closeModal, openMenu, openModal, toast } from "../ui";
import { joinVoice, useVoice } from "../voice";
import { startCall } from "../calls";
import { ChatView } from "./ChatView";
import { Avatar, Icon, PartyAvatar } from "./common";
import { ProfileCard, useProfile } from "./Profile";
import { RowActions } from "./Talk";
import { Arranged, ListSearch, MoreButton, type RowTools } from "./Arrange";
import { arrange, useLists } from "../lists";
import { addPerson, dmWith, openDm, setDial, useTalkLists, loadDial } from "../talk";
import { openTalk } from "../walkie";
import { useReach } from "./Walkie";
import { SafetyLinks } from "./Safety";
import { block, report, unblock } from "../safety";

export const PARTY_MAX = 25;

async function message(userId: string) {
  try {
    const dm = await api("/api/users/@me/channels", {
      body: { recipient_id: userId },
    });
    selectChannel("@me", dm.id);
  } catch (e: any) {
    toast(e.message, "error");
  }
}

/** Friends, in the left panel: requests, who's on, everyone else, and an add box. */
export function FriendsSidebar() {
  const mayAdd = useAllowed("friends");
  const friends = useStore((s) => s.friends);
  const users = useStore((s) => s.users);
  const presences = useStore((s) => s.presences);
  const games = useStore((s) => s.games);
  const selected = useStore((s) => s.selectedFriend);
  const partiesOn = useFeature("parties");
  const mayStart = useAllowed("make_parties");
  const mayInvite = useMayInvite();
  const [saved, setTab] = useState(localStorage.getItem("llamble.friendsTab") || "people");
  const tab = partiesOn ? saved : "people";
  const pickTab = (t: string) => (localStorage.setItem("llamble.friendsTab", t), setTab(t));
  const peopleName = usePeopleName();
  useEffect(() => {
    loadDial();
  }, []);
  const dial = useTalkLists((t) => t.dial);
  const pinOrder = useLists((l) => l.friends.pins);
  const [query, setQuery] = useState("");
  const { requests, items } = useMemo(() => {
    const all = Object.values(friends).map((f) => ({ ...f, user: { ...f.user, ...users[f.user.id] } }));
    return {
      requests: all.filter((f) => f.state !== "friend").sort((a, b) => (a.state === b.state ? b.since - a.since : a.state === "incoming" ? -1 : 1)),
      items: all
        .filter((f) => f.state === "friend")
        .map((f) => ({ id: f.user.id, name: f.user.display_name || f.user.username, uses: dial?.[f.user.id]?.uses ?? 0, online: (presences[f.user.id] || "offline") !== "offline", f })),
    };
  }, [friends, users, presences, dial]);

  const row = (f: Friend, tools?: RowTools) => (
    <FriendRow key={f.user.id} f={f} tools={tools} active={selected === f.user.id} status={presences[f.user.id] || "offline"} game={games[f.user.id]} />
  );
  return (
    <>
      <div className="sidebar-header static friends-head">
        <span className="grow">{peopleName}</span>
        {(mayAdd || mayInvite || (partiesOn && mayStart)) && (
          <button className="btn small friends-add-btn" onClick={() => openModal({ kind: "friendsAdd" })}>
            + Add
          </button>
        )}
      </div>
      {partiesOn && (
        <div className="friends-tabs" role="tablist">
          {["people", "parties"].map((t) => (
            <button key={t} role="tab" aria-selected={tab === t} className={tab === t ? "on" : ""} onClick={() => pickTab(t)}>
              {t === "people" ? "People" : "Parties"}
            </button>
          ))}
        </div>
      )}
      <div className="channel-scroll">
        {tab === "parties" ? (
          <FriendsParties />
        ) : (
          <>
            {items.length > 0 && <ListSearch value={query} onChange={setQuery} label={`Search ${peopleName.toLowerCase()}`} />}
            {requests.length > 0 && <div className="dm-section">Requests — {requests.length}</div>}
            {requests.map((f) => row(f))}
            <Arranged
              list="friends"
              items={items}
              pinned={(x) => !!x.f.favorite}
              pinOrder={pinOrder}
              savePinOrder={(pins) => arrange("friends", { pins })}
              query={query}
              row={(x, tools) => row(x.f, tools)}
            />
            {Object.keys(friends).length === 0 && <p className="muted small pad">Nobody here yet.{mayAdd && " Press + Add to send a request."}</p>}
          </>
        )}
      </div>
    </>
  );
}

/** May they make a link that signs people up? (Any member unless an admin turned it off; not
 *  kids; a restricted member only if it's allowed for them.) */
export function useMayInvite(): boolean {
  const me = useStore((s) => s.me);
  const on = useStore((s) => s.config.member_invites !== false);
  const allowed = useAllowed("invite");
  return !!me && !me.is_kid && allowed && (on || me.is_admin);
}

/** Friends → Parties: every party you're in. Tap one for its page; the star is quick dial. */
function FriendsParties() {
  const channels = useStore((s) => s.channels);
  const dial = useTalkLists((t) => t.dial);
  const mayStart = useAllowed("make_parties");
  const presences = useStore((s) => s.presences);
  const me = useStore((s) => s.me?.id);
  const pins = useLists((l) => l.parties.pins);
  const page = useStore((s) => (s.page?.kind === "party" ? s.page.id : null));
  const [query, setQuery] = useState("");
  const items = Object.values(channels)
    .filter((c) => c.kind === "party")
    .map((c) => ({ id: c.id, name: c.name, uses: dial?.[c.id]?.uses ?? 0, online: !!c.recipients?.some((r) => r.id !== me && (presences[r.id] || "offline") !== "offline"), c }));
  return (
    <>
      {items.length > 0 && <ListSearch value={query} onChange={setQuery} label="Search parties" />}
      <Arranged
        list="parties"
        items={items}
        pinned={(x) => pins.includes(x.id)}
        pinOrder={pins}
        savePinOrder={(ids) => arrange("parties", { pins: ids })}
        query={query}
        row={({ c }, tools) => {
          const on = !dial?.[c.id]?.off;
          const pin = pins.includes(c.id);
          const menu = (e: React.MouseEvent) =>
            tools.menu(
              e,
              [
                { label: pin ? "Unpin" : "Pin to the top", onClick: () => arrange("parties", { pins: pin ? pins.filter((i) => i !== c.id) : [...pins, c.id] }) },
                { label: on ? "Take off quick dial" : "Add to quick dial", onClick: () => void setDial(c.id, { on: !on }) },
              ],
              [{ separator: true, label: "" }, ...partyMenuItems(c)],
            );
          return (
            <div className={"dm-row qd-row li-row party-row" + (page === c.id ? " active" : "") + (tools.dragging ? " dragging" : "")} data-cid={c.id} onClick={() => openPage("party", c.id)} onContextMenu={menu}>
              {tools.handle}
              <PartyAvatar iconId={c.icon_file_id} />
              <div className="grow qd-name">
                <div className="ellipsis">{c.name}</div>
                <div className="muted small ellipsis">{(c.recipients || []).map((r) => r.display_name).join(", ")}</div>
              </div>
              <RowActions channel={c} name={c.name} dialId={c.id} />
              <MoreButton name={c.name} onClick={menu} />
            </div>
          );
        }}
      />
      {items.length === 0 && <p className="muted small pad">A party is a few people with their own chat and voice room.{mayStart && " Press + Add to make one."}</p>}
    </>
  );
}

/** Friends → + Add: invite someone new, add a friend who's here, or make a party. */
export function FriendsAddModal() {
  const mayInvite = useMayInvite();
  const mayAdd = useAllowed("friends");
  const mayStart = useAllowed("make_parties");
  const partiesOn = useFeature("parties");
  const friends = useStore((s) => s.friends);
  const users = useStore((s) => s.users);
  const me = useStore((s) => s.me)!;
  const [friend, setFriend] = useState(false);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const add = async (body: { username: string } | { user_id: string }) => {
    setBusy(true);
    try {
      const f: Friend = await api("/api/friends", { body });
      toast(f.state === "friend" ? `You and ${f.user.display_name} are friends now` : `Friend request sent to ${f.user.display_name}`);
      setName("");
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };
  if (friend) {
    const q = name.trim().replace(/^@/, "").toLowerCase();
    const here = Object.values(users)
      .filter((u) => u.id !== me.id && !u.is_bot && !friends[u.id]?.state && (!q || (u.display_name + " " + u.username).toLowerCase().includes(q)))
      .sort((a, b) => a.display_name.localeCompare(b.display_name));
    return (
      <div className="modal party-modal">
        <h2>Add a friend</h2>
        <form className="friends-add" onSubmit={(e) => (e.preventDefault(), name.trim() && void add({ username: name.trim() }))}>
          <input autoFocus value={name} onChange={(e) => setName(e.target.value)} placeholder="Add by username" maxLength={40} />
          <button className="btn primary" title="Send friend request" disabled={busy || !name.trim()}>
            Send
          </button>
        </form>
        <div className="party-people">
          {here.map((u) => (
            <div key={u.id} className="party-person">
              <Avatar user={u} size={28} status />
              <span className="grow ellipsis">{u.display_name}</span>
              <button className="btn small" disabled={busy} onClick={() => void add({ user_id: u.id })}>
                Add
              </button>
            </div>
          ))}
        </div>
        <div className="modal-actions">
          <button className="btn" onClick={() => closeModal()}>
            Done
          </button>
        </div>
      </div>
    );
  }
  return (
    <div className="modal party-modal friends-add-modal">
      <h2>Add</h2>
      {mayInvite && (
        <button className="talk-way first friends-invite" onClick={() => (closeModal(), openModal({ kind: "llambleInvite" }))}>
          <Icon name="plus" size={20} />
          <span>
            <b>Invite someone to Llamble</b>
            <span className="muted small">For people not here yet. Can make them a party or a server.</span>
          </span>
        </button>
      )}
      {mayAdd && (
        <button className="talk-way" onClick={() => setFriend(true)}>
          <Icon name="plus" size={20} />
          <span>
            <b>Add a friend</b>
            <span className="muted small">Someone already on this instance</span>
          </span>
        </button>
      )}
      {partiesOn && mayStart && (
        <button className="talk-way" onClick={() => (closeModal(), openModal({ kind: "party" }))}>
          <Icon name="users" size={20} />
          <span>
            <b>Create a party</b>
            <span className="muted small">From people already here</span>
          </span>
        </button>
      )}
      <div className="modal-actions">
        <button className="btn" onClick={() => closeModal()}>
          Cancel
        </button>
      </div>
    </div>
  );
}

/** Pin a friend to the top of Friends, or put them on quick dial: the first things in their menu. */
const pinItem = (f: Friend) => ({ label: f.favorite ? "Unpin" : "Pin to the top", onClick: () => void setFavorite(f, !f.favorite) });
function dialItems(userId: string, name: string) {
  if (!featureOn("dms")) return [];
  const on = !!useTalkLists.getState().dial?.[userId]?.on;
  return [
    {
      label: on ? "Take off quick dial" : "Add to quick dial",
      onClick: () => void (on ? setDial(userId, { on: false }) : addPerson(userId).then(() => toast(`${name} is on your quick dial`))),
    },
  ];
}

export const setFavorite = (f: Friend, on: boolean) =>
  api(`/api/friends/${f.user.id}/favorite`, { method: "PUT", body: { favorite: on } })
    .then(() => toast(on ? `${f.user.display_name} pinned to the top` : `${f.user.display_name} unpinned`))
    .catch((e) => toast(e.message, "error"));

function FriendRow({
  f,
  active,
  status,
  game,
  tools,
}: {
  f: Friend;
  /** (a friend: where they sit in your list is yours) */
  tools?: RowTools;
  active: boolean;
  status: string;
  game?: string;
}) {
  const channel = useStore((s) => dmWith(f.user.id, s.channels));
  const dmsOn = useFeature("dms");
  const sub =
    f.state === "incoming"
      ? "Wants to be friends"
      : f.state === "outgoing"
        ? "Request sent"
        : game && status !== "offline"
          ? `Playing ${game}`
          : status === "offline"
            ? "Offline"
            : status === "dnd"
              ? "Do not disturb"
              : status === "idle"
                ? "Away"
                : "Online";
  const menu = (e: React.MouseEvent) => {
    if (!tools) return (e.preventDefault(), e.stopPropagation(), openMenu(e, friendMenu(f)));
    tools.menu(e, [pinItem(f), ...dialItems(f.user.id, f.user.display_name)], friendMenu(f));
  };
  return (
    <div
      className={"dm-row qd-row li-row" + (active ? " active" : "") + (tools?.dragging ? " dragging" : "")}
      data-uid={f.user.id}
      onClick={() => openFriend(f.user.id)}
      onContextMenu={menu}
    >
      {tools?.handle}
      <Avatar user={f.user} size={32} status={f.state === "friend"} />
      <div className="grow qd-name">
        <div className="ellipsis">{f.user.display_name}</div>
        <div
          className={
            "small ellipsis " +
            (game && f.state === "friend" && status !== "offline"
              ? "playing-line"
              : "muted")
          }
        >
          {sub}
        </div>
      </div>
      {f.state === "friend" && dmsOn && <RowActions userId={f.user.id} channel={channel} name={f.user.display_name} dialId={f.user.id} />}
      {tools && <MoreButton name={f.user.display_name} onClick={menu} />}
      {f.state === "incoming" && (
        <span className="row gap-s" onClick={(e) => e.stopPropagation()}>
          <button
            className="icon-btn green"
            title="Accept"
            onClick={() => accept(f)}
          >
            ✓
          </button>
          <button
            className="icon-btn"
            title="Decline"
            onClick={() => removeFriend(f, "Request declined")}
          >
            <Icon name="x" size={16} />
          </button>
        </span>
      )}
    </div>
  );
}

const accept = (f: Friend) =>
  api(`/api/friends/${f.user.id}`, { method: "PUT" }).catch((e) =>
    toast(e.message, "error"),
  );
const removeFriend = (f: Friend, what: string) =>
  api(`/api/friends/${f.user.id}`, { method: "DELETE" })
    .then(() => {
      toast(what);
      if (useStore.getState().selectedFriend === f.user.id)
        useStore.setState({ selectedFriend: null });
    })
    .catch((e) => toast(e.message, "error"));

function friendMenu(f: Friend) {
  const name = f.user.display_name;
  const safety = [
    { separator: true, label: "" },
    useStore.getState().blocked.includes(f.user.id)
      ? { label: `Unblock ${name}`, onClick: () => unblock(f.user.id, name) }
      : { label: `Block ${name}`, danger: true, onClick: () => block(f.user.id, name) },
    { label: `Report ${name}`, danger: true, onClick: () => report(f.user.id) },
  ];
  return [...friendMenuMain(f), ...safety];
}

function friendMenuMain(f: Friend) {
  if (f.state === "incoming")
    return [
      { label: "Accept", onClick: () => accept(f) },
      {
        label: "Decline",
        danger: true,
        onClick: () => removeFriend(f, "Request declined"),
      },
    ];
  if (f.state === "outgoing")
    return [
      {
        label: "Cancel request",
        danger: true,
        onClick: () => removeFriend(f, "Request cancelled"),
      },
    ];
  return [
    ...(canMessage(f.user.id) ? [{ label: "Message", onClick: () => message(f.user.id) }] : []),
    ...(canCall()
      ? [
          { label: "Call", onClick: () => call(f.user.id) },
          { label: "Urgent call", danger: true, onClick: () => urgentCall({ userId: f.user.id, name: f.user.display_name }) },
        ]
      : []),
    ...(featureOn("parties") ? [{ label: "Start a party with them", onClick: () => openModal({ kind: "party", with: [f.user.id] }) }] : []),
    { separator: true, label: "" },
    {
      label: `Remove ${f.user.display_name}`,
      danger: true,
      onClick: () => confirmRemove(f),
    },
  ];
}

const confirmRemove = (f: Friend) =>
  openModal({
    kind: "confirm",
    title: `Remove ${f.user.display_name}`,
    body: `Remove ${f.user.display_name} from your ${(useStore.getState().config.people_name || "Friends").toLowerCase()}?`,
    danger: true,
    confirmLabel: "Remove",
    onConfirm: () => removeFriend(f, "Removed"),
  });

async function call(userId: string) {
  try {
    const dm = await api("/api/users/@me/channels", {
      body: { recipient_id: userId },
    });
    selectChannel("@me", dm.id);
    startCall(dm.id);
  } catch (e: any) {
    toast(e.message, "error");
  }
}

/** A friend's page in the main window (or a hello when nobody's picked). */
export function FriendProfile({ userId }: { userId?: string } = {}) {
  const picked = useStore((s) => s.selectedFriend);
  const id = userId ?? picked;
  const mayMessage = useCanMessage(id || "");
  const mayCall = useCanCall();
  const partiesOn = useFeature("parties");
  const friend = useStore((s) => (id ? s.friends[id] : undefined));
  const live = useStore((s) => (id ? s.users[id] : undefined));
  // (someone on your quick dial or in your Inbox needn't be a friend)
  const f = friend ?? (userId && live ? ({ user: live, state: "none" } as any) : undefined);
  const status = useStore((s) =>
    id ? s.presences[id] || "offline" : "offline",
  );
  const game = useStore((s) => (id ? s.games[id] : undefined));
  const voiceCh = useStore((s) =>
    id && s.voiceStates[id]
      ? s.channels[s.voiceStates[id].channel_id]
      : undefined,
  );
  const voiceGuild = useStore((s) =>
    voiceCh?.guild_id ? s.guilds[voiceCh.guild_id] : undefined,
  );
  const channels = useStore((s) => s.channels);
  const dmId = useStore((s) => (id ? dmWith(id, s.channels)?.id : undefined));
  const reach = useReach(dmId ?? "");
  const walkieOn = useStore((s) => !!s.config.walkie?.on);
  const guilds = useStore((s) => s.guilds);
  const inMyCall = useVoice((v) => !!voiceCh && v.channelId === voiceCh.id);
  const [mutual, setMutual] = useState<string[]>([]);
  const profile = useProfile(f ? id : null);
  const [note, setNote] = useState("");
  useEffect(() => {
    setNote(f?.note ?? "");
  }, [id, f?.note]);
  useEffect(() => {
    setMutual([]);
    if (!id || f?.state !== "friend") return;
    let gone = false;
    api(`/api/friends/${id}`)
      .then((v) => !gone && setMutual(v.mutual_guilds || []))
      .catch(() => {});
    return () => {
      gone = true;
    };
  }, [id, f?.state]);
  const parties = useMemo(
    () =>
      Object.values(channels).filter(
        (c) => c.kind === "party" && c.recipients?.some((r) => r.id === id),
      ),
    [channels, id],
  );

  if (!f) {
    return (
      <div className="empty-main">
        <div className="empty-art">👥</div>
        <h2>Friends</h2>
        <p className="muted">
          Pick a friend on the left to see what they're up to, or add someone by
          their username.
        </p>
      </div>
    );
  }
  const user = { ...f.user, ...live };
  const saveNote = () => {
    if (note === (f.note ?? "")) return;
    api(`/api/friends/${user.id}`, { method: "PATCH", body: { note } }).catch(
      (e) => toast(e.message, "error"),
    );
  };
  const statusText =
    status === "offline"
      ? "Offline"
      : status === "dnd"
        ? "Do not disturb"
        : status === "idle"
          ? "Away"
          : "Online";
  return (
    <ProfileCard
      user={user}
      banner={profile?.banner}
      bio={f.state === "friend" ? profile?.bio : undefined}
      status={f.state === "friend"}
    >
      {f.state === "friend" ? (
        <>
          <div className="friend-status">
            {statusText}
            {game && status !== "offline" && (
              <span className="playing">
                {" "}
                · 🎮 Playing <b>{game}</b>
              </span>
            )}
          </div>
          {voiceCh && (
            <div className="friend-voice">
              <Icon name="speaker" size={16} />
              <span className="grow ellipsis">
                In{" "}
                {voiceCh.kind === "party"
                  ? `the party ${voiceCh.name}`
                  : voiceCh.kind === "dm"
                    ? "a call"
                    : `${voiceCh.name}${voiceGuild ? ` on ${voiceGuild.name}` : ""}`}
              </span>
              {!inMyCall && voiceCh.kind !== "dm" && (
                <button
                  className="btn small green"
                  onClick={() => {
                    selectChannel(homeOf(voiceCh), voiceCh.id);
                    joinVoice(voiceCh.id);
                  }}
                >
                  Join
                </button>
              )}
              {inMyCall && (
                <span className="muted small">you're there too</span>
              )}
            </div>
          )}
          <div className="friend-actions">
            {mayMessage && (
              <button className="btn primary" onClick={() => message(user.id)}>
                <Icon name="chat" size={16} /> Message
              </button>
            )}
            {walkieOn && mayMessage && (!dmId || reach) && (
              <button
                className="btn"
                onClick={async () => {
                  const d = await openDm(user.id);
                  if (d) openTalk(d);
                }}
              >
                <Icon name="walkie" size={16} /> Walkie
              </button>
            )}
            {mayCall && (
              <button className="btn green" onClick={() => call(user.id)}>
                <Icon name="phone" size={16} /> Call
              </button>
            )}
            <button className={"btn" + (f.favorite ? " on" : "")} onClick={() => setFavorite(f, !f.favorite)} title={f.favorite ? "Unpin" : "Pin to the top of the list"}>
              {f.favorite ? "📌 Pinned" : "📌 Pin"}
            </button>
            {partiesOn && (
              <button className="btn" onClick={() => openModal({ kind: "party", with: [user.id] })}>
                <Icon name="party" size={16} /> Start a party
              </button>
            )}
            <button
              className="btn"
              title="More"
              onClick={(e) =>
                openMenu(e, [
                  ...dialItems(user.id, user.display_name),
                  ...(mayCall ? [{ label: "Urgent call", danger: true, onClick: () => urgentCall({ userId: user.id, name: user.display_name }) }] : []),
                  {
                    label: `Remove ${user.display_name}`,
                    danger: true,
                    onClick: () => confirmRemove(f),
                  },
                ])
              }
            >
              <Icon name="more" size={16} />
            </button>
          </div>
          {(mutual.length > 0 || parties.length > 0) && (
            <>
              <div className="profile-section">Together in</div>
              <div className="friend-mutual">
                {parties.map((p) => (
                  <button
                    key={p.id}
                    className="friend-chip"
                    onClick={() => selectChannel("@parties", p.id)}
                  >
                    🎉 {p.name}
                  </button>
                ))}
                {mutual
                  .filter((g) => guilds[g])
                  .map((g) => (
                    <button
                      key={g}
                      className="friend-chip"
                      onClick={() => openGuildView(g)}
                    >
                      {guilds[g].name}
                    </button>
                  ))}
              </div>
            </>
          )}
          <div className="profile-section">Your note (only you see this)</div>
          <textarea
            className="friend-note"
            value={note}
            maxLength={500}
            placeholder="Plays Tuesdays, likes co-op…"
            onChange={(e) => setNote(e.target.value)}
            onBlur={saveNote}
          />
          <div className="muted small">
            Friends since {new Date(f.since).toLocaleDateString()}
          </div>
        </>
      ) : f.state === "incoming" ? (
        <div className="friend-actions">
          <span className="grow">{user.display_name} wants to be friends.</span>
          <button className="btn green" onClick={() => accept(f)}>
            Accept
          </button>
          <button
            className="btn"
            onClick={() => removeFriend(f, "Request declined")}
          >
            Decline
          </button>
        </div>
      ) : f.state === "none" ? (
        <div className="friend-actions">
          {mayMessage && (
            <button className="btn primary" onClick={() => message(user.id)}>
              <Icon name="chat" size={16} /> Message
            </button>
          )}
          {mayCall && (
            <button className="btn green" onClick={() => call(user.id)}>
              <Icon name="phone" size={16} /> Call
            </button>
          )}
        </div>
      ) : (
        <div className="friend-actions">
          <span className="grow muted">
            Request sent. You'll be friends once they accept.
          </span>
          <button
            className="btn"
            onClick={() => removeFriend(f, "Request cancelled")}
          >
            Cancel request
          </button>
        </div>
      )}
      <SafetyLinks userId={user.id} name={user.display_name} />
    </ProfileCard>
  );
}

/** Parties, in the left panel. */
export function PartiesSidebar({ bare }: { bare?: boolean } = {}) {
  const mayStart = useAllowed("make_parties");
  const channels = useStore((s) => s.channels);
  const selected = useStore((s) => currentChannelId(s));
  const parties = Object.values(channels)
    .filter((c) => c.kind === "party")
    .sort((a, b) =>
      (b.last_message_id || b.id).localeCompare(a.last_message_id || a.id),
    );
  return (
    <>
      {!bare && (
        <div className="sidebar-header static">
          <span className="grow">Parties</span>
          {mayStart && (
            <button
              className="icon-btn small"
              title="New party"
              onClick={() => openModal({ kind: "party" })}
            >
              <Icon name="plus" size={16} />
            </button>
          )}
        </div>
      )}
      <div className="channel-scroll">
        {parties.map((p) => (
          <PartyRow key={p.id} ch={p} active={selected === p.id} />
        ))}
        {parties.length === 0 && (
          <p className="muted small pad">
            A party is a small group with its own chat and voice room. Press +
            to start one.
          </p>
        )}
      </div>
    </>
  );
}

function PartyRow({ ch, active }: { ch: Channel; active: boolean }) {
  const unread = useStore((s) => isUnread(ch, s));
  const mentions = useStore((s) => s.mentions[ch.id] || 0);
  const inVoice = useStore(
    (s) =>
      Object.values(s.voiceStates).filter((x) => x.channel_id === ch.id).length,
  );
  return (
    <div
      className={
        "dm-row" + (active ? " active" : "") + (unread ? " unread" : "")
      }
      onClick={() => selectChannel("@parties", ch.id)}
      onContextMenu={(e) => openMenu(e, partyMenuItems(ch))}
    >
      <div className="avatar-fallback round party-av">
        {ch.name.slice(0, 2).toUpperCase()}
      </div>
      <div className="grow" style={{ minWidth: 0 }}>
        <div className="ellipsis">{ch.name}</div>
        <div className="muted small ellipsis">
          {inVoice
            ? `🔊 ${inVoice} in voice`
            : `${ch.recipients?.length ?? 0} people`}
        </div>
      </div>
      {mentions > 0 && <span className="badge inline">{mentions}</span>}
      <WalkieButton channelId={ch.id} name={ch.name} />
      <RowCall channelId={ch.id} name={ch.name} />
    </div>
  );
}

/** Parties, with none open. */
export function PartiesEmpty() {
  const mayStart = useAllowed("make_parties");
  const calls = useFeature("calls");
  return (
    <div className="empty-main">
      <div className="empty-art">🎉</div>
      <h2>Parties</h2>
      <p className="muted">
        A party is a small group with its own chat{calls ? " and voice room" : ""}, outside any
        server. Good for playing something or watching something together.
      </p>
      {mayStart && (
        <button
          className="btn green"
          onClick={() => openModal({ kind: "party" })}
        >
          Start a party
        </button>
      )}
    </div>
  );
}

/** Make a party, or add people to one. */
export function PartyModal({
  partyId,
  with: preset,
}: {
  partyId?: string;
  with?: string[];
}) {
  const party = useStore((s) => (partyId ? s.channels[partyId] : undefined));
  const friends = useStore((s) => s.friends);
  const users = useStore((s) => s.users);
  const me = useStore((s) => s.me)!;
  const already = useMemo(
    () => new Set((party?.recipients || []).map((r) => r.id)),
    [party],
  );
  const [picked, setPicked] = useState<string[]>(preset || []);
  // the name box starts filled in with the people's names and follows your picks, until you
  // type a name of your own (saving it as it is is fine)
  const [ownName, setOwnName] = useState<string | null>(null);
  const autoName = useMemo(() => {
    const ids = [...[...already].filter((id) => id !== me.id), ...picked];
    const names = ids.map((id) => users[id]?.display_name ?? friends[id]?.user.display_name ?? "Someone");
    return names.length === 0 ? "" : names.length === 1 ? names[0] : names.length === 2 ? `${names[0]} & ${names[1]}` : names.length === 3 ? `${names[0]}, ${names[1]} & ${names[2]}` : `${names[0]}, ${names[1]}, ${names[2]} +${names.length - 3}`;
  }, [already, picked, users, friends, me.id]);
  const name = ownName ?? autoName;
  const setName = (v: string) => setOwnName(v);
  const [q, setQ] = useState("");
  const [busy, setBusy] = useState(false);
  // friends first, then everyone else you share a server or DM with
  const people = useMemo(() => {
    const fr = Object.values(friends)
      .filter((f) => f.state === "friend")
      .map((f) => ({ ...f.user, ...users[f.user.id] }) as User);
    const others = Object.values(users).filter(
      (u) => u.id !== me.id && !u.is_bot && !friends[u.id]?.state,
    );
    return [
      ...fr,
      ...others.sort((a, b) => a.display_name.localeCompare(b.display_name)),
    ]
      .filter((u) => !already.has(u.id))
      .filter(
        (u) =>
          !q ||
          (u.display_name + " " + u.username)
            .toLowerCase()
            .includes(q.toLowerCase()),
      );
  }, [friends, users, me.id, already, q]);
  const room = PARTY_MAX - (party ? already.size : 1);

  const go = async () => {
    setBusy(true);
    try {
      if (party) {
        // a party's people never change: this makes a new party with everyone (the old one
        // and its chat stay as they are)
        const everyone = [...already].filter((id) => id !== me.id).concat(picked);
        const p = await api("/api/parties", {
          body: { name: name.trim(), user_ids: everyone },
        });
        selectChannel("@parties", p.id);
        toast(`Started ${p.name}. ${party.name} and its chat are still there.`);
      } else {
        const p = await api("/api/parties", {
          body: { name: name.trim(), user_ids: picked },
        });
        selectChannel("@parties", p.id);
      }
      closeModal();
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal party-modal">
      <h2>{party ? `New party with more people` : "New party"}</h2>
      {party && (
        <p className="muted small">
          A party's people stay the same, so this starts a new party with
          everyone in {party.name} plus who you pick. {party.name} and its chat
          stay as they are. Just want someone on a call for a bit? Use Add on
          the call screen instead: they join the call, not the chat.
        </p>
      )}
      {(
        <>
          {!party && (
            <p className="muted small">
              A small group with its own chat and voice room, outside any server.
              Good for playing something or watching something together.
            </p>
          )}
          <label>
            Name
            <input
              autoFocus
              value={name}
              maxLength={60}
              placeholder="Pick people, or type a name"
              onChange={(e) => setName(e.target.value)}
            />
          </label>
        </>
      )}
      <input
        className="party-search"
        value={q}
        placeholder="Find people"
        onChange={(e) => setQ(e.target.value)}
      />
      <div className="party-people">
        {people.length === 0 && (
          <p className="muted small pad">
            Nobody to add. Add friends first, or invite people to one of your
            servers.
          </p>
        )}
        {people.map((u) => {
          const on = picked.includes(u.id);
          return (
            <label key={u.id} className={"party-person" + (on ? " on" : "")}>
              <input
                type="checkbox"
                checked={on}
                disabled={!on && picked.length >= room}
                onChange={() =>
                  setPicked(
                    on ? picked.filter((x) => x !== u.id) : [...picked, u.id],
                  )
                }
              />
              <Avatar user={u} size={28} status />
              <span className="grow ellipsis">{u.display_name}</span>
              {friends[u.id]?.state === "friend" && (
                <span className="muted small">friend</span>
              )}
            </label>
          );
        })}
      </div>
      <div className="modal-actions">
        <span className="muted small grow">
          {picked.length ? `${picked.length} picked` : ""}
        </span>
        <button className="btn" onClick={() => closeModal()}>
          Cancel
        </button>
        <button
          className="btn green"
          disabled={busy || !picked.length}
          onClick={go}
        >
          {party ? "Start new party" : "Start party"}
        </button>
      </div>
    </div>
  );
}

/** "+" in Talk → Direct: pick someone and open your chat with them (there's only ever one
 *  chat between two people, so an existing one just opens). */
export function NewDmModal() {
  const friends = useStore((s) => s.friends);
  const users = useStore((s) => s.users);
  const me = useStore((s) => s.me)!;
  const [q, setQ] = useState("");
  const people = useMemo(() => {
    const fr = Object.values(friends)
      .filter((f) => f.state === "friend")
      .map((f) => ({ ...f.user, ...users[f.user.id] }) as User);
    const others = Object.values(users).filter((u) => u.id !== me.id && !u.is_bot && friends[u.id]?.state !== "friend");
    return [...fr.sort((a, b) => a.display_name.localeCompare(b.display_name)), ...others.sort((a, b) => a.display_name.localeCompare(b.display_name))].filter(
      (u) => !q || (u.display_name + " " + u.username).toLowerCase().includes(q.toLowerCase()),
    );
  }, [friends, users, me.id, q]);
  const open = async (u: User) => {
    try {
      const dm = await api("/api/users/@me/channels", { body: { recipient_id: u.id } });
      closeModal();
      selectChannel("@me", dm.id);
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  return (
    <div className="modal party-modal">
      <h2>New message</h2>
      <input className="party-search" autoFocus value={q} placeholder="Find someone" onChange={(e) => setQ(e.target.value)} />
      <div className="party-people">
        {people.length === 0 && <p className="muted small pad">Nobody found. Add friends first, or join a server with them.</p>}
        {people.map((u) => (
          <button key={u.id} className="party-person pick" onClick={() => open(u)}>
            <Avatar user={u} size={28} status />
            <span className="grow ellipsis">{u.display_name}</span>
            {friends[u.id]?.state === "friend" && <span className="muted small">friend</span>}
          </button>
        ))}
      </div>
      <div className="modal-actions">
        <button className="btn" onClick={() => closeModal()}>
          Cancel
        </button>
      </div>
    </div>
  );
}

/** A party: its chat. During its call the chat stays just the chat (the green call band has
 *  Return to call); the call itself is on the call screen. */
export function PartyView({ channel }: { channel: Channel }) {
  return <ChatView key={channel.id} channel={channel} />;
}

/** Who's in a party (the member list button in a party). */
export function PartyMembers({ channel }: { channel: Channel }) {
  const me = useStore((s) => s.me)!;
  const users = useStore((s) => s.users);
  const voice = useStore((s) => s.voiceStates);
  const owner = channel.owner_id === me.id;
  const people = (channel.recipients || []).map((r) => ({
    ...r,
    ...users[r.id],
  }));
  return (
    <aside className="member-list party-members">
      <div className="member-group">In this party — {people.length}</div>
      {people.map((u) => (
        <div key={u.id} className="member">
          <Avatar user={u} size={32} status />
          <span className="ellipsis grow">
            {u.display_name}
            {u.id === channel.owner_id && (
              <span className="muted small"> · Leader</span>
            )}
          </span>
          {voice[u.id]?.channel_id === channel.id && (
            <Icon name="speaker" size={16} className="green" />
          )}
          {owner && u.id !== me.id && (
            <button
              className="icon-btn small"
              title={`Remove ${u.display_name}`}
              onClick={() => partyRemove(channel, u.id, u.display_name)}
            >
              <Icon name="x" size={14} />
            </button>
          )}
        </div>
      ))}
      {people.length < PARTY_MAX && (
        <button
          className="btn small"
          style={{ margin: 8 }}
          onClick={() => openModal({ kind: "party", partyId: channel.id })}
        >
          New party with more people
        </button>
      )}
    </aside>
  );
}

export function partyRemove(channel: Channel, userId: string, name: string) {
  openModal({
    kind: "confirm",
    title: `Remove ${name}?`,
    body: `${name} will be taken out of ${channel.name} and can't get back in, and everything ${name} wrote in it will be deleted.`,
    danger: true,
    confirmLabel: "Remove",
    onConfirm: () =>
      api(`/api/parties/${channel.id}/members/${userId}`, { method: "DELETE" })
        .then(() => toast(`${name} removed`))
        .catch((e) => toast(e.message, "error")),
  });
}

export function leaveParty(channel: Channel) {
  const me = useStore.getState().me!;
  openModal({
    kind: "confirm",
    title: "Leave party",
    body: `Are you sure you want to leave ${channel.name}? You can't get back in, and your messages in it will be deleted.`,
    danger: true,
    confirmLabel: "Leave",
    onConfirm: async () => {
      await api(`/api/parties/${channel.id}/members/${me.id}`, { method: "DELETE" });
      selectChannel("@parties", null);
    },
  });
}

export function deleteParty(channel: Channel, links = 0) {
  openModal({
    kind: "confirm",
    title: "Delete party",
    body: `Delete ${channel.name} and its chat for everyone? You can always start a new one.` + (links ? " An invite link for this party is still out: people who use it will join Llamble without the party. Cancel the link first if that's not what you want." : ""),
    danger: true,
    confirmLabel: "Delete",
    onConfirm: async () => {
      await api(`/api/parties/${channel.id}`, { method: "DELETE" });
      selectChannel("@parties", null);
    },
  });
}

/** The ⋯ menu items for a party. */
export function partyMenuItems(channel: Channel) {
  const me = useStore.getState().me!;
  const owner = channel.owner_id === me.id;
  const items: { label: string; onClick: () => void; danger?: boolean }[] = [
    {
      label: "New party with more people",
      onClick: () => openModal({ kind: "party", partyId: channel.id }),
    },
    ...(featureOn("calls") ? [{ label: "Ring everyone", onClick: () => void startCall(channel.id) }] : []),
  ];
  if (owner)
    items.push({
      label: "Rename party",
      onClick: () =>
        openModal({
          kind: "prompt",
          title: "Rename party",
          label: "Name",
          initial: channel.name,
          confirmLabel: "Rename",
          onSubmit: (v) =>
            api(`/api/parties/${channel.id}`, {
              method: "PATCH",
              body: { name: v },
            }).then(() => {}),
        }),
    });
  items.unshift({ label: "Party page", onClick: () => openModal({ kind: "partyPage", partyId: channel.id }) });
  items.push({ label: "Leave party", danger: true, onClick: () => leaveParty(channel) });
  if (owner) items.push({ label: "Delete party", danger: true, onClick: () => deleteParty(channel) });
  return items;
}
