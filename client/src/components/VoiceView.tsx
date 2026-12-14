import { PlayGameButton, RoomLobbies } from "./GameHub";
import { VolumeMixButton } from "./VolumeMix";
import { useEffect, useRef, useState } from "react";
import { FriendsButton } from "./FriendsButton";
import { Track, type Participant } from "livekit-client";
import { isUnread, memberName, useStore } from "../store";
import { ChatView } from "./ChatView";
import type { Channel } from "../types";
import {
  closePopout,
  openPopout,
  popoutSupported,
  setOverlayPrefs,
  hotkeyLabel,
  useOverlayPrefs,
  usePopout,
} from "../overlay";
import { openModal, toast } from "../ui";
import {
  SHARE_LABELS,
  defaultShareQuality,
  SHARE_ORDER,
  setWatching,
  shareAllowed,
  useWatch,
  watching,
  enableAudio,
  getRoom,
  joinVoice,
  leaveVoice,
  participants,
  startScreenShare,
  type ShareSound,
  stopScreenShare,
  toggleCamera,
  toggleDeafen,
  toggleMute,
  useVoice,
  type ShareQuality,
  cameraFacing,
  screenMuted,
  screenVolume,
  setScreenMuted,
  setScreenVolume,
  setScreensMuted,
} from "../voice";
import { Avatar, Icon } from "./common";
import { SoundboardPanel, SoundboardTicker } from "./Soundboard";
import { CameraFxPicker } from "./CameraFx";
import { DirectorPanel, ShowBanner, StartShow } from "./Show";
import { showQuality, useShows } from "../show";
import { saveReplay, useReplay } from "../replay";
import { canRecordNatively, pickRecording, startRecording, stopRecording, useNativeRec, type RecQuality, type RecSize } from "../nativerec";
import { listeningIn, useBotVoice, useListen } from "../listen";
import { popOut, popoutSupported as canPopVideo } from "./Popouts";
import { userMenu } from "./Sidebar";
import { refreshGames, useGames } from "../games";
import { keyLabel } from "../micsound";
import { canShareScreen, pushToTalk } from "../voice";

/** an empty picture before the first video frame (else phones show a film-reel placeholder) */
export const BLANK_POSTER = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

export interface TileSpec {
  key: string;
  participant: Participant;
  source: Track.Source;
}

/**
 * A voice & video space, with its own chat beside it (closed until you open it). The chat is
 * only for people in the space: in its call, or still there after hanging up.
 */
export function VoiceView({ channel }: { channel: Channel }) {
  const [chat, setChat] = useState(false);
  return (
    <div className={"room-split" + (chat ? " chat-open" : "")}>
      <VoiceRoom channel={channel} chat={chat} onChat={() => setChat(!chat)} />
      {chat && (
        <div className="room-chat">
          <ChatView key={channel.id} channel={channel} />
        </div>
      )}
    </div>
  );
}

/** The Chat button: a dot when there's chat you haven't seen, a red number for mentions. */
export function RoomChatButton({ channel, open, onClick }: { channel: Channel; open: boolean; onClick: () => void }) {
  const unread = useStore((s) => !open && isUnread(channel, s));
  const mentions = useStore((s) => (open ? 0 : s.mentions[channel.id] || 0));
  return (
    <button className={"btn small room-chat-btn" + (open ? " primary" : "")} onClick={onClick} title={open ? "Close the chat" : "Open the chat"}>
      <Icon name="chat" size={16} /> Chat
      {mentions > 0 ? <span className="badge inline">{mentions}</span> : unread ? <span className="new-dot" title="New messages" /> : null}
    </button>
  );
}

