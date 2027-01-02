import { featureOn } from "../features";
import { partyMenuItems } from "./Friends";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api } from "../api";
import { can, memberName, setMessages, useStore } from "../store";
import { P, type Channel, type Message } from "../types";
import { openMenu, openModal, toast, useUI } from "../ui";
import { Composer, type ComposerHandle } from "./Composer";
import { Avatar, BotTag, Icon, PartyAvatar, formatDay } from "./common";
import { MessageItem } from "./MessageItem";
import { openTalk, playRow, stopWalkie, useWalkieRow } from "../walkie";
import { useCallsIn, userMenu } from "./Sidebar";
import { joinVoice, useVoice } from "../voice";
import { WalkieButton } from "./Walkie";
import { hangUp, showCallScreen, startCall, urgentCall } from "../calls";
import { ChatGameButton } from "./GameHub";
import { CallTimer } from "./Calls";

const EMPTY: Message[] = [];

export function ChatView({ channel }: { channel: Channel }) {
  const me = useStore((s) => s.me)!;
  const other = useStore((s) => (channel.kind === "dm" ? channel.recipients?.find((r) => r.id !== me.id) : undefined));
  const otherUser = useStore((s) => (other ? s.users[other.id] || other : undefined));
  const memberListOpen = useStore((s) => s.memberListOpen);
  const [dragging, setDragging] = useState(false);
  const composer = useRef<ComposerHandle>(null);
  const [search, setSearch] = useState("");
  const [results, setResults] = useState<Message[] | null>(null);
  const inCall = useVoice((v) => v.channelId === channel.id);
  const mayCall = useCallsIn(channel.id);

  const runSearch = async (q: string) => {
    if (q.trim().length < 2) return setResults(null);
    setResults(await api(`/api/channels/${channel.id}/search?q=${encodeURIComponent(q)}`));
  };

  const title = channel.kind === "dm" ? otherUser?.display_name ?? "Direct Message" : channel.name;
  const party = channel.kind === "party";
  const inPartyVoice = useStore((s) => (party ? Object.values(s.voiceStates).filter((x) => x.channel_id === channel.id).length : 0));

  return (
    <div
      className="chat"
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes("Files")) {
          e.preventDefault();
          setDragging(true);
        }
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node)) setDragging(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragging(false);
        if (e.dataTransfer.files.length) composer.current?.addFiles(Array.from(e.dataTransfer.files));
      }}
    >
      <header className="chat-header">
        {channel.kind === "dm" && otherUser ? (
          // tap their name for their profile; hold (right-click) for what you can do with them
          <span
            className="chat-person clickable"
            onClick={() => openModal({ kind: "profile", userId: otherUser.id, guildId: null })}
            onContextMenu={(e) => (e.preventDefault(), userMenu(e, otherUser.id, null))}
          >
            <Avatar user={otherUser} size={24} status />
            <span className="chat-title">{title}</span>
          </span>
        ) : (
          <>
            {party ? (
              <span className="chat-person clickable" onClick={() => openModal({ kind: "partyPage", partyId: channel.id })}>
                <PartyAvatar iconId={channel.icon_file_id} size={24} />
                <span className="chat-title">{title}</span>
              </span>
            ) : (
              <>
                <span className="chat-head-emoji">💬</span>
                <span className="chat-title">{title}</span>
              </>
            )}
          </>
        )}
        {channel.locked && <span className="muted small" title="Locked: only staff can come in">🔒 Locked</span>}
        {otherUser?.is_bot && <BotTag />}
        {channel.topic && <span className="chat-topic ellipsis">{channel.topic}</span>}
        <div className="grow" />
        {(channel.kind === "dm" || party) && !otherUser?.is_bot && <WalkieButton channelId={channel.id} name={title} head />}
        {channel.kind === "dm" && mayCall && !otherUser?.is_bot && (
          inCall ? null : (
            <button
              className="icon-btn head-call"
              title={`Call ${title} (press and hold for an urgent call)`}
              onClick={() => startCall(channel.id)}
              onContextMenu={(e) => {
                e.preventDefault();
                urgentCall({ channelId: channel.id, name: title });
              }}
            >
              <Icon name="phone" size={20} />
            </button>
          )
        )}
        {party && mayCall && !inCall && (
          <button className="btn small green" title={inPartyVoice ? "Join the party's call" : "Call everyone in the party"} onClick={() => (inPartyVoice ? joinVoice(channel.id) : startCall(channel.id))}>
            <Icon name="phone" size={16} /> {inPartyVoice ? `Join call (${inPartyVoice} in)` : "Call"}
          </button>
        )}
        {(channel.kind === "dm" || party) && !otherUser?.is_bot && <ChatGameButton channelId={channel.id} />}
        {(channel.guild_id || party) && (
          <button className={"icon-btn" + (memberListOpen ? " on" : "")} title="Member list" onClick={() => (localStorage.setItem("llamble.memberList", memberListOpen ? "0" : "1"), useStore.setState({ memberListOpen: !memberListOpen }))}>
            <Icon name="users" size={20} />
          </button>
        )}
        <button
          className="icon-btn"
          title="More"
          onClick={(e) => {
            const items: { label: string; onClick: () => void; danger?: boolean }[] = [
              { label: "Select messages to delete", onClick: () => useUI.setState({ selecting: { channelId: channel.id, ids: [] } }) },
            ];
            if (party) items.unshift(...partyMenuItems(channel));
            if (channel.guild_id && can(channel.guild_id, P.MANAGE_GUILD))
              items.push({
                label: "Clear all messages in this space",
                danger: true,
                onClick: () =>
                  openModal({
                    kind: "confirm",
                    title: `Clear #${channel.name}?`,
                    body: "Every message in this space is deleted for everyone. This can't be undone.",
                    danger: true,
                    confirmLabel: "Clear space",
                    onConfirm: () => api(`/api/channels/${channel.id}/messages/all`, { method: "DELETE" }),
                  }),
              });
            if (otherUser?.is_bot)
              items.push({
                label: "Clear this AI conversation",
                danger: true,
                onClick: () =>
                  openModal({
                    kind: "confirm",
                    title: "Clear your chat with the AI?",
                    body: "Deletes the whole conversation. The AI starts fresh.",
                    danger: true,
                    confirmLabel: "Clear",
                    onConfirm: () => api(`/api/channels/${channel.id}/messages/all`, { method: "DELETE" }),
                  }),
              });
            const r = e.currentTarget.getBoundingClientRect();
            openMenu({ clientX: r.left - 180, clientY: r.bottom + 4 }, items);
          }}
        >
          <Icon name="more" size={20} />
        </button>
        <div className="search-box">
          <input
            placeholder="Search"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") runSearch(search);
              if (e.key === "Escape") {
                setSearch("");
                setResults(null);
              }
            }}
          />
          <Icon name="search" size={14} />
        </div>
      </header>
      <div className="chat-body">
        <div className="chat-col">
          <MessageList channel={channel} />
          <TypingBar channelId={channel.id} guildId={channel.guild_id} />
          <SelectBar channelId={channel.id} />
          <Composer ref={composer} channel={channel} placeholder={channel.kind === "dm" ? `Message @${title}` : party || channel.kind !== "text" ? `Message ${channel.name}` : `Message #${channel.name}`} />
        </div>
        {results && (
          <div className="search-results">
            <div className="search-results-head">
              {results.length} results
              <button className="icon-btn" onClick={() => setResults(null)}>
                <Icon name="x" size={16} />
              </button>
            </div>
            {results.map((m) => (
              <div key={m.id} className="search-hit" onClick={() => useUI.setState({ jumpTo: m.id })}>
                <MessageItem msg={m} guildId={channel.guild_id} compact={false} readOnly />
              </div>
            ))}
          </div>
        )}
      </div>
      {dragging && (
        <div className="drop-overlay">
          <div>
            <Icon name="attach" size={40} />
            <h3>Upload to {channel.kind === "dm" || party ? title : (channel.kind === "text" ? "#" : "") + channel.name}</h3>
          </div>
        </div>
      )}
    </div>
  );
}

