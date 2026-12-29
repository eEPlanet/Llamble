// Llamble Play: the app a player sees on a Llamble started with LLAMBLE_PLAY=1. Games, lobbies
// with voice, quick match and friends (invites only). No servers, messages, files or pictures:
// the server closes those too (server/src/play.rs), this just doesn't offer them.
import { useEffect, useState } from "react";
import { api } from "../api";
import { useStore } from "../store";
import { toast } from "../ui";
import { isGameHub, loadGames, openGameHub } from "../gamehub";
import { atPlay, homeLlamble, leavePlay, takePlayOpen } from "../playlink";
import type { Friend } from "../types";
import { deviceAppOf, isDeviceAppView } from "../deviceapps";
import { logout } from "../App";
import { CallScreens } from "./Calls";
import { ContextMenu, Toasts } from "./common";
import { HelpTab } from "./Help";
import { DeviceAppView, DeviceSaves } from "./DeviceApps";
import { GameAsks, GameFrame, GameHubView, GameInvitePicker, GameInvites, GameLauncher, GamesPage, StartLobbySheet } from "./GameHub";
import { Modals } from "./Modals";
import { SafetyLinks } from "./Safety";
import { LobbyVoicePanel } from "./Sidebar";

type Tab = "games" | "friends" | "you";

export function PlayShell() {
  const selectedGuild = useStore((s) => s.selectedGuild);
  const ready = useStore((s) => s.ready);
  const conn = useStore((s) => s.conn);
  const [tab, setTab] = useState<Tab>("games");
  const hub = isGameHub(selectedGuild);
  const app = isDeviceAppView(selectedGuild);
  const go = (t: Tab) => {
    setTab(t);
    // out of a game's page, back to the list
    if (hub || app) useStore.setState({ selectedGuild: "@home" });
  };
  // moved here from your own Llamble by picking a game: straight to its page
  useEffect(() => {
    if (!ready) return;
    const id = takePlayOpen();
    if (id) loadGames().then(() => openGameHub(id));
  }, [ready]);
  if (!ready) {
    return (
      <div className="loading-screen">
        <div className="titlebar-drag" />
        <div className="spinner" />
        <div className="muted">{conn === "closed" ? "Reconnecting…" : "Connecting…"}</div>
        {atPlay() && (
          <button className="btn secondary small" onClick={() => leavePlay()}>
            {homeLlamble() ? "Back to your Llamble" : "Join a Llamble instead"}
          </button>
        )}
      </div>
    );
  }
  return (
    <div className="shell play-shell">
      <div className="titlebar">
        <span className="titlebar-name">Llamble Play</span>
        {atPlay() && (
          <button className="titlebar-home" onClick={() => leavePlay()}>
            {homeLlamble() ? "Back to your Llamble" : "Join a Llamble"}
          </button>
        )}
        {conn !== "open" && <span className="conn-warn">Reconnecting…</span>}
      </div>
      <nav className="play-nav" role="tablist">
        {(
          [
            ["games", "Games"],
            ["friends", "Friends"],
            ["you", "You"],
          ] as const
        ).map(([k, v]) => (
          <button key={k} role="tab" aria-selected={tab === k && !hub && !app} className={"play-tab" + (tab === k && !hub && !app ? " on" : "")} onClick={() => go(k)}>
            {v}
          </button>
        ))}
      </nav>
      <main className="main play-main">{hub ? <GameHubView key={selectedGuild} scope={selectedGuild} /> : app ? <DeviceAppView key={selectedGuild} slug={deviceAppOf(selectedGuild)} /> : tab === "games" ? <GamesPage play /> : tab === "friends" ? <PlayFriends /> : <PlayYou />}</main>
      <div className="play-voice">
        <LobbyVoicePanel />
      </div>
      <GameFrame />
      <GameInvites />
      <GameAsks />
      <StartLobbySheet />
      <GameLauncher />
      <GameInvitePicker />
      <CallScreens />
      <Modals />
      <ContextMenu />
      <Toasts />
    </div>
  );
}

/** Friends: add by name, answer requests, see who's online. Invites to a lobby come from the
 *  lobby itself; there are no messages between friends here. */
