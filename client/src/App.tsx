import { quiet } from "./silence";
import { initReplay } from "./replay";
import { useEffect, useState } from "react";
import { EmailResetLanding } from "./components/Recovery";
import { api, session, setSession } from "./api";
import { initAiWorker } from "./aiWorker";
import { startGameDetection } from "./games";
import "./notes"; // loads Home (notes + highlights) after connecting
import "./alarms"; // alarms (ringing, local backup timers)
import { AlarmRinging, AlarmSuggestion } from "./components/Alarms";
import { connectGateway, disconnectGateway } from "./gateway";
import { wireNotices } from "./notifications";
import { wireDuties } from "./duties";
import { wireViewing } from "./viewing";
import { Login } from "./components/Login";
import { Shell } from "./components/Shell";
import { PlayShell } from "./components/Play";
import { loadPlay, usePlay } from "./play";
import { atPlay, homeLlamble, isApp, keepPlaySession, leavePlay, playSignedOut } from "./playlink";
import { FirstRun } from "./components/PlayStart";
import { currentChannelId, homeOf, memberName, mentionsMe, onEvent, selectChannel, totalUnreadBadge, useStore } from "./store";
import { openModal } from "./ui";
import { Moved } from "./components/Backups";
import { toggleDeafen, toggleMute } from "./voice";
import { gamePanelAction, llambleKey } from "./gamehub";
import { sounds } from "./sounds";
import { autoEffect, playEffect } from "./effects";
import { pushOverlayAlert, startOverlayFeed } from "./overlay";
import { startGameOverlay } from "./gameoverlay";
import { avatarUrl } from "./api";
import type { Message } from "./types";

// a shared invite link (https://server/invite/CODE) opened in a browser
const webInvite = (() => {
  if (window.llambleNative) return null;
  const code = new URLSearchParams(location.search).get("invite");
  if (!code) return null;
  history.replaceState(null, "", location.pathname);
  sessionStorage.setItem("llamble.invite", code);
  return code;
})();

// an emailed password-reset link: ?reset=ID.SECRET
const emailReset = (() => {
  const v = new URLSearchParams(location.search).get("reset");
  if (!v || !v.includes(".")) return null;
  history.replaceState(null, "", location.pathname);
  const [id, secret] = v.split(".", 2);
  return { id, secret };
})();

