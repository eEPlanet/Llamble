// Apps: the Apps library (Home → Apps), an app's own page and its spaces in servers, the frame
// that runs an app's screens (sandboxed, like web games) and answers their messages (the
// bridge, APP_PROTOCOL section 4), Llamble's place picker, share cards in chats, bookmarks on
// the rail, phone apps in Devices, My data in apps, and Apps on this Llamble for admins.
import { useEffect, useRef, useState } from "react";
import { api, ApiError, media, session } from "../api";
import { appInfo, joinLobby, loadLobbies, openLobby, setLobbyInServer, isBookmarked, listen, loadApps, loadBookmarks, openApp, openAppLink, openAppSpace, openPlace, PERMISSION_TEXT, pickPlace, runText, toggleBookmark, useApps, type AppInfo, type AppLobby, type Bookmark, type Door, type Place } from "../apps";
import { can, openHome, selectChannel, useStore } from "../store";
import type { Channel } from "../types";
import { P } from "../types";
import { closeModal, copy, openMenu, openModal, toast } from "../ui";
import { ChatView } from "./ChatView";
import { Avatar, Icon } from "./common";
import { joinVoice, leaveVoice, useVoice } from "../voice";
import { useIsPhone } from "../phone";
import { memberName } from "../store";
import { DeviceAppTiles } from "./DeviceApps";
import { MyLicenses } from "./GameHub";

/** Doors that lead to a place: a space in a server, or a lobby. */
const placed = (d: Door) => d.kind === "space" || d.kind === "lobby";

function useBusy() {
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<any>) => {
    setBusy(true);
    try {
      return await f();
    } catch (e: any) {
      toast(e.message || "Something went wrong.", "error");
    } finally {
      setBusy(false);
    }
  };
  return { busy, run };
}

export function AppIcon({ app, size = 48 }: { app: { name?: string; icon?: string | null }; size?: number }) {
  if (app.icon) return <img className="app-icon" src={media(app.icon)} width={size} height={size} alt="" draggable={false} />;
  return (
    <span className="app-icon app-icon-letter" style={{ width: size, height: size, fontSize: size * 0.45 }}>
      {(app.name || "?").slice(0, 1).toUpperCase()}
    </span>
  );
}

// ---------------------------------------------------------------- the frame and its bridge

/** An app's screens in a sandboxed frame (no access to Llamble or your sign-in). Llamble holds
 *  every message for the screens until they say hello, accepts messages only from this frame,
 *  and does every call for them. */
export function AppFrame({ app, door }: { app: string; door: Door }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const [src, setSrc] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [run, setRun] = useState<string>("running");
  const key = `${app}|${door.kind}|${door.place || ""}|${door.screen || ""}|${JSON.stringify(door.params ?? null)}`;
  useEffect(() => {
    let gone = false;
    setSrc(null);
    setErr(null);
    api(`/api/apps/${app}/open`, { body: { door: door.kind, place: door.place || null, screen: door.screen || null } })
      .then((r) => {
        if (gone) return;
        setRun(r.status?.state === "running" ? "running" : "starting");
        const hash = door.screen ? `#${door.screen}${door.params ? "?" + encodeURIComponent(JSON.stringify(door.params)) : ""}` : "";
        setSrc(`${session.server}${r.url}${hash}`);
      })
      .catch((e) => !gone && setErr(e.message));
    return () => {
      gone = true;
    };
  }, [key]);
  // the heartbeat: someone is in the app, so its program keeps running (it stops after a while
  // with nobody in it, and starts again when someone opens it); every second while it starts
  useEffect(() => {
    if (!src) return;
    let gone = false;
    let t: ReturnType<typeof setTimeout> | undefined;
    const beat = async () => {
      let state = "running";
      try {
        const r = await api(`/api/apps/${app}/here`, { body: { door: door.kind, place: placed(door) ? door.place || null : null } });
        state = r.status?.state || "running";
      } catch {}
      if (gone) return;
      setRun(state === "stopped" ? "starting" : state);
      t = setTimeout(beat, state === "running" || state === "crashed" ? 30_000 : 1_000);
    };
    beat();
    return () => {
      gone = true;
      clearTimeout(t);
    };
  }, [src]);
  useEffect(() => {
    if (!src) return;
    let helloSeen = false;
    let held: any[] = [];
    const win = () => ref.current?.contentWindow;
    const post = (m: any) => {
      if (!helloSeen) return held.push(m);
      win()?.postMessage(JSON.stringify(m), "*");
    };
    const place = placed(door) ? door.place || null : null;
    const onMessage = async (ev: MessageEvent) => {
      if (!win() || ev.source !== win()) return;
      let m = ev.data;
      if (typeof m === "string") {
        try {
          m = JSON.parse(m);
        } catch {
          return;
        }
      }
      if (!m || typeof m !== "object" || !m.op) return;
      if (m.op === "hello") {
        try {
          const ctx = await api(`/api/apps/${app}/context`, { body: { door: door.kind, place, screen: door.screen || null } });
          ctx.theme = { mode: document.documentElement.dataset.theme === "light" ? "light" : "dark" };
          helloSeen = true;
          post(ctx);
          for (const h of held) post(h);
          held = [];
        } catch (e: any) {
          setErr(e.message);
        }
        return;
      }
      if (!helloSeen) return;
      if (m.op === "call") {
        try {
          const r = await api(`/api/apps/${app}/call`, { body: { method: m.method, params: m.params ?? {}, place: m.place || place, door: door.kind } });
          post({ op: "result", id: m.id, ok: !!r.ok, result: r.result, error: r.error });
        } catch (e: any) {
          post({ op: "result", id: m.id, ok: false, error: { code: "internal", message: e.message } });
        }
      } else if (m.op === "upload") {
        try {
          const q = `?name=${encodeURIComponent(m.name || "upload")}&mime=${encodeURIComponent(m.mime || "")}`;
          const res = await fetch(`${session.server}/api/apps/${app}/upload${q}`, { method: "POST", headers: { Authorization: `Bearer ${session.token}` }, body: m.data });
          const r = await res.json();
          post({ op: "uploaded", id: m.id, ok: !!r.ok, upload: r.upload, error: r.error || (res.ok ? undefined : { code: "internal", message: "Upload failed" }) });
        } catch {
          post({ op: "uploaded", id: m.id, ok: false, error: { code: "internal", message: "Upload failed" } });
        }
      } else if (m.op === "pick_place") {
        const r = await api(`/api/apps/${app}/places`).catch(() => ({ places: [] }));
        const p = await pickPlace(app, Array.isArray(m.kinds) ? m.kinds : ["space", "dm", "party"], r.places);
        post({ op: "picked", id: m.id, place: p });
      } else if (m.op === "open_place" && typeof m.place === "string") {
        openPlace(m.place);
      } else if (m.op === "close") {
        if (!placed(door)) openHome();
      }
    };
    window.addEventListener("message", onMessage);
    const stop = listen(app, (msg) => post(msg));
    return () => {
      window.removeEventListener("message", onMessage);
      stop();
    };
  }, [src]);
  if (err) return <div className="app-frame-msg muted">{err}</div>;
  if (!src) return <div className="app-frame-msg muted">Opening…</div>;
  return (
    <>
      {run !== "running" && <div className={"app-run-bar small" + (run === "crashed" ? " form-error" : " muted")}>{run === "crashed" ? "This app keeps stopping. An admin can start it again." : runText(run)}</div>}
      <iframe ref={ref} key={src} className="app-frame" src={src} sandbox="allow-scripts" allow="camera; clipboard-write; fullscreen" title="App" />
    </>
  );
}