function VoiceRoom({ channel, chat, onChat }: { channel: Channel; chat: boolean; onChat: () => void }) {
  const v = useVoice();
  const inThis = v.channelId === channel.id;
  const others = useStore(
    (s) =>
      Object.values(s.voiceStates).filter((x) => x.channel_id === channel.id)
        .length,
  );
  const [focus, setFocus] = useState<string | null>(null);
  const [board, setBoard] = useState(false);
  const [fxOpen, setFxOpen] = useState(false);
  const [showPanel, setShowPanel] = useState<"start" | "director" | null>(null);
  const liveShow = useShows((s) => s.live[channel.id]);
  const me = useStore((s) => s.me?.id);

  if (!inThis) {
    return (
      <div className="voice-view idle">
        <div className="room-idle-chat">
          <RoomChatButton channel={channel} open={chat} onClick={onChat} />
        </div>
        <Icon name="speaker" size={48} />
        <h2>{channel.name}</h2>
        <p className="muted">
          {others ? `${others} connected` : "No one is here yet."}
        </p>
        <button
          className="btn green"
          onClick={() => joinVoice(channel.id)}
          disabled={v.status === "connecting"}
        >
          {v.status === "connecting"
            ? v.step
              ? v.step + "…"
              : "Connecting…"
            : "Join Voice"}
        </button>
        {v.error && <p className="form-error">{v.error}</p>}
        {channel.kind !== "watch" && channel.kind !== "stage" && <RoomLobbies channelId={channel.id} />}
      </div>
    );
  }

  const tiles: TileSpec[] = [];
  for (const p of participants()) {
    const screen = p.getTrackPublication(Track.Source.ScreenShare);
    // shown even when you're not watching it (with a "Watch" button)
    if (
      screen &&
      !screen.isMuted &&
      (screen.track || p.identity !== getRoom()?.localParticipant.identity)
    )
      tiles.push({
        key: p.identity + ":screen",
        participant: p,
        source: Track.Source.ScreenShare,
      });
    tiles.push({
      key: p.identity + ":cam",
      participant: p,
      source: Track.Source.Camera,
    });
  }
  const focused =
    tiles.find((t) => t.key === focus) ||
    tiles.find(
      (t) =>
        t.source === Track.Source.ScreenShare &&
        focus === null &&
        tiles.length > 2 &&
        false,
    );
  const rest = focused ? tiles.filter((t) => t !== focused) : tiles;

  return (
    <div className="voice-view">
      <header className="chat-header">
        <span className="chat-head-emoji">🔊</span>
        <span className="chat-title">{channel.name}</span>
        {channel.locked && <span className="muted small" title="Locked: only staff can come in">🔒 Locked</span>}
        <span className={"voice-label " + v.status}>
          {v.status === "connected"
            ? "Connected"
            : v.status === "reconnecting"
              ? "Reconnecting…"
              : v.step
                ? v.step + "…"
                : "Connecting…"}
        </span>
        <span className="flex-spacer" />
        <RoomChatButton channel={channel} open={chat} onClick={onChat} />
      </header>
      {v.screen && (
        <div className="voice-alert sharing">
          <span>🔴 You're sharing your screen</span>
          <button className="btn small red" onClick={stopScreenShare}>
            Stop sharing
          </button>
        </div>
      )}
      <LlambleVoice channel={channel} />
      {channel.kind !== "watch" && channel.kind !== "stage" && <RoomLobbies channelId={channel.id} />}
      {v.audioBlocked && (
        <button className="voice-alert clickable" onClick={enableAudio}>
          🔇 Your browser paused call sound. <b>Click here to hear everyone.</b>
        </button>
      )}
      {v.error && (
        <div className="voice-alert error">
          {v.error}
          <button
            className="btn small link"
            onClick={() => useVoice.setState({ error: null })}
          >
            Dismiss
          </button>
        </div>
      )}
      {focused ? (
        <div className="stage">
          <div className="stage-main">
            <Tile
              spec={focused}
              guildId={channel.guild_id}
              big
              onClick={() => setFocus(null)}
            />
          </div>
          <div className="stage-strip">
            {rest.map((t) => (
              <Tile
                key={t.key}
                spec={t}
                guildId={channel.guild_id}
                onClick={() => setFocus(t.key)}
              />
            ))}
          </div>
        </div>
      ) : (
        <div className={"tile-grid n" + Math.min(tiles.length, 9)}>
          {tiles.map((t) => (
            <Tile
              key={t.key}
              spec={t}
              guildId={channel.guild_id}
              onClick={() => setFocus(t.key)}
            />
          ))}
        </div>
      )}
      <ShowBanner onDirect={() => setShowPanel("director")} />
      <SoundboardTicker guildId={channel.guild_id} />
      <div className="call-controls">
        {showPanel === "start" && !liveShow && (
          <StartShow
            channelId={channel.id}
            onClose={() => setShowPanel(null)}
          />
        )}
        {showPanel === "director" && liveShow && (
          <DirectorPanel onClose={() => setShowPanel(null)} />
        )}
        {board && (
          <SoundboardPanel
            guildId={channel.guild_id}
            onClose={() => setBoard(false)}
          />
        )}
        {fxOpen && (
          <div className="camfx-pop">
            <div className="sb-head">
              <b>Camera effects</b>
              <button className="btn small" onClick={() => setFxOpen(false)}>
                Close
              </button>
            </div>
            <CameraFxPicker />
          </div>
        )}
        <button
          className={"call-btn" + (v.camera ? " on" : "")}
          onClick={toggleCamera}
          disabled={!v.canVideo}
          title="Camera"
        >
          <Icon name={v.camera ? "video" : "videoOff"} size={22} />
        </button>
        {v.canVideo && (
          <button
            className={"call-btn" + (fxOpen ? " on" : "")}
            onClick={() => (setFxOpen((o) => !o), setBoard(false))}
            title="Camera effects and face filters"
          >
            <span style={{ fontSize: 20 }}>✨</span>
          </button>
        )}
        {/* phones and tablets that can't share their screen don't get a dead button */}
        {(v.screen || canShareScreen()) && (
          <button
            className={"call-btn" + (v.screen ? " on" : "")}
            disabled={!v.canVideo || (!v.screen && !canShareScreen())}
            onClick={() =>
              v.screen
                ? stopScreenShare()
                : window.llambleNative
                  ? openModal({ kind: "screenPicker" })
                  : startScreenShare("", true, defaultShareQuality())
            }
            title={
              v.screen
                ? "Stop sharing your screen"
                : canShareScreen()
                  ? "Share screen"
                  : "This device can't share its screen"
            }
          >
            <Icon name={v.screen ? "x" : "screen"} size={22} />
          </button>
        )}
        {v.ptt && !v.muted && !v.deafened && (
          <span
            className={"ptt-pill" + (v.pttOpen ? " open" : "")}
            title="Push to talk (Settings → Voice & Video)"
          >
            {v.pttOpen
              ? "Talking"
              : `Hold ${keyLabel(pushToTalk().key)} to talk`}
          </span>
        )}
        <StreamGameButton />
        <RecordButton />
        <ReplayButton />
        <OverlayButton />
        {/* the show director is for server voice rooms; parties are calls */}
        {channel.guild_id && (
        <button
          className={
            "call-btn" +
            (liveShow?.status === "recording" ? " rec" : showPanel ? " on" : "")
          }
          onClick={() => {
            setBoard(false);
            setFxOpen(false);
            if (liveShow)
              setShowPanel(
                liveShow.director_id === me
                  ? showPanel
                    ? null
                    : "director"
                  : null,
              );
            else setShowPanel(showPanel ? null : "start");
          }}
          title={
            liveShow
              ? liveShow.director_id === me
                ? "Director controls"
                : "A show is on"
              : "Record a show"
          }
        >
          <span style={{ fontSize: 20 }}>🎬</span>
        </button>
        )}
        {v.canSpeak && (
          <button
            className={"call-btn" + (board ? " on" : "")}
            onClick={() => setBoard((b) => !b)}
            title="Soundboard"
          >
            <span style={{ fontSize: 20 }}>🎶</span>
          </button>
        )}
        <button
          className={"call-btn" + (v.muted ? " off" : "")}
          onClick={toggleMute}
          title={v.muted ? "Mic off: click to talk" : "Mute your mic"}
        >
          <Icon name={v.muted ? "micOff" : "mic"} size={22} />
        </button>
        <button
          className={"call-btn" + (v.deafened ? " off" : "")}
          onClick={toggleDeafen}
          title={v.deafened ? "Silent is on: you hear nobody and nobody hears you (movies and shared screens keep playing)" : "Silent: mic off and hear nobody (movies and shared screens keep playing)"}
        >
          <Icon name={v.deafened ? "headsetOff" : "headset"} size={22} />
        </button>
        <FriendsButton call />
        <VolumeMixButton kinds={["voices", "streams"]} look="call" />
        <ScreensButton />
        {channel.kind !== "watch" && channel.kind !== "stage" && <PlayGameButton channelId={channel.id} />}
        <button
          className="call-btn hang"
          onClick={() => leaveVoice()}
          title="Disconnect"
        >
          <Icon name="phoneOff" size={22} />
        </button>
      </div>
    </div>
  );
}