export default function App() {
  const [token, setToken] = useState(session.token);
  const [resetDone, setResetDone] = useState(false);
  // the apps' first screen, until a server is picked (an invite link goes straight to joining)
  const [first, setFirst] = useState(() => {
    const join = sessionStorage.getItem("llamble.first") === "join";
    sessionStorage.removeItem("llamble.first");
    return !join && !sessionStorage.getItem("llamble.invite");
  });
  // Llamble Play: players get the Play app, staff the normal one
  const playOn = usePlay((p) => p.on);
  const me = useStore((s) => s.me);
  const [moved, setMoved] = useState<string[] | null>(null);
  useEffect(() => {
    const f = (e: Event) => (disconnectGateway(), setMoved((e as CustomEvent).detail || []));
    window.addEventListener("llamble:moved", f);
    return () => window.removeEventListener("llamble:moved", f);
  }, []);
  // after a restore the whole page loads again: back to where they were
  useEffect(() => {
    const tab = me && sessionStorage.getItem("llamble.settings");
    if (!tab) return;
    sessionStorage.removeItem("llamble.settings");
    openModal({ kind: "userSettings", tab });
  }, [!!me]);

  // already signed in: offer to join right away
  useEffect(() => {
    // (a browser's invite link, or one opened in the app while it was on Llamble Play)
    const code = webInvite || sessionStorage.getItem("llamble.invite")?.replace(/^invite\//, "");
    if (code && token) {
      sessionStorage.removeItem("llamble.invite");
      openModal({ kind: "joinInvite", code });
    }
  }, []);

  useEffect(() => {
    const out = (e: Event) => {
      // paused, or past an end date: say so where they sign in
      const why = (e as CustomEvent).detail;
      if (typeof why === "string" && /^Your (account|access) /.test(why)) sessionStorage.setItem("llamble.signedOut", why);
      disconnectGateway();
      if (atPlay()) {
        // signed out of Llamble Play: back to your own Llamble, if there is one
        playSignedOut();
        if (homeLlamble()) return leavePlay(undefined, undefined, false);
      }
      setSession(session.server, "");
      setToken("");
      useStore.setState({ ready: false, me: null });
    };
    window.addEventListener("llamble:unauthorized", out);
    return () => window.removeEventListener("llamble:unauthorized", out);
  }, []);

  useEffect(() => {
    if (!token) return;
    keepPlaySession();
    loadPlay();
    wireNotices();
    wireDuties();
    wireViewing();
    connectGateway();
    initAiWorker();
    startGameDetection();
    return () => disconnectGateway();
  }, [token]);

  // desktop integration: hotkeys, invite links
  useEffect(() => {
    const n = window.llambleNative;
    if (!n) return;
    initReplay();
    const a = n.onHotkey((k) => {
      if (k === "mute") toggleMute();
      else if (k === "deafen") toggleDeafen();
      // over a full-screen web game: the page's Llamble panel (the app already came to the front)
      else if (k === "llamble") llambleKey();
      // over a game's own window: the panel in the overlay window, right over the game
      else if (k === "llamble-over") llambleKey(true);
    });
    // the overlay panel's buttons (over a game's own window)
    const c = n.onGamePanelAction?.((a) => gamePanelAction(a));
    // on Llamble Play an invite is for a Llamble: go there first
    const b = n.onInvite((code) => (atPlay() ? leavePlay(code) : openModal({ kind: "joinInvite", code })));
    return () => {
      a();
      b();
      c?.();
    };
  }, []);

  // feed the overlay (Windows overlay window / browser pop-out)
  useEffect(() => {
    startOverlayFeed();
    startGameOverlay();
  }, []);

  // unread badge
  useEffect(() => useStore.subscribe((s) => window.llambleNative?.setUnread(totalUnreadBadge(s))), []);

  // notifications for mentions + DMs
  useEffect(
    () =>
      onEvent(async (t, d) => {
        if (t !== "MESSAGE_CREATE") return;
        const s = useStore.getState();
        const msg = d as Message & { effect?: string };
        if (!s.me || msg.author.id === s.me.id) return;
        const ch = s.channels[msg.channel_id];
        if (!ch || msg.voice?.walkie) return; // (Walkie plays or rings by itself)
        const focused = window.llambleNative ? await window.llambleNative.isFocused() : document.hasFocus();
        const viewing = focused && currentChannelId() === ch.id;
        if (currentChannelId() === ch.id && document.visibilityState === "visible") {
          const fx = msg.effect || autoEffect(msg.content);
          if (fx) playEffect(fx);
        }
        const important = ch.kind === "dm" || mentionsMe(msg.content, s.me);
        if (viewing || !important) return;
        pushOverlayAlert(
          {
            id: msg.id,
            author: memberName(ch.guild_id, msg.author),
            avatar: avatarUrl(msg.author.avatar_file_id),
            text: (msg.content || (msg.attachments.length ? "📎 " + msg.attachments[0].filename : "")).slice(0, 160),
            where: ch.kind === "dm" ? "Direct message" : "#" + ch.name,
            ts: Date.now(),
          },
          true,
        );
        // (what a silenced call leaves behind is as quiet as the call was)
        if (quiet("messages") || ((msg.voice?.voicemail || msg.content === "📞 Missed call") && quiet("calls"))) return;
        sounds.message();
        window.llambleNative?.flash();
        if (localStorage.getItem("llamble.notifications") !== "off" && "Notification" in window) {
          const where = ch.kind === "dm" ? "" : ` (#${ch.name}, ${s.guilds[ch.guild_id!]?.name ?? ""})`;
          const body = msg.content || (msg.attachments.length ? `📎 ${msg.attachments[0].filename}` : "");
          const notif = new Notification(memberName(ch.guild_id, msg.author) + where, { body: body.slice(0, 180), silent: true, tag: "m:" + msg.id, data: { channel_id: ch.id, guild_id: ch.guild_id || null } });
          notif.onclick = () => {
            window.llambleNative?.focus();
            selectChannel(homeOf(ch), ch.id);
          };
        }
      }),
    [],
  );

  if (emailReset && !resetDone) return <EmailResetLanding server={location.origin} id={emailReset.id} secret={emailReset.secret} onDone={(t) => (setResetDone(true), setToken(t))} />;
  if (moved && token)
    return (
      <Moved
        server={session.server}
        to={moved}
        go={(u) => {
          // everyone's sign-in moved along; a browser has to open the new address itself
          if (location.origin === session.server) location.href = u;
          else (setSession(u, token), location.reload());
        }}
      />
    );
  if (!token || !session.server) {
    if (atPlay()) return <Login onDone={(t) => setToken(t)} onBack={() => leavePlay()} backLabel={homeLlamble() ? "Back to your Llamble" : "Back"} />;
    if (isApp() && first && !localStorage.getItem("llamble.server")) return <FirstRun onJoin={() => setFirst(false)} />;
    return <Login onDone={(t) => setToken(t)} onBack={isApp() ? () => (localStorage.removeItem("llamble.server"), setFirst(true)) : undefined} />;
  }
  return (
    <>
      {playOn && me && !me.is_admin ? <PlayShell /> : <Shell />}
      <AlarmSuggestion />
      <AlarmRinging />
    </>
  );
}

export async function logout() {
  try {
    await api("/api/auth/logout", { method: "POST" });
  } catch {}
  window.dispatchEvent(new Event("llamble:unauthorized"));
}