function PlayFriends() {
  const friends = useStore((s) => s.friends);
  const users = useStore((s) => s.users);
  const presences = useStore((s) => s.presences);
  const [name, setName] = useState("");
  const all = Object.values(friends).map((f) => ({ ...f, user: { ...f.user, ...users[f.user.id] } })) as Friend[];
  const label = (f: Friend) => f.user.display_name || f.user.username;
  const add = async () => {
    if (!name.trim()) return;
    try {
      const f: Friend = await api("/api/friends", { body: { username: name.trim() } });
      toast(f.state === "friend" ? `You and ${label(f)} are friends now` : `Friend request sent to ${label(f)}`);
      setName("");
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  const accept = (f: Friend) => api(`/api/friends/${f.user.id}`, { method: "PUT" }).catch((e) => toast(e.message, "error"));
  const remove = (f: Friend) => api(`/api/friends/${f.user.id}`, { method: "DELETE" }).catch((e) => toast(e.message, "error"));
  const requests = all.filter((f) => f.state !== "friend");
  const mine = all.filter((f) => f.state === "friend").sort((a, b) => label(a).localeCompare(label(b)));
  return (
    <div className="library play-page">
      <h1 className="library-title">Friends</h1>
      <p className="muted">Add people you've played with. Friends see when you're online and can invite you to their lobby.</p>
      <form
        className="play-add"
        onSubmit={(e) => {
          e.preventDefault();
          add();
        }}
      >
        <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Their username" aria-label="Their username" maxLength={32} />
        <button className="btn" disabled={!name.trim()}>
          Add friend
        </button>
      </form>
      {requests.length > 0 && <h2 className="play-h">Requests</h2>}
      {requests.map((f) => (
        <div key={f.user.id} className="play-row">
          <span className="grow">
            {label(f)} <span className="muted small">{f.state === "incoming" ? "wants to be friends" : "request sent"}</span>
          </span>
          {f.state === "incoming" && (
            <button className="btn small" onClick={() => accept(f)}>
              Accept
            </button>
          )}
          <button className="btn small secondary" onClick={() => remove(f)}>
            {f.state === "incoming" ? "Decline" : "Cancel"}
          </button>
        </div>
      ))}
      <h2 className="play-h">Your friends</h2>
      {mine.length === 0 && <p className="muted small">No friends yet.</p>}
      {mine.map((f) => {
        const on = (presences[f.user.id] || "offline") !== "offline";
        return (
          <div key={f.user.id} className="play-row">
            <span className={"status-dot " + (on ? "online" : "offline")} />
            <span className="grow">
              {label(f)} <span className="muted small">{on ? "online" : "offline"}</span>
            </span>
            <SafetyLinks userId={f.user.id} name={label(f)} />
            <button className="btn small secondary" onClick={() => remove(f)}>
              Remove
            </button>
          </div>
        );
      })}
    </div>
  );
}

/** Your name, and signing out. */
function PlayYou() {
  const me = useStore((s) => s.me);
  const [name, setName] = useState(me?.display_name ?? "");
  const save = async () => {
    try {
      const u = await api("/api/users/@me", { method: "PATCH", body: { display_name: name.trim() } });
      useStore.setState({ me: { ...useStore.getState().me!, ...u } });
      toast("Name saved");
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  return (
    <div className="library play-page">
      <h1 className="library-title">You</h1>
      <p className="muted">
        Signed in as <b>{me?.username}</b>. Other players see your name below, never your picture or anything else.
      </p>
      <form
        className="play-add"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <input value={name} onChange={(e) => setName(e.target.value)} aria-label="Your name" maxLength={32} />
        <button className="btn" disabled={!name.trim() || name.trim() === me?.display_name}>
          Save name
        </button>
      </form>
      <div className="play-saves">
        <DeviceSaves />
      </div>
      <h2 className="play-h">How Llamble Play works</h2>
      <ul className="play-list">
        <li>Lobbies have voice and no text chat. Nobody here can send you files or pictures.</li>
        <li>Mute anyone in voice. Block or Report anyone from their seat in a lobby.</li>
        <li>Llamble Play is for people 18 and over.</li>
      </ul>
      <h2 className="play-h">Help</h2>
      <HelpTab play />
      <button className="btn secondary" onClick={() => logout()}>
        Sign out
      </button>
    </div>
  );
}