/** Llamble's own place picker: the spaces, DMs and parties an app can share to. */
export function AppPlacePicker() {
  const p = useApps((s) => s.picker);
  if (!p) return null;
  const done = (x: Place | null) => {
    useApps.setState({ picker: null });
    p.resolve(x);
  };
  const icon = (k: string) => ({ space: "#", dm: "@", party: "🎉", meetup: "⏱" } as any)[k] || "•";
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && done(null)}>
      <div className="modal">
        <h2>Share to…</h2>
        {!p.places.length && <p className="muted">Nowhere to share yet. Start a DM or a party, or add this app to a server.</p>}
        <div className="app-places">
          {p.places.map((x) => (
            <button key={x.id} className="btn secondary app-place" onClick={() => done(x)}>
              {icon(x.kind)} {x.name}
              {x.server && <span className="muted small"> · {x.server.name}</span>}
            </button>
          ))}
        </div>
        <div className="modal-foot">
          <button className="btn link" onClick={() => done(null)}>
            Cancel
          </button>
        </div>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- an app's page, its spaces

/** An app opened on its own page (library, bookmark, shortcut, notice). */
export function AppView({ app }: { app: string }) {
  const open = useApps((s) => s.open);
  const info = useApps((s) => s.apps.find((a) => a.id === app));
  useApps((s) => s.bookmarks);
  useEffect(() => {
    if (!info) loadApps();
  }, [app]);
  const door: Door = open?.app === app ? open.door : { kind: "home" };
  const bm: Bookmark = { kind: "app", app, target: "" };
  return (
    <div className="app-view">
      <div className="app-bar">
        {info && <AppIcon app={info} size={22} />}
        <span className="grow bold">{info?.name ?? "App"}</span>
        <button className="btn small secondary" onClick={() => toggleBookmark(bm).catch((e) => toast(e.message, "error"))} title="Keep it on the left rail">
          {isBookmarked(bm) ? "Remove bookmark" : "Bookmark"}
        </button>
        <button className="icon-btn" title="Close" aria-label="Close" onClick={() => openHome()}>
          <Icon name="x" size={18} />
        </button>
      </div>
      <AppFrame key={open?.n ?? 0} app={app} door={door} />
    </div>
  );
}