function TypingBar({ channelId, guildId }: { channelId: string; guildId: string | null }) {
  const typing = useStore((s) => s.typing[channelId]);
  const users = useStore((s) => s.users);
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => tick((x) => x + 1), 2000);
    return () => clearInterval(t);
  }, []);
  const now = Date.now();
  const ids = Object.entries(typing || {})
    .filter(([, exp]) => exp > now)
    .map(([id]) => id);
  if (!ids.length) return <div className="typing-bar" />;
  const names = ids.map((id) => memberName(guildId, users[id]));
  const text = names.length === 1 ? `${names[0]} is typing…` : names.length === 2 ? `${names[0]} and ${names[1]} are typing…` : "Several people are typing…";
  return (
    <div className="typing-bar">
      <span className="dots">
        <i />
        <i />
        <i />
      </span>
      {text}
    </div>
  );
}

function shouldGroup(prev: Message | undefined, m: Message) {
  return !!prev && prev.author.id === m.author.id && !m.reply_to && m.created_at - prev.created_at < 7 * 60 * 1000 && new Date(prev.created_at).toDateString() === new Date(m.created_at).toDateString();
}

function MessageList({ channel }: { channel: Channel }) {
  const msgs = useStore((s) => s.messages[channel.id]) || EMPTY;
  const hasMore = useStore((s) => s.hasMore[channel.id] ?? true);
  const loaded = useStore((s) => !!s.messages[channel.id]);
  const scroller = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const atBottom = useRef(true);
  const loadingOlder = useRef(false);
  const prevHeight = useRef<number | null>(null);
  const [firstUnread] = useState(() => useStore.getState().readStates[channel.id] || null);
  const jumpTo = useUI((s) => s.jumpTo);

  const load = useCallback(
    async (before?: string) => {
      const q = before ? `?before=${before}&limit=50` : "?limit=50";
      const page: Message[] = await api(`/api/channels/${channel.id}/messages${q}`);
      setMessages(channel.id, page.reverse(), page.length === 50, !before);
    },
    [channel.id],
  );

  useEffect(() => {
    if (loaded) return;
    // a voice space's chat opens as soon as the server knows you're in the space: try again
    // for a moment if it doesn't yet
    let tries = 0;
    let t: ReturnType<typeof setTimeout>;
    const go = () =>
      load().catch((e: any) => {
        if (channel.kind === "voice" && e?.status === 403 && tries++ < 5) t = setTimeout(go, 500);
      });
    go();
    return () => clearTimeout(t);
  }, [loaded, load]);

  // acknowledge (mark read) while viewing
  const lastId = msgs.length ? msgs[msgs.length - 1].id : null;
  useEffect(() => {
    if (!lastId || lastId.startsWith("pending")) return;
    const read = useStore.getState().readStates[channel.id];
    if (read && read >= lastId) return;
    const t = setTimeout(() => {
      if (document.hasFocus()) api(`/api/channels/${channel.id}/ack`, { body: { message_id: lastId } }).catch(() => {});
    }, 400);
    return () => clearTimeout(t);
  }, [lastId, channel.id]);
  useEffect(() => {
    const f = () => {
      const s = useStore.getState();
      const l = s.messages[channel.id]?.at(-1);
      if (l && !l.pending && (!s.readStates[channel.id] || s.readStates[channel.id] < l.id)) api(`/api/channels/${channel.id}/ack`, { body: { message_id: l.id } }).catch(() => {});
    };
    window.addEventListener("focus", f);
    return () => window.removeEventListener("focus", f);
  }, [channel.id]);

  // keep pinned to bottom, preserve position when prepending
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (prevHeight.current !== null) {
      el.scrollTop = el.scrollHeight - prevHeight.current;
      prevHeight.current = null;
      loadingOlder.current = false;
    } else if (atBottom.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [msgs]);

  useEffect(() => {
    const el = scroller.current;
    const content = inner.current;
    if (!el || !content) return;
    const ro = new ResizeObserver(() => {
      if (atBottom.current) el.scrollTop = el.scrollHeight;
    });
    ro.observe(content);
    return () => ro.disconnect();
  }, []);

  // going to one message (a reply, a search hit, a mention): if it's further back than what's
  // loaded, load older pages until it shows up (a few at most)
  const jumpTries = useRef(0);
  const [jumpTick, setJumpTick] = useState(0);
  useEffect(() => {
    if (!jumpTo) return;
    const node = document.getElementById("msg-" + jumpTo);
    if (node) {
      jumpTries.current = 0;
      atBottom.current = false;
      node.scrollIntoView({ block: "center" });
      node.classList.add("flash");
      setTimeout(() => node.classList.remove("flash"), 1500);
      useUI.setState({ jumpTo: null });
      return;
    }
    if (!loaded) return; // still loading the chat: try again when it's in
    const oldest = msgs.find((m) => !m.pending);
    if (loadingOlder.current) return; // a page is on its way: this runs again when it's in
    if (hasMore && oldest && jumpTries.current < 20) {
      jumpTries.current++;
      loadingOlder.current = true;
      load(oldest.id)
        .catch(() => {})
        .finally(() => {
          loadingOlder.current = false;
          setJumpTick((n) => n + 1); // look again now the page is in
        });
      return;
    }
    jumpTries.current = 0;
    useUI.setState({ jumpTo: null });
  }, [jumpTo, msgs, loaded, hasMore, jumpTick]);

  const onScroll = () => {
    const el = scroller.current!;
    atBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
    if (el.scrollTop < 300 && hasMore && !loadingOlder.current && msgs.length) {
      loadingOlder.current = true;
      prevHeight.current = el.scrollHeight;
      const oldest = msgs.find((m) => !m.pending);
      load(oldest?.id).catch(() => {
        loadingOlder.current = false;
        prevHeight.current = null;
      });
    }
  };

  const canSend = can(channel.guild_id, P.SEND);
  let lastDay = "";
  let unreadShown = false;
  return (
    <div className="messages" ref={scroller} onScroll={onScroll}>
      <div ref={inner} className="messages-inner">
        {!hasMore && <ChannelStart channel={channel} />}
        {hasMore && loaded && <div className="loading-more">Loading…</div>}
        {msgs.map((m, i) => {
          const day = new Date(m.created_at).toDateString();
          const showDay = day !== lastDay;
          lastDay = day;
          const showUnread = !unreadShown && firstUnread && !m.pending && m.id > firstUnread && m.author.id !== useStore.getState().me?.id;
          if (showUnread) unreadShown = true;
          // Walkies don't fill the chat: a run of them is one line, with what you missed
          // (what's turned off for this instance isn't shown; it isn't deleted by hiding it)
          if ((m.voice?.walkie && !useStore.getState().config.walkie?.on) || (m.voice?.voicemail && !featureOn("calls"))) return null;
          const walkie = !!m.voice?.walkie && !m.pending;
          if (walkie && msgs[i - 1]?.voice?.walkie && !showDay && !showUnread) return null;
          let run: typeof msgs = [];
          if (walkie) {
            let j = i + 1;
            while (j < msgs.length && msgs[j].voice?.walkie && !msgs[j].pending && new Date(msgs[j].created_at).toDateString() === day && msgs[j - 1].id !== firstUnread) j++;
            run = msgs.slice(i, j);
          }
          return (
            <div key={m.nonce && m.pending ? "p" + m.nonce : m.id}>
              {showDay && (
                <div className="day-sep">
                  <span>{formatDay(m.created_at)}</span>
                </div>
              )}
              {showUnread && (
                <div className="unread-sep">
                  <span>NEW</span>
                </div>
              )}
              {walkie ? <WalkieLine channelId={channel.id} run={run} /> : <MessageItem msg={m} guildId={channel.guild_id} compact={!showDay && !showUnread && !msgs[i - 1]?.voice?.walkie && shouldGroup(msgs[i - 1], m)} />}
            </div>
          );
        })}
        {!canSend && <div className="muted small pad">You can read this space but can't send messages here.</div>}
      </div>
    </div>
  );
}

/** "3 Walkie messages · 2 new ▶ Play · Open": the quick way back to what was said. */
function WalkieLine({ channelId, run }: { channelId: string; run: Message[] }) {
  const me = useStore((s) => s.me?.id);
  const [heard, setHeard] = useState<string[]>([]);
  const playing = useWalkieRow((w) => !!w.playing && run.some((m) => m.id === w.playing));
  useEffect(() => {
    const on = (e: Event) => setHeard((h) => [...h, (e as CustomEvent).detail as string]);
    window.addEventListener("llamble-voicemail-heard", on);
    return () => window.removeEventListener("llamble-voicemail-heard", on);
  }, []);
  const theirs = run.filter((m) => m.author.id !== me);
  const missed = theirs.filter((m) => !m.voice!.acks.includes(me ?? "") && !heard.includes(m.id));
  const names = [...new Set(run.map((m) => (m.author.id === me ? "You" : m.author.display_name)))].join(", ");
  const list = (missed.length ? missed : theirs).flatMap((m) => (m.attachments[0] ? [{ id: m.id, file: m.attachments[0].id, urgent: !!m.voice?.urgent }] : []));
  return (
    <div className={"wk-chatline" + (missed.length ? " new" : "")}>
      <Icon name="walkie" size={16} />
      <span className="grow ellipsis">
        <b>
          {run.length} Walkie message{run.length > 1 ? "s" : ""}
        </b>{" "}
        <span className="muted small">
          {names}
          {missed.length ? ` · ${missed.length} new` : ""}
        </span>
      </span>
      {list.length > 0 && (
        <button type="button" className="btn small" onClick={() => (playing ? stopWalkie() : playRow(list))}>
          <Icon name={playing ? "pause" : "play"} size={13} /> {playing ? "Stop" : "Play"}
        </button>
      )}
      <button type="button" className="btn small link" onClick={() => openTalk(channelId)}>
        Open
      </button>
    </div>
  );
}

function ChannelStart({ channel }: { channel: Channel }) {
  const me = useStore((s) => s.me);
  const other = channel.recipients?.find((r) => r.id !== me?.id);
  const bot = useStore((s) => s.config.bot);
  return (
    <div className="channel-start">
      {channel.kind === "party" ? (
        <>
          <PartyAvatar iconId={channel.icon_file_id} size={80} />
          <h1>{channel.name}</h1>
          <p className="muted">The start of this party. Press Call up top to ring everyone.</p>
        </>
      ) : channel.kind === "dm" ? (
        <>
          <Avatar user={other} size={80} />
          <h1>{other?.display_name}</h1>
          <p className="muted">
            This is the beginning of your direct message history with <b>{other?.display_name}</b>.
            {other?.is_bot && " It's an AI — just type to chat. Replies are generated with llama.cpp on a lent GPU or the server."}
          </p>
        </>
      ) : (
        <>
          <div className="channel-start-icon"><span style={{ fontSize: 36 }}>{channel.kind === "watch" ? "🍿" : "💬"}</span></div>
          <h1>Welcome to {channel.kind === "text" ? "#" : ""}{channel.name}!</h1>
          <p className="muted">This is the start of {channel.kind === "text" ? `#${channel.name}` : channel.kind === "watch" ? "this Watch Party's chat" : "this space's chat"}.{bot ? ` Mention @${bot.name} to ask the AI (if it's enabled here).` : ""}</p>
        </>
      )}
    </div>
  );
}

function SelectBar({ channelId }: { channelId: string }) {
  const sel = useUI((s) => (s.selecting?.channelId === channelId ? s.selecting : null));
  if (!sel) return null;
  const done = () => useUI.setState({ selecting: null });
  return (
    <div className="select-bar">
      <span className="grow">{sel.ids.length ? `${sel.ids.length} selected` : "Click messages to select them"}</span>
      <button
        className="btn small red"
        disabled={!sel.ids.length}
        onClick={() =>
          api(`/api/channels/${channelId}/messages/bulk-delete`, { body: { ids: sel.ids } })
            .then((r) => {
              toast(`Deleted ${r.deleted} message${r.deleted === 1 ? "" : "s"}`);
              done();
            })
            .catch((e) => toast(e.message, "error"))
        }
      >
        Delete {sel.ids.length || ""}
      </button>
      <button className="btn small" onClick={done}>
        Cancel
      </button>
    </div>
  );
}