/** "Mute all screens": shows while someone's screen with sound is shared. */
function ScreensButton() {
  useVoice((s) => s.version);
  const off = useVoice((s) => s.screensMuted);
  const r = getRoom();
  const any = !!r && [...r.remoteParticipants.values()].some((p) => !!p.getTrackPublication(Track.Source.ScreenShareAudio));
  if (!any && !off) return null;
  return (
    <button
      className={"call-btn" + (off ? " off" : "")}
      onClick={() => setScreensMuted(!off)}
      title={off ? "All screens are muted: click to hear them again" : "Mute all screens (their sound, just for you)"}
      aria-label={off ? "Screens muted" : "Mute all screens"}
    >
      <Icon name={off ? "screenMute" : "screen"} size={22} />
    </button>
  );
}

export function Tile({
  spec,
  guildId,
  big,
  bare,
  onClick,
}: {
  spec: TileSpec;
  guildId: string | null;
  big?: boolean;
  /** no hide / pop-out / fullscreen buttons (the phone-style call screen) */
  bare?: boolean;
  onClick: () => void;
}) {
  useVoice((s) => s.version);
  const speaking = useVoice((s) =>
    s.speaking.includes(spec.participant.identity),
  );
  const user = useStore((s) => s.users[spec.participant.identity]);
  const vs = useStore((s) => s.voiceStates[spec.participant.identity]);
  const videoRef = useRef<HTMLVideoElement>(null);
  const pub = spec.participant.getTrackPublication(spec.source);
  const track = pub && !pub.isMuted ? pub.track : undefined;
  const isScreen = spec.source === Track.Source.ScreenShare;
  useWatch();
  const kind = isScreen ? "screen" : "camera";
  const id = spec.participant.identity;
  const local = id === getRoom()?.localParticipant.identity;
  // they're sending video but you chose not to watch it
  const hidden = !local && !!pub && !pub.isMuted && !watching(id, kind);

  useEffect(() => {
    const el = videoRef.current;
    if (!el || !track) return;
    track.attach(el);
    // coming back to the app: attach again, which makes the bandwidth saver ask for this
    // video again (in the Android app it could otherwise stay paused)
    const kick = () => {
      if (document.visibilityState !== "visible") return;
      track.detach(el);
      track.attach(el);
    };
    window.addEventListener("llamble-video-kick", kick);
    document.addEventListener("visibilitychange", kick);
    return () => {
      window.removeEventListener("llamble-video-kick", kick);
      document.removeEventListener("visibilitychange", kick);
      track.detach(el);
    };
  }, [track]);

  const fullscreen = (e: React.MouseEvent) => {
    e.stopPropagation();
    videoRef.current?.requestFullscreen?.();
  };
  // someone else's screen with sound: its own volume and mute, just for me
  const screenSound = isScreen && !local && !!spec.participant.getTrackPublication(Track.Source.ScreenShareAudio);
  const allScreensOff = useVoice((s) => s.screensMuted);
  return (
    <div
      className={
        "tile" +
        (speaking && !isScreen ? " speaking" : "") +
        (big ? " big" : "")
      }
      onClick={onClick}
      onContextMenu={(e) => userMenu(e, spec.participant.identity, guildId)}
    >
      {track && !hidden ? (
        <video
          ref={videoRef}
          autoPlay
          playsInline
          muted
          poster={BLANK_POSTER}
          className={isScreen ? "contain" : local && cameraFacing === "user" ? "mirror" : ""}
        />
      ) : hidden && isScreen ? (
        <div className="tile-avatar tile-watch">
          <Avatar user={user} size={big ? 96 : 64} />
          <button
            className="btn primary"
            onClick={(e) => {
              e.stopPropagation();
              setWatching(id, "screen", true);
            }}
          >
            ▶ Watch stream
          </button>
        </div>
      ) : (
        <div className="tile-avatar">
          <Avatar user={user} size={big ? 120 : 80} speaking={speaking} />
        </div>
      )}
      <div className="tile-name">
        {isScreen && <span className="live-tag">LIVE</span>}
        {vs?.muted && !isScreen && (
          <Icon name="micOff" size={14} className="red" />
        )}
        {memberName(guildId, user)}
        {isScreen ? "'s screen" : ""}
      </div>
      {screenSound && track && !hidden && (
        <div className={"tile-sound" + (screenMuted(id) || allScreensOff ? " off" : "")} onClick={(e) => e.stopPropagation()}>
          <button
            className="icon-btn"
            title={allScreensOff ? "All screens are muted (turn them back on with the screen button below)" : screenMuted(id) ? "Turn this screen's sound on" : "Mute this screen's sound"}
            aria-label={screenMuted(id) || allScreensOff ? "Screen sound off" : "Screen sound on"}
            onClick={() => (allScreensOff ? setScreensMuted(false) : setScreenMuted(id, !screenMuted(id)))}
          >
            <Icon name={screenMuted(id) || allScreensOff ? "speakerOff" : "speaker"} size={16} />
          </button>
          <input
            type="range"
            min={0}
            max={1}
            step={0.05}
            value={screenMuted(id) || allScreensOff ? 0 : screenVolume(id)}
            title="This screen's volume, just for you"
            aria-label="Screen volume"
            onChange={(e) => {
              if (allScreensOff) setScreensMuted(false);
              setScreenVolume(id, Number(e.target.value));
              if (Number(e.target.value) === 0) setScreenMuted(id, true);
            }}
          />
        </div>
      )}
      {hidden && !isScreen && (
        <button
          className="tile-show btn small"
          onClick={(e) => {
            e.stopPropagation();
            setWatching(id, "camera", true);
          }}
          title="You hid this camera"
        >
          Show video
        </button>
      )}
      {track && !hidden && !bare && (
        <div className="tile-btns">
          {!local && (
            <button
              className="icon-btn"
              onClick={(e) => {
                e.stopPropagation();
                setWatching(id, kind, false);
              }}
              title={isScreen ? "Stop watching" : "Hide their video"}
            >
              🚫
            </button>
          )}
          {canPopVideo() && (
            <button
              className="icon-btn"
              onClick={(e) => {
                e.stopPropagation();
                popOut(spec.participant.identity, spec.source);
              }}
              title="Pop out: a floating window you can drag anywhere, even over games"
            >
              ⧉
            </button>
          )}
          <button className="icon-btn" onClick={fullscreen} title="Fullscreen">
            <Icon name="expand" size={16} />
          </button>
        </div>
      )}
    </div>
  );
}