/** An app space in a server: the app, filtered to this space; its chat holds share cards. */
export function AppSpaceView({ channel }: { channel: Channel }) {
  const app = (channel as any).app_id as string;
  const info = useApps((s) => s.apps.find((a) => a.id === app));
  const pending = useApps((s) => s.spaceDoor[channel.id]);
  const [chat, setChat] = useState(false);
  useApps((s) => s.bookmarks);
  useEffect(() => {
    if (!info) loadApps();
  }, [app]);
  const door: Door = { kind: "space", place: channel.id, screen: pending?.screen || null, params: pending?.params };
  const bm: Bookmark = { kind: "space", app, target: channel.id };
  return (
    <div className="app-view">
      <div className="app-bar">
        {info && <AppIcon app={info} size={22} />}
        <span className="grow bold">{channel.name}</span>
        <button className="btn small secondary" onClick={() => toggleBookmark(bm).catch((e) => toast(e.message, "error"))}>
          {isBookmarked(bm) ? "Remove bookmark" : "Bookmark"}
        </button>
        <button className={"btn small" + (chat ? " primary" : " secondary")} onClick={() => setChat(!chat)} title="Links people shared here">
          Chat
        </button>
      </div>
      <div className="app-space-body">
        {info ? <AppFrame key={pending?.n ?? 0} app={app} door={door} /> : <div className="app-frame-msg muted">This app isn't installed here anymore.</div>}
        {chat && (
          <div className="app-space-chat">
            <ChatView channel={channel} />
          </div>
        )}
      </div>
    </div>
  );
}

/** A share card in a chat: a link back into the app. */
export function AppCardEmbed({ e }: { e: any }) {
  const installed = useApps((s) => s.apps.some((a) => a.id === e.app));
  return (
    <div className="app-card">
      <div className="app-card-head">
        <AppIcon app={{ name: e.app_name, icon: e.icon }} size={20} />
        <span className="muted small">{e.app_name}</span>
      </div>
      {e.title && <div className="bold">{e.title}</div>}
      {e.body && <div className="small">{e.body}</div>}
      <button className="btn small primary" disabled={!installed} onClick={() => openAppLink(e.app, e.open, e.place)}>
        {installed ? "Open" : "Not on this Llamble"}
      </button>
    </div>
  );
}

// ---------------------------------------------------------------- the rail

/** Bookmarks on the left rail: apps, app spaces (with a server mark), launch shortcuts (arrow). */
export function AppRail() {
  const list = useApps((s) => s.bookmarks);
  const selected = useStore((s) => s.selectedGuild);
  useEffect(() => {
    loadBookmarks();
    loadApps();
  }, []);
  const go = (b: Bookmark) => {
    if (b.kind === "lobby" && b.lobby) openLobby(b.lobby.id);
    else if (b.kind === "space" && b.space) openAppSpace(b.space.guild_id, b.space.id);
    else if (b.kind === "shortcut" && b.shortcut) openApp(b.app, { kind: "shortcut", screen: b.shortcut.screen });
    else openApp(b.app);
  };
  return (
    <>
      <OpenLobbiesRail />
      {list.map((b) => (
        <div key={`${b.kind}|${b.app}|${b.target}`} className="guild-wrap">
          <button
            className={"guild-btn app-rail-btn" + (b.kind === "app" && selected === "@app:" + b.app ? " active" : "")}
            title={b.kind === "lobby" ? `${b.lobby?.name} (${b.name})` : b.kind === "space" ? `${b.space?.name} (${b.name})` : b.kind === "shortcut" ? `${b.shortcut?.name} (${b.name})` : b.name}
            onClick={() => go(b)}
            onContextMenu={(e) => openMenu(e, [{ label: "Remove bookmark", onClick: () => toggleBookmark(b).catch((x) => toast(x.message, "error")) }])}
          >
            <AppIcon app={{ name: b.name, icon: b.icon }} size={40} />
            {b.kind === "space" && <span className="app-rail-mark">#</span>}
            {b.kind === "lobby" && <span className="app-rail-mark">★</span>}
            {b.kind === "shortcut" && <span className="app-rail-mark">↗</span>}
          </button>
        </div>
      ))}
      {list.length > 0 && <div className="guild-sep" />}
    </>
  );
}

// ---------------------------------------------------------------- app lobbies

/** Who is in a lobby's space right now: on its voice, or with it open. */
function useLobbyHere(id: string) {
  const voiceStates = useStore((s) => s.voiceStates);
  const readers = useStore((s) => s.viewers[id]);
  const onCall = Object.values(voiceStates).filter((v) => v.channel_id === id);
  const here: any[] = [...onCall, ...(readers || []).filter((u) => !onCall.some((v) => v.user_id === u)).map((u) => ({ user_id: u }))];
  return { onCall, here };
}

/** The two numbers on a space name: everyone here, and how many of them are on voice. */
function LobbyCounts({ id }: { id: string }) {
  const { onCall, here } = useLobbyHere(id);
  if (!here.length) return null;
  return (
    <span className="space-counts">
      <span className="sc-people" title={here.length === 1 ? "1 person here" : `${here.length} people here`}>
        <Icon name="users" size={13} />
        {here.length}
      </span>
      {onCall.length > 0 && (
        <span className="sc-voice" title={`${onCall.length} on voice`}>
          <Icon name="headset" size={13} />
          {onCall.length}
        </span>
      )}
    </span>
  );
}

/** The people on a lobby, with the same marks as any space. A lobby's people all know the
 *  thing it is about, so everyone is named. */
function LobbyPeople({ id }: { id: string }) {
  const { here } = useLobbyHere(id);
  const users = useStore((s) => s.users);
  const speaking = useVoice((v) => v.speaking);
  const inThis = useVoice((v) => v.channelId === id);
  if (!here.length) return null;
  return (
    <div className="voice-users">
      {here.map((v) => (
        <div key={v.user_id} className="voice-user">
          <Avatar user={users[v.user_id]} size={22} status speaking={inThis && speaking.includes(v.user_id)} />
          <span className="ellipsis">{memberName(null, users[v.user_id])}</span>
          {v.channel_id && (
            <span className="vu-mark on-voice" title={v.muted ? "On voice, muted" : "On voice"}>
              <Icon name={v.muted ? "headphones" : "headset"} size={14} />
            </span>
          )}
          {v.muted && <Icon name="micOff" size={14} className="red" />}
          {v.deafened && <Icon name="headsetOff" size={14} className="red" />}
        </div>
      ))}
    </div>
  );
}

/** One lobby as a row in the left bar: its name, who is on it, dimmed when nobody is. */
function LobbyRow({ l, guildId }: { l: AppLobby; guildId?: string }) {
  const active = useStore((s) => s.selectedGuild === (guildId || "@lobby") && s.lastChannel[guildId || "@lobby"] === l.id && !s.guildView[guildId || "@lobby"]);
  const info = useApps((s) => s.apps.find((a) => a.id === l.app));
  const { here } = useLobbyHere(l.id);
  const menu = (e: React.MouseEvent) =>
    guildId ? openMenu(e, [{ label: "Take it out of this server", onClick: () => setLobbyInServer(l.id, guildId, false).catch((x) => toast(x.message, "error")) }]) : undefined;
  return (
    <>
      <div
        className={"channel applobby-row" + (active ? " active" : "") + (here.length ? "" : " quiet")}
        data-lobby={l.id}
        title={`${l.name}: ${info?.name ?? "app"} ${(l.kind_name || "lobby").toLowerCase()}, only for its people`}
        onClick={() => (l.mine ? openLobby(l.id, guildId) : joinLobby(l).catch((x) => toast(x.message, "error")))}
        onContextMenu={menu}
      >
        <span className="channel-icon">{info ? <AppIcon app={info} size={18} /> : "🧩"}</span>
        <span className="ellipsis">{l.name}</span>
        <LobbyCounts id={l.id} />
      </div>
      <LobbyPeople id={l.id} />
    </>
  );
}

/** In a server's list of spaces: the lobbies added to this server that you are one of the
 *  people of. Nobody else in the server sees them. */
export function ServerLobbies({ guildId }: { guildId: string }) {
  const lobbies = useApps((s) => s.lobbies);
  const mine = lobbies.filter((l) => l.mine && l.guilds.includes(guildId));
  if (!mine.length) return null;
  return (
    <div className="server-lobbies">
      {mine.map((l) => (
        <LobbyRow key={l.id} l={l} guildId={guildId} />
      ))}
    </div>
  );
}

/** The rail, under OPEN: an app's own icon while one of its lobbies is open and you are one of
 *  its people (or anyone may walk in). Games use the one general gaming icon; apps don't. */
function OpenLobbiesRail() {
  const lobbies = useApps((s) => s.lobbies);
  const apps = useApps((s) => s.apps);
  const selected = useStore((s) => s.selectedGuild);
  const current = useStore((s) => s.lastChannel["@lobby"]);
  useEffect(() => {
    loadLobbies();
  }, []);
  const open = lobbies.filter((l) => l.open);
  if (!open.length) return null;
  const byApp: Record<string, AppLobby[]> = {};
  for (const l of open) (byApp[l.app] ||= []).push(l);
  const go = (e: React.MouseEvent, list: AppLobby[]) => {
    const pick = (l: AppLobby) => (l.mine ? openLobby(l.id) : joinLobby(l).catch((x) => toast(x.message, "error")));
    if (list.length === 1) pick(list[0]);
    else openMenu(e, list.map((l) => ({ label: l.name, onClick: () => pick(l) })));
  };
  return (
    <>
      {Object.entries(byApp).map(([app, list]) => {
        const info = apps.find((a) => a.id === app);
        return (
          <div key={app} className="guild-wrap">
            <span className={"guild-pill live" + (selected === "@lobby" && list.some((l) => l.id === current) ? " active" : "")} />
            <button
              className={"guild-btn app-rail-btn" + (selected === "@lobby" && list.some((l) => l.id === current) ? " active" : "")}
              data-open-lobbies={app}
              title={list.length === 1 ? `${list[0].name} (${info?.name ?? "app"}): someone is on it now` : `${info?.name ?? "App"}: ${list.length} open now`}
              onClick={(e) => go(e, list)}
            >
              <AppIcon app={{ name: info?.name ?? "App", icon: info?.icon }} size={40} />
              {list.length > 1 && <span className="badge">{list.length}</span>}
            </button>
          </div>
        );
      })}
      <div className="guild-sep" />
    </>
  );
}

/** The left bar while a lobby is open on its own page: your lobbies, open ones first. */
export function LobbySidebar() {
  const lobbies = useApps((s) => s.lobbies);
  useEffect(() => {
    loadLobbies();
    loadApps();
  }, []);
  const open = lobbies.filter((l) => l.open);
  const rest = lobbies.filter((l) => !l.open && l.mine);
  return (
    <>
      <div className="sidebar-header static">App lobbies</div>
      <div className="channel-scroll">
        <div className="category-head"><span className="cat-arrow-space" />OPEN NOW</div>
        {open.length ? open.map((l) => <LobbyRow key={l.id} l={l} />) : <div className="muted small pad">Nobody is on one right now.</div>}
        {rest.length > 0 && <div className="category-head"><span className="cat-arrow-space" />YOURS</div>}
        {rest.map((l) => (
          <LobbyRow key={l.id} l={l} />
        ))}
      </div>
    </>
  );
}

/** A lobby: the app, on the one thing the lobby is about, with the lobby's chat beside it. */
export function AppLobbyView({ channel }: { channel: Channel }) {
  const app = (channel as any).app_id as string;
  const info = useApps((s) => s.apps.find((a) => a.id === app));
  const l = useApps((s) => s.lobbies.find((x) => x.id === channel.id));
  const guilds = useStore((s) => s.guilds);
  const phone = useIsPhone();
  const [chat, setChat] = useState(!phone);
  const inVoice = useVoice((v) => v.channelId === channel.id);
  useApps((s) => s.bookmarks);
  useEffect(() => {
    if (!info) loadApps();
    loadLobbies();
  }, [channel.id]);
  const door: Door = { kind: "lobby", place: channel.id };
  const bm: Bookmark = { kind: "lobby", app, target: channel.id };
  const fail = (e: any) => toast(e.message, "error");
  const servers = (e: React.MouseEvent) =>
    openMenu(
      e,
      Object.values(guilds).map((g: any) => {
        const on = !!l?.guilds.includes(g.id);
        return { label: (on ? "✓ " : "") + g.name, onClick: () => setLobbyInServer(channel.id, g.id, !on).then(() => toast(on ? `Taken out of ${g.name}` : `Added to ${g.name}. Only this lobby's people see it there.`)).catch(fail) };
      }),
    );
  return (
    <div className="app-view app-lobby-view">
      <div className="app-bar">
        {info && <AppIcon app={info} size={22} />}
        <span className="grow">
          <span className="bold">{channel.name}</span>
          <span className="muted small lobby-kind"> {info?.name}{l?.kind_name ? ` · ${l.kind_name} lobby` : ""} · only its people see this</span>
        </span>
        {l?.can.voice && (
          <button className={"btn small" + (inVoice ? " red" : " green")} onClick={() => (inVoice ? leaveVoice() : joinVoice(channel.id).catch(fail))}>
            {inVoice ? "Leave voice" : "Join voice"}
          </button>
        )}
        <button className="btn small secondary" onClick={() => toggleBookmark(bm).catch(fail)} title="Keep it on your left rail. Only you see your bookmarks.">
          {isBookmarked(bm) ? "Remove bookmark" : "Bookmark"}
        </button>
        {l?.can.server_space && (
          <button className="btn small secondary" onClick={servers} title="Show it in one of your servers, to this lobby's people only">
            Add to a server
          </button>
        )}
        <button className={"btn small" + (chat ? " primary" : " secondary")} onClick={() => setChat(!chat)}>
          Chat
        </button>
      </div>
      <div className="app-space-body">
        {info ? <AppFrame key={channel.id} app={app} door={door} /> : <div className="app-frame-msg muted">This app isn't installed here anymore.</div>}
        {chat && (
          <div className="app-space-chat">
            <ChatView channel={channel} />
          </div>
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- Home → Apps

export function AppsPage() {
  const s = useApps();
  const [tab, setTab] = useState<"here" | "mine" | "get">("here");
  useEffect(() => {
    loadApps();
    loadBookmarks();
  }, []);
  return (
    <div className="library apps-page">
      <h1 className="library-title">🧩 Apps</h1>
      {/* the same tabs, in the same order, as Home → Play */}
      <div className="watch-tabs">
        {([["here", "On this Llamble"], ["mine", "You own"], ["get", "Get apps"]] as const).map(([k, v]) => (
          <button key={k} className={"watch-tab" + (tab === k ? " on" : "")} onClick={() => setTab(k)}>
            {v}
          </button>
        ))}
      </div>
      {tab === "mine" ? (
        <MyLicenses only="app" />
      ) : tab === "get" ? (
        s.manager ? (
          <StoreApps />
        ) : (
          <p className="muted">Apps are added by the people who manage this Llamble. Ask an admin to add one.</p>
        )
      ) : !s.loaded ? (
        <p className="muted">Loading…</p>
      ) : !s.apps.length ? (
        <p className="muted">No apps are here yet.{s.manager ? " Look in Get apps." : " Ask an admin to add one."}</p>
      ) : (
        <div className="apps-grid">
          {s.apps.map((a) => (
            <AppTile key={a.id} a={a} />
          ))}
        </div>
      )}
      {tab === "here" && <DeviceAppTiles />}
    </div>
  );
}

function AppTile({ a }: { a: AppInfo }) {
  useApps((s) => s.bookmarks);
  const [phone, setPhone] = useState(false);
  const surfaces = a.surfaces || [];
  const spaceOnly = surfaces.includes("space") && !surfaces.includes("library");
  const servers = Object.values(useStore((s) => s.guilds)).filter((g) => can(g.id, P.MANAGE_CHANNELS));
  const bm: Bookmark = { kind: "app", app: a.id, target: "" };
  return (
    <div className="app-tile game-tile">
      <button className="tile-art" disabled={spaceOnly || !a.can_use} onClick={() => openApp(a.id)} aria-label={`Open ${a.name}`}>
        <AppIcon app={a} size={72} />
      </button>
      <div>
        <div className="bold">
          {a.name} {spaceOnly && <span className="role-chip">Space</span>} {a.kids && <span className="role-chip kid">kids</span>}
        </div>
        {a.studio && <div className="muted small">{a.studio}</div>}
      </div>
      {a.blurb && <p className="small">{a.blurb}</p>}
      {spaceOnly && <p className="muted small">This one works as a space in a server.</p>}
      {!a.can_use && a.why && <p className="muted small">{a.why}</p>}
      {a.status?.state === "crashed" && <p className="form-error small">This app keeps stopping. An admin can start it again.</p>}
      <div className="row gap wrap tile-actions">
        {!spaceOnly && (
          <button className="btn primary small" disabled={!a.can_use} onClick={() => openApp(a.id)}>
            Open
          </button>
        )}
        {!spaceOnly && (
          <button className="btn secondary small" onClick={() => toggleBookmark(bm).catch((e) => toast(e.message, "error"))}>
            {isBookmarked(bm) ? "Remove bookmark" : "Bookmark"}
          </button>
        )}
        {surfaces.includes("space") && servers.length > 0 && (
          <button className="btn secondary small" onClick={() => openModal({ kind: "addAppSpace", app: a.id })}>
            Add to a server
          </button>
        )}
        {a.phone && (
          <button className="btn secondary small" onClick={() => setPhone(!phone)}>
            Get it for your phone
          </button>
        )}
      </div>
      {(a.shortcuts || []).length > 0 && !spaceOnly && (
        <div className="row gap wrap small" style={{ marginTop: 6 }}>
          {(a.shortcuts || []).map((sc) => {
            const b: Bookmark = { kind: "shortcut", app: a.id, target: sc.id };
            return (
              <span key={sc.id} className="app-shortcut">
                <button className="btn link small" disabled={!a.can_use} onClick={() => openApp(a.id, { kind: "shortcut", screen: sc.screen })}>
                  ↗ {sc.name}
                </button>
                <button className="btn link small" onClick={() => toggleBookmark(b).catch((e) => toast(e.message, "error"))} title="A launch shortcut on the left rail">
                  {isBookmarked(b) ? "unpin" : "pin"}
                </button>
              </span>
            );
          })}
        </div>
      )}
      {phone && a.phone && (
        <div className="app-phone">
          <img src={media(a.phone.qr)} width={160} height={160} alt="" />
          <div className="small">
            <p>Install the {a.name} app on your phone, then scan this or open the link on the phone. It signs in to this Llamble.</p>
            <a href={a.phone.link}>{a.phone.link}</a>{" "}
            <button className="btn link small" onClick={() => copy(a.phone!.link, "Link copied")}>
              Copy
            </button>
          </div>
        </div>
      )}
      {(a.permissions || []).length > 0 && (
        <details className="small muted">
          <summary>What it can do</summary>
          <ul>
            {(a.permissions || []).map((p) => (
              <li key={p}>{PERMISSION_TEXT[p] || p}</li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

export const ALWAYS_ON_TEXT = "It keeps running on this Llamble even when nobody's using it (it works in the background). You can still set quiet hours or stop it when nobody's in it, in Settings → Apps on this Llamble.";

function StoreApps() {
  const [items, setItems] = useState<any[] | null>(null);
  const [linked, setLinked] = useState(true);
  const { busy, run } = useBusy();
  const load = () =>
    api("/api/apps/store")
      .then((r) => {
        setLinked(r.linked);
        setItems(r.items);
      })
      .catch(() => setItems([]));
  useEffect(() => {
    load();
  }, []);
  return (
    <div className="game-list">
      {!linked ? (
        <p className="muted">Link this Llamble to your Llamble account first (My Settings → Games on this Llamble).</p>
      ) : items === null ? (
        <p className="muted">Loading…</p>
      ) : !items.length ? (
        <p className="muted">No apps in the store yet.</p>
      ) : (
        items.map((i) => (
          <div key={i.slug} className="game-row">
            <span className="grow">
              <div className="bold">{i.title}</div>
              <div className="muted small">{i.tagline}</div>
              {i.always_on && (
                <span className="role-chip" title={ALWAYS_ON_TEXT}>
                  Always on
                </span>
              )}
            </span>
            {i.installed ? (
              <span className="muted small">Here</span>
            ) : (
              <button
                className="btn"
                disabled={busy}
                onClick={() => {
                  const add = () =>
                    run(async () => {
                      await api("/api/games/store/install", { body: { slug: i.slug } });
                      toast(`${i.title} added`);
                      load();
                      loadApps();
                    });
                  if (!i.always_on) return add();
                  openModal({ kind: "confirm", title: `Add ${i.title}?`, body: `${i.title} is always on. ${ALWAYS_ON_TEXT}`, confirmLabel: "Add", onConfirm: add });
                }}
              >
                Add
              </button>
            )}
          </div>
        ))
      )}
    </div>
  );
}

/** Add an app's space to a server (also "Start with an app" when making a server). */
export function AddAppSpace({ app }: { app: string }) {
  const a = appInfo(app);
  const servers = Object.values(useStore((s) => s.guilds)).filter((g) => can(g.id, P.MANAGE_CHANNELS));
  const [gid, setGid] = useState(servers[0]?.id || "");
  const [name, setName] = useState(a?.name || "App");
  const { busy, run } = useBusy();
  return (
    <form
      className="modal"
      onSubmit={(e) => {
        e.preventDefault();
        run(async () => {
          const ch = await api(`/api/guilds/${gid}/channels`, { body: { name, kind: "app", app_id: app } });
          closeModal();
          selectChannel(gid, ch.id);
        });
      }}
    >
      <h2>Add {a?.name ?? "the app"} to a server</h2>
      <p className="muted small">Everyone who can see the space shares in it. The app keeps its own data.</p>
      <label>
        Server
        <select value={gid} onChange={(e) => setGid(e.target.value)}>
          {servers.map((g) => (
            <option key={g.id} value={g.id}>
              {g.name}
            </option>
          ))}
        </select>
      </label>
      <label>
        Space name
        <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />
      </label>
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !gid || !name.trim()}>
          Add
        </button>
      </div>
    </form>
  );
}

/** Apps that can be a space in a server (for adding a space, and "Start with an app"). */
export function useSpaceApps() {
  const apps = useApps((s) => s.apps);
  useEffect(() => {
    if (!useApps.getState().loaded) loadApps();
  }, []);
  return apps.filter((a) => (a.surfaces || []).includes("space"));
}

// ---------------------------------------------------------------- My Settings → Devices

export function AppDevices() {
  const me = useStore((s) => s.me)!;
  const [list, setList] = useState<any[] | null>(null);
  const [kids, setKids] = useState<{ id: string; name: string }[]>([]);
  const [code, setCode] = useState("");
  const [who, setWho] = useState(me.id);
  const { busy, run } = useBusy();
  const load = () =>
    api("/api/apps/devices")
      .then((r) => setList(r.devices))
      .catch(() => setList([]));
  useEffect(() => {
    load();
    if (!me.is_kid) api("/api/kids").then((k: any[]) => setKids(k.filter((x) => x.mine).map((x) => ({ id: x.user.id, name: x.user.display_name })))).catch(() => {});
    const f = () => load();
    window.addEventListener("llamble:app-devices", f);
    return () => window.removeEventListener("llamble:app-devices", f);
  }, []);
  return (
    <div style={{ marginTop: 20 }}>
      <h3>Phone apps</h3>
      {!me.is_kid && (
        <form
          className="app-approve"
          onSubmit={(e) => {
            e.preventDefault();
            run(async () => {
              const r = await api("/api/apps/devices/approve", { body: { code, for: who === me.id ? null : who } });
              toast(`Approved: ${r.app_name} on ${r.device} is signing in as ${r.for.id === me.id ? "you" : r.for.name}.`);
              setCode("");
              setTimeout(load, 2500);
            });
          }}
        >
          <b>Approve a device</b>
          <p className="muted small">An app on a phone shows a code. Type it here to sign that phone in, as you or as one of your kids.</p>
          <div className="row gap wrap">
            <input value={code} onChange={(e) => setCode(e.target.value.toUpperCase())} placeholder="Code" maxLength={12} style={{ width: 120, letterSpacing: 2 }} />
            <select value={who} onChange={(e) => setWho(e.target.value)} aria-label="Sign in as">
              <option value={me.id}>Sign in as me</option>
              {kids.map((k) => (
                <option key={k.id} value={k.id}>
                  Sign in as {k.name}
                </option>
              ))}
            </select>
            <button className="btn primary small" disabled={busy || code.trim().length < 4}>
              Approve
            </button>
          </div>
        </form>
      )}
      {list === null ? (
        <p className="muted">Loading…</p>
      ) : !list.length ? (
        <p className="muted small">No phone apps are signed in.</p>
      ) : (
        <div className="member-table">
          {list.map((d) => (
            <div key={d.id} className="member-trow">
              <span className="grow">
                <b>{d.app_name}</b> on {d.device}
                {!d.mine && <span className="muted small"> · {d.user.name}</span>}
              </span>
              <span className="muted small">last used {new Date(d.last_used).toLocaleString()}</span>
              <button className="btn small red" disabled={busy} onClick={() => run(async () => (await api(`/api/apps/devices/${d.id}`, { method: "DELETE" }), load()))}>
                Remove
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- My Settings → My data in apps

const keepText = (k: string) => {
  if (!k || k === "forever") return "Kept until deleted";
  const m = /^(\d+)([dmy])$/.exec(k);
  if (!m) return k;
  const n = Number(m[1]);
  const unit = { d: "day", m: "month", y: "year" }[m[2] as "d" | "m" | "y"];
  return `Erased after ${n} ${unit}${n === 1 ? "" : "s"}`;
};

export function MyAppData() {
  const me = useStore((s) => s.me)!;
  const [kids, setKids] = useState<{ id: string; name: string }[]>([]);
  const [who, setWho] = useState(me.id);
  const [data, setData] = useState<any>(null);
  const { busy, run } = useBusy();
  const forQ = who === me.id ? "" : `?for=${encodeURIComponent(who)}`;
  useEffect(() => {
    if (!me.is_kid) api("/api/kids").then((k: any[]) => setKids(k.filter((x) => x.mine).map((x) => ({ id: x.user.id, name: x.user.display_name })))).catch(() => {});
  }, []);
  useEffect(() => {
    setData(null);
    api("/api/apps/my-data" + forQ)
      .then(setData)
      .catch((e) => toast(e.message, "error"));
  }, [who]);
  const download = (id: string) =>
    run(async () => {
      const r = await api(`/api/apps/${id}/my-data/export${forQ}`, { method: "POST" });
      const res = await fetch(session.server + r.url, { headers: { Authorization: `Bearer ${session.token}` } });
      if (!res.ok) throw new ApiError(res.status, "The download didn't work");
      const url = URL.createObjectURL(await res.blob());
      const el = document.createElement("a");
      el.href = url;
      el.download = r.name;
      el.click();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    });
  return (
    <div>
      <h2>My data in apps</h2>
      <p className="muted small">What each app keeps, and for how long. Export a copy, or delete your own data and what you added (others keep their copies).</p>
      {kids.length > 0 && (
        <select value={who} onChange={(e) => setWho(e.target.value)}>
          <option value={me.id}>Me</option>
          {kids.map((k) => (
            <option key={k.id} value={k.id}>
              {k.name}
            </option>
          ))}
        </select>
      )}
      {!data ? (
        <p className="muted">Loading…</p>
      ) : !data.apps.length ? (
        <p className="muted">No apps here.</p>
      ) : (
        data.apps.map((a: any) => (
          <div key={a.id} className="app-data">
            <div className="row gap" style={{ alignItems: "center" }}>
              <AppIcon app={a} size={28} />
              <b className="grow">{a.name}</b>
              <button className="btn small secondary" disabled={busy} onClick={() => download(a.id)}>
                Export
              </button>
              <button
                className="btn small red"
                disabled={busy}
                onClick={() =>
                  openModal({
                    kind: "confirm",
                    title: `Delete data in ${a.name}`,
                    body: `This deletes ${who === me.id ? "your" : "their"} data and what ${who === me.id ? "you" : "they"} added in ${a.name}, starred things too. It can't be undone.`,
                    danger: true,
                    confirmLabel: "Delete",
                    onConfirm: () => api(`/api/apps/${a.id}/my-data/delete${forQ}`, { method: "POST" }).then(() => toast("Deleted")),
                  })
                }
              >
                Delete
              </button>
            </div>
            {!a.used && <div className="muted small">Not used yet.</div>}
            <ul className="small">
              {a.kinds.map((k: any) => (
                <li key={k.kind}>
                  {k.name}: <span className="muted">{keepText(k.keep)}</span>
                </li>
              ))}
              <li>
                Starred and kept: <span className="muted">{keepText(a.kept)}</span>
              </li>
            </ul>
          </div>
        ))
      )}
    </div>
  );
}

// ---------------------------------------------------------------- Apps on this Llamble (admins)

const KEEPS = ["forever", "30d", "90d", "6m", "1y", "2y", "5y"];

export function AppsAdmin() {
  const [d, setD] = useState<any>(null);
  const [open, setOpen] = useState<string | null>(null);
  const { busy, run } = useBusy();
  const load = () =>
    api("/api/apps/admin")
      .then(setD)
      .catch((e) => toast(e.message, "error"));
  useEffect(() => {
    load();
  }, []);
  if (!d) return <p className="muted">Loading…</p>;
  const put = (body: any) => run(async () => setD(await api("/api/apps/admin", { method: "PUT", body })));
  return (
    <div>
      <h2>Apps on this Llamble</h2>
      <p className="muted small">Apps run their own server here and keep their own data. Add them from Home → Apps.</p>
      {!d.apps.length && <p className="muted">No apps yet.</p>}
      {d.apps.map((a: any) => (
        <div key={a.id} className="app-admin">
          <div className="row gap" style={{ alignItems: "center" }}>
            <AppIcon app={a} size={32} />
            <b className="grow">
              {a.name} <span className="muted small">{a.version}</span>
            </b>
            {a.always_on && <span className="role-chip">Always on</span>}
            <span className={"role-chip" + (a.status.state === "running" ? " has" : "")}>{runText(a.status.state)}</span>
            <button className="btn small secondary" onClick={() => setOpen(open === a.id ? null : a.id)}>
              {open === a.id ? "Close" : "Manage"}
            </button>
          </div>
          {open === a.id && <AppAdminDetail a={a} put={put} busy={busy} run={run} reload={load} />}
        </div>
      ))}
      {d.removed.length > 0 && (
        <>
          <h3>Waiting to be deleted</h3>
          {d.removed.map((r: any) => (
            <div key={r.id} className="member-trow">
              <span className="grow">
                {r.name} <span className="muted small">deleted {new Date(r.delete_after).toLocaleDateString()}</span>
              </span>
              <button className="btn small secondary" disabled={busy} onClick={() => run(async () => (await api(`/api/apps/${r.id}/restore`, { method: "POST" }), load(), loadApps()))}>
                Restore
              </button>
              <button
                className="btn small red"
                disabled={busy}
                onClick={() =>
                  openModal({ kind: "confirm", title: `Delete ${r.name} now`, body: "Its files and all its data go now. This can't be undone.", danger: true, confirmLabel: "Delete now", onConfirm: () => api(`/api/apps/${r.id}/forget`, { method: "POST" }).then(load) })
                }
              >
                Delete now
              </button>
            </div>
          ))}
        </>
      )}
      <h3>People who leave</h3>
      <label className="small">
        Keep their data in apps for
        <input type="number" min={0} max={3650} defaultValue={d.all.person_keep_days} style={{ width: 80, marginLeft: 6 }} onBlur={(e) => put({ person_keep_days: Number(e.target.value) })} /> days
      </label>
    </div>
  );
}

/** When the app's program runs: it stops after a while with nobody in it (10 minutes unless set
 *  here); an always-on app keeps running, with quiet hours if wanted. */
function AppWhenRuns({ a, put }: { a: any; put: (b: any) => void }) {
  const s = a.settings;
  const idle = a.idle || {};
  const mode = s.idle_stop_s === 0 ? "never" : s.idle_stop_s ? "after" : "default";
  const [mins, setMins] = useState<string>(String(s.idle_stop_s ? Math.max(1, Math.round(s.idle_stop_s / 60)) : Math.round((idle.default_s || 600) / 60)));
  const q = s.quiet_hours;
  const offset = -new Date().getTimezoneOffset();
  const defaultText = a.always_on ? "Keep it running (it's always on)" : `Stop it after ${Math.round((idle.default_s || 600) / 60)} minutes (the default)`;
  return (
    <>
      <h4>When it runs</h4>
      <p className="muted">
        {runText(a.status.state)}
        {a.status.state === "stopped" && a.status.stopped_why ? ` · ${a.status.stopped_why}` : ""}. It starts when someone opens it. {a.always_on ? "This app is always on: it asks to keep running." : ""}
      </p>
      <label>
        With nobody in it and no work in progress:{" "}
        <select value={mode} onChange={(e) => put({ app: a.id, idle_stop: e.target.value === "after" ? Math.max(1, Number(mins) || 10) * 60 : e.target.value })}>
          <option value="default">{defaultText}</option>
          <option value="after">Stop it after…</option>
          <option value="never">Keep it running</option>
        </select>
      </label>
      {mode === "after" && (
        <label>
          <input type="number" min={1} max={10080} value={mins} style={{ width: 70 }} onChange={(e) => setMins(e.target.value)} onBlur={() => put({ app: a.id, idle_stop: Math.max(1, Number(mins) || 10) * 60 })} /> minutes
        </label>
      )}
      {a.always_on && (
        <>
          <label className="check">
            <input type="checkbox" checked={!!q} onChange={(e) => put({ app: a.id, quiet_hours: e.target.checked ? { start: "23:00", end: "07:00", utc_offset_min: offset } : false })} /> Quiet hours: it isn't kept running, and stops when nobody's in it
          </label>
          {q && (
            <label>
              From <input type="time" defaultValue={q.start} onBlur={(e) => put({ app: a.id, quiet_hours: { ...q, start: e.target.value, utc_offset_min: offset } })} /> to{" "}
              <input type="time" defaultValue={q.end} onBlur={(e) => put({ app: a.id, quiet_hours: { ...q, end: e.target.value, utc_offset_min: offset } })} />
            </label>
          )}
        </>
      )}
    </>
  );
}

function AppAdminDetail({ a, put, busy, run, reload }: { a: any; put: (b: any) => void; busy: boolean; run: (f: () => Promise<any>) => Promise<any>; reload: () => void }) {
  const [usage, setUsage] = useState<any>(null);
  const [log, setLog] = useState<string[] | null>(null);
  const [purgeWho, setPurgeWho] = useState("");
  const users = useStore((s) => s.users);
  const loadUsage = () => api(`/api/apps/${a.id}/storage`).then(setUsage).catch((e) => toast(e.message, "error"));
  useEffect(() => {
    loadUsage();
  }, [a.id]);
  const s = a.settings;
  const setKeep = (kind: string, keep: string | null) => run(async () => setUsage(await api(`/api/apps/${a.id}/storage/keep`, { method: "PUT", body: { [kind]: keep } })));
  const purge = (body: any, what: string) =>
    openModal({
      kind: "confirm",
      title: `Purge ${what}`,
      body: `This deletes ${what} in ${a.name}${body.kept ? ", starred things too" : ""}. It can't be undone.`,
      danger: true,
      confirmLabel: "Purge",
      onConfirm: () => api(`/api/apps/${a.id}/storage/purge`, { body }).then((r) => toast(r.ok ? `Purged: ${JSON.stringify(r.result)}` : r.error?.message || "Didn't work")),
    });
  return (
    <div className="app-admin-detail small">
      <div className="row gap wrap">
        <button className="btn small secondary" disabled={busy} onClick={() => run(async () => (await api(`/api/apps/${a.id}/restart`, { method: "POST" }), reload()))}>
          Start again
        </button>
        <button className="btn small secondary" onClick={() => api(`/api/apps/${a.id}/log`).then((r) => setLog(r.lines))}>
          Log
        </button>
        <button
          className="btn small red"
          onClick={() =>
            openModal({
              kind: "confirm",
              title: `Remove ${a.name}`,
              body: "Its spaces go now. Its data is kept for 30 days, so you can restore it.",
              danger: true,
              confirmLabel: "Remove",
              onConfirm: () => api(`/api/apps/${a.id}`, { method: "DELETE" }).then(() => (reload(), loadApps())),
            })
          }
        >
          Remove
        </button>
      </div>
      {log && <pre className="app-log">{log.join("\n") || "Nothing yet."}</pre>}
      <AppWhenRuns a={a} put={put} />
      <h4>Permissions</h4>
      <ul>
        {(a.permissions || []).map((p: string) => (
          <li key={p}>{PERMISSION_TEXT[p] || p}</li>
        ))}
      </ul>
      <h4>Limits</h4>
      {(a.permissions || []).includes("web_lookups") && (
        <label className="check">
          <input type="checkbox" checked={s.web_lookups} onChange={(e) => put({ app: a.id, web_lookups: e.target.checked })} /> Web lookups, up to{" "}
          <input type="number" min={1} defaultValue={s.lookups_per_hour} style={{ width: 70 }} onBlur={(e) => put({ app: a.id, lookups_per_hour: Number(e.target.value) })} /> an hour
        </label>
      )}
      <label>
        Biggest upload (MB) <input type="number" min={1} max={64} defaultValue={s.upload_mb} style={{ width: 70 }} onBlur={(e) => put({ app: a.id, upload_mb: Number(e.target.value) })} />
      </label>
      <label>
        Calls per person a minute <input type="number" min={10} defaultValue={s.requests_per_min} style={{ width: 90 }} onBlur={(e) => put({ app: a.id, requests_per_min: Number(e.target.value) })} />
      </label>
      {a.people_seats && (
        <>
          <h4>Seats</h4>
          <p className="muted small">
            This app is sold by people: each person using it holds one of the seats members lent here, unless they have their own copy.{" "}
            {a.people_seats.lent == null ? `${a.people_seats.held} people hold a seat (unlimited).` : `${a.people_seats.held} of ${a.people_seats.lent} seats held.`}
          </p>
          <label>
            Free a seat after{" "}
            <input type="number" min={1} max={365} defaultValue={s.seat_keep_days ?? 30} style={{ width: 70 }} onBlur={(e) => put({ app: a.id, seat_keep_days: Number(e.target.value) })} /> days
            without opening the app
          </label>
        </>
      )}
      <h4>Storage</h4>
      {!usage ? (
        <p className="muted">Loading…</p>
      ) : (
        <table className="app-storage">
          <thead>
            <tr>
              <th>Kind</th>
              <th>Size</th>
              <th>Keep</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {usage.kinds.map((k: any) => {
              const u = usage.usage?.kinds?.[k.kind];
              return (
                <tr key={k.kind}>
                  <td>{k.name}</td>
                  <td>{u ? `${u.items} · ${(u.bytes / 1024).toFixed(1)} KB` : "—"}</td>
                  <td>
                    <select value={k.keep} onChange={(e) => setKeep(k.kind, e.target.value === k.default ? null : e.target.value)}>
                      {[...new Set([k.default, k.keep, ...KEEPS])].map((x) => (
                        <option key={x} value={x}>
                          {keepText(x)}
                          {x === k.default ? " (the app's default)" : ""}
                        </option>
                      ))}
                    </select>
                  </td>
                  <td>
                    <button className="btn link small" onClick={() => purge({ kind: k.kind }, `all ${k.name}`)}>
                      Purge
                    </button>
                  </td>
                </tr>
              );
            })}
            <tr>
              <td>Starred and kept</td>
              <td>{usage.usage?.kept ? `${usage.usage.kept.items} · ${(usage.usage.kept.bytes / 1024).toFixed(1)} KB` : "—"}</td>
              <td>
                <select value={usage.kept} onChange={(e) => setKeep("_kept", e.target.value === "forever" ? null : e.target.value)}>
                  {KEEPS.map((x) => (
                    <option key={x} value={x}>
                      {keepText(x)}
                    </option>
                  ))}
                </select>
              </td>
              <td />
            </tr>
          </tbody>
        </table>
      )}
      <div className="row gap wrap" style={{ marginTop: 8 }}>
        <button className="btn small secondary" disabled={busy} onClick={() => run(async () => (await api(`/api/apps/${a.id}/storage/erase-now`, { method: "POST" }), toast("Erased what's past its time"), loadUsage()))}>
          Erase old things now
        </button>
        <select value={purgeWho} onChange={(e) => setPurgeWho(e.target.value)} aria-label="Person">
          <option value="">Pick a person…</option>
          {Object.values(users)
            .filter((u) => !u.is_bot)
            .map((u) => (
              <option key={u.id} value={u.id}>
                {u.display_name}
              </option>
            ))}
        </select>
        <button className="btn small red" disabled={!purgeWho} onClick={() => purge({ person: purgeWho, kept: true }, `${users[purgeWho]?.display_name}'s data`)}>
          Purge person
        </button>
        <button className="btn small red" onClick={() => purge({ all: true, kept: true }, "everything")}>
          Purge everything
        </button>
      </div>
    </div>
  );
}