export function ScreenPicker({ onClose, mode = "share" }: { onClose: () => void; mode?: "share" | "record" }) {
  const recording = mode === "record";
  const [recFps, setRecFps] = useState<30 | 60>(60);
  const [recQ, setRecQ] = useState<RecQuality>("great");
  const [recSize, setRecSize] = useState<RecSize>(() => (Number(localStorage.getItem("llamble.recSize")) as RecSize) || 1440);
  const [sources, setSources] = useState<Awaited<
    ReturnType<NonNullable<typeof window.llambleNative>["getScreenSources"]>
  > | null>(null);
  const [tab, setTab] = useState<"screen" | "window">("screen");
  const [picked, setPicked] = useState<string | null>(null);
  // always starts on the shared app's (or game's) sound; change it here for this share only
  const [audio, setAudio] = useState<ShareSound>("app");
  // starts at your default (Settings → Voice & Video); changing it here is just for this share
  // in a show: start on the show's recording quality, so what you share matches what's recorded
  const [quality, setQuality] = useState<ShareQuality>(() => {
    const ch = useVoice.getState().channelId;
    const sh = ch ? useShows.getState().live[ch] : undefined;
    if (sh && (sh.status === "setup" || sh.status === "recording")) {
      const q = showQuality(sh);
      return `${q.res}${q.fps}` as ShareQuality;
    }
    return defaultShareQuality();
  });
  useStore((s) => s.config.media); // re-check the server's limits when they change

  const games = useGames((g) => g.list);
  const gameIds = new Set(
    games.map((g) => g.sourceId?.split(":").slice(0, 2).join(":")).filter(Boolean) as string[],
  );

  useEffect(() => {
    Promise.all([
      window.llambleNative!.getScreenSources(),
      refreshGames(),
    ]).then(([s, gs]) => {
      setSources(s);
      // a game is open: start on its window
      const key = (id: string) => id.split(":").slice(0, 2).join(":");
      const match = gs
        .map((g) => g.sourceId && s.find((x) => key(x.id) === key(g.sourceId!)))
        .find(Boolean);
      if (match) {
        setTab("window");
        setPicked(match.id);
      } else {
        setPicked(s.find((x) => x.kind === "screen")?.id ?? s[0]?.id ?? null);
      }
    });
  }, []);

  const go = async () => {
    if (!picked) return;
    onClose();
    if (recording) {
      localStorage.setItem("llamble.recSize", String(recSize));
      await startRecording(picked, recFps, recQ, audio, recSize);
    }
    else await startScreenShare(picked, audio, quality);
  };

  return (
    <div className="screen-picker">
      <div className="tabs">
        <button
          className={tab === "screen" ? "on" : ""}
          onClick={() => setTab("screen")}
        >
          Screens
        </button>
        <button
          className={tab === "window" ? "on" : ""}
          onClick={() => setTab("window")}
        >
          Applications
        </button>
      </div>
      <div className="source-grid">
        {sources === null && <div className="muted">Loading…</div>}
        {sources
          ?.filter((s) => s.kind === tab)
          .sort((a, b) => Number(gameIds.has(b.id.split(":").slice(0, 2).join(":"))) - Number(gameIds.has(a.id.split(":").slice(0, 2).join(":"))))
          .map((s) => (
            <div
              key={s.id}
              className={"source" + (picked === s.id ? " picked" : "")}
              onClick={() => setPicked(s.id)}
              onDoubleClick={go}
            >
              {gameIds.has(s.id.split(":").slice(0, 2).join(":")) && (
                <span className="source-game">🎮 Game</span>
              )}
              {s.thumbnail ? (
                <img src={s.thumbnail} alt="" />
              ) : (
                <div className="source-blank" />
              )}
              <div className="source-name ellipsis">
                {s.icon && <img src={s.icon} alt="" width={16} />} {s.name}
              </div>
            </div>
          ))}
      </div>
      <div className="share-opts">
        {recording ? (
          <>
            <label title="The video's size. Smaller windows are scaled up, bigger screens down, keeping their shape.">
              Size
              <select value={recSize} onChange={(e) => setRecSize(Number(e.target.value) as RecSize)}>
                <option value={1080}>1080p</option>
                <option value={1440}>1440p</option>
                <option value={2160}>4K</option>
                <option value={0}>Exactly as captured</option>
              </select>
            </label>
            <label>
              Smoothness
              <select value={recFps} onChange={(e) => setRecFps(Number(e.target.value) as 30 | 60)}>
                <option value={60}>60 fps</option>
                <option value={30}>30 fps</option>
              </select>
            </label>
            <label title="How much detail the video keeps. Higher makes bigger files.">
              Quality
              <select value={recQ} onChange={(e) => setRecQ(e.target.value as RecQuality)}>
                <option value="good">Good (smaller files)</option>
                <option value="great">Great</option>
                <option value="max">Max (big files)</option>
              </select>
            </label>
          </>
        ) : (
        <label>
          Quality (this share)
          <select
            value={quality}
            onChange={(e) => setQuality(e.target.value as ShareQuality)}
          >
            {SHARE_ORDER.map((q) => (
              <option key={q} value={q} disabled={!shareAllowed(q)}>
                {SHARE_LABELS[q]}
                {!shareAllowed(q) ? " (above server limit)" : ""}
              </option>
            ))}
          </select>
        </label>
        )}
        <label>
          Sound
          <select value={audio} onChange={(e) => setAudio(e.target.value as ShareSound)}>
            <option value="app">{picked?.startsWith("window:") ? "Just this app" : "Just the game"}</option>
            <option value="all">Everything playing on this PC</option>
            <option value="off">No sound</option>
          </select>
        </label>
        {audio !== "off" && (
          <span className="muted small" style={{ maxWidth: 260 }}>
            {audio === "all"
              ? "All your PC's sound (other call apps and music too), except Llamble's own."
              : picked?.startsWith("window:")
                ? "Only that app — not your other calls, music or notifications."
                : "The game you're playing; if none is open, everything except Llamble."}
          </span>
        )}
        <div className="grow" />
        <button className="btn" onClick={onClose}>
          Cancel
        </button>
        <button className="btn primary" disabled={!picked} onClick={go}>
          {recording ? "⏺ Start recording" : "Go Live"}
        </button>
      </div>
    </div>
  );
}

/** Save the instant replay (when it's on): the last stretch of your game, as a clip. */
function ReplayButton() {
  const running = useReplay((r) => !!r.running);
  const saving = useReplay((r) => r.saving);
  const keep = useReplay((r) => r.prefs.keep);
  if (!running) return null;
  return (
    <button className="call-btn" disabled={saving} title={`Save the last ${keep >= 60 ? keep / 60 + " min" : keep + " s"} as a clip (${hotkeyLabel("replay")})`} onClick={() => saveReplay()}>
      ⏪
    </button>
  );
}

/** Record your screen or a game on this PC (Windows app), separate from shows. */
function RecordButton() {
  const active = useNativeRec((r) => !!r.active);
  if (!canRecordNatively()) return null;
  return (
    <button className={"call-btn" + (active ? " rec" : "")} title={active ? "Stop recording your screen" : "Record your screen or a game (just you, on this PC)"} onClick={() => (active ? stopRecording() : pickRecording())}>
      ⏺
    </button>
  );
}

/** One click: "Stream Roblox" — shares the game's window with its sound at your default quality. */
function StreamGameButton() {
  const games = useGames((g) => g.list);
  const v = useVoice();
  const game = games.find((g) => g.sourceId);
  if (!game || v.screen || !v.canVideo) return null;
  return (
    <button
      className="call-btn stream-game"
      title={`Stream ${game.name} (its window and sound, ${SHARE_LABELS[defaultShareQuality()]})`}
      onClick={() =>
        startScreenShare(game.sourceId!, true, defaultShareQuality())
      }
    >
      <Icon name="gamepad" size={20} />
      <span className="ellipsis">Stream {game.name}</span>
    </button>
  );
}

/** Overlay on/off: the screen overlay in the Windows app, a pop-out window in browsers. */
function OverlayButton() {
  const enabled = useOverlayPrefs((s) => s.enabled);
  const pop = usePopout((s) => s.win);
  const native = !!window.llambleNative?.overlay;
  if (!native && !popoutSupported()) return null;
  const on = native ? enabled : !!pop;
  return (
    <button
      className={"call-btn" + (on ? " on" : "")}
      title={
        native
          ? on
            ? `Turn off overlay (${hotkeyLabel("edit")} moves it)`
            : "Show overlay on top of games"
          : on
            ? "Close the pop-out overlay"
            : "Pop out an always-on-top overlay"
      }
      onClick={async () => {
        if (native) {
          setOverlayPrefs({ enabled: !on });
          if (!on) toast(`Overlay on. Press ${hotkeyLabel("edit")} to move the widgets.`);
          return;
        }
        if (on) return closePopout();
        try {
          await openPopout();
        } catch (e: any) {
          toast(e.message, "error");
        }
      }}
    >
      <Icon name="expand" size={22} />
    </button>
  );
}

/** "Llamble is listening" + the first-time notice + what Llamble is saying. */
function LlambleVoice({ channel }: { channel: Channel }) {
  useStore((s) => s.config);
  const bot = useStore((s) => s.config.bot?.name || "Llamble");
  const notice = useStore(
    (s) => (s.config as any).voice_ai?.notice as string | undefined,
  );
  const { thinking, caption, convo } = useBotVoice();
  const users = useStore((s) => s.users);
  const myId = useStore((s) => s.me?.id);
  const listen = useListen();
  const [, force] = useState(0);
  useEffect(() => {
    const t = setInterval(() => force((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  if (!listeningIn(channel.id)) return null;
  const key = "llamble.voiceNotice." + channel.guild_id;
  const seen = localStorage.getItem(key) === "1";
  return (
    <>
      {!seen && notice && (
        <div className="voice-alert listen-notice">
          <div>
            <b>👂 {bot} is listening in this server's calls.</b> {notice}
          </div>
          <button
            className="btn small"
            onClick={() => (
              localStorage.setItem(key, "1"),
              force((n) => n + 1)
            )}
          >
            Got it
          </button>
        </div>
      )}
      <div className="listen-row">
        <span
          className="listen-badge"
          title={`Say "Hey ${bot}" and ask anything out loud`}
        >
          👂 {bot} is listening · say “Hey {bot}”
        </span>
        {thinking && !caption && (
          <span className="listen-thinking">{bot} is thinking…</span>
        )}
        {convo && convo.until > Date.now() && !thinking && (
          <span className="listen-convo">
            💬{" "}
            {convo.user === myId
              ? "Talking with you — just keep talking (say “thanks” to stop)"
              : `Talking with ${users[convo.user]?.display_name ?? "someone"}`}{" "}
            · {Math.max(0, Math.round((convo.until - Date.now()) / 1000))}s
          </span>
        )}
        {listen.suspended && (
          <span className="listen-warn">
            Click anywhere so {bot} can hear you
          </span>
        )}
        {!listen.capturing && !listen.suspended && (
          <span className="listen-warn">Not hearing you (muted?)</span>
        )}
      </div>
      {listen.heard && Date.now() - listen.heard.at < 8000 && (
        <div className="listen-heard">
          {bot} heard you: “{listen.heard.text}” {listen.heard.wake ? "✓" : ""}
        </div>
      )}
      {caption && (
        <div className="bot-caption">
          <b>🦙 {bot}:</b> {caption.text}
        </div>
      )}
    </>
  );
}
