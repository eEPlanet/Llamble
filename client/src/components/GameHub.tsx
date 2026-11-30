// Games in the app: Home → Games, each game's hub in the side panel, the lobby space (the
// same lobby the game shows inside itself), the game frame, Play a game from a call, the
// invite picker, and the staff settings.
import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { api, session } from "../api";
import { useStore } from "../store";
import { toast } from "../ui";
import {
  call, canPlay, closeGame, gameName, hostLobby, hubPackage, joinLobby, leaveLobby, loadGames, openGame, openGameHub, pkg, setFrameWindow,
  showFrame, shownHubs, useGames, type GamePackage, type Lobby,
} from "../gamehub";
import { Icon, Toggle } from "./common";

function TRow({ on, onChange, label }: { on: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <div className="perm-row">
      <span className="grow">{label}</span>
      <Toggle on={on} onChange={onChange} />
    </div>
  );
}

const NO_LOBBIES: never[] = [];

const PRIVACY: [string, string][] = [["open", "Open"], ["invite", "Invite only"], ["hidden", "Hidden"]];
const DELAYS: [number, string][] = [[0, "No delay"], [30, "30 s"], [120, "2 min"]];

function seatText(p: GamePackage): string {
  if (p.free) return "Free";
  const parts: string[] = [];
  if ((p.seats.total ?? 0) > 0) parts.push(`${p.seats.open ?? 0} of ${p.seats.total} seats open`);
  if (p.seats.personal) parts.push("you have your own copy");
  return parts.length ? parts.join(" · ") : "Not owned here";
}

/** The spectator rules, as lobby info shows them (so players know before they join). */
export function spectatorText(s: Record<string, any>, privacy: string): string {
  const p = PRIVACY.find(([k]) => k === privacy)?.[1] ?? "Open";
  if (s.spectators === false) return `${p} · No spectators`;
  let t = "Spectators: " + (s.free_look ? "free look" : "player view");
  const d = Number(s.delay_s || 0);
  if (d > 0) t += `, ${d < 60 ? d + " s" : d / 60 + " min"} delay`;
  if (s.talk_to_players) t += ", can talk to players";
  return `${p} · ${t}`;
}

// ---------------------------------------------------------------- Home → Games

export function GamesPage() {
  const { enabled, packages } = useGames();
  const [tab, setTab] = useState<"here" | "get" | "mine">("here");
  useEffect(() => {
    loadGames();
  }, []);
  if (!enabled) {
    return (
      <div className="games-page">
        <h1>Games</h1>
        <p className="muted">Games are turned off on this Llamble.</p>
      </div>
    );
  }
  return (
    <div className="games-page">
      <h1>Games</h1>
      <div className="watch-tabs">
        {([["here", "Games here"], ["get", "Get games"], ["mine", "My licenses"]] as const).map(([k, v]) => (
          <button key={k} className={"watch-tab" + (tab === k ? " on" : "")} onClick={() => setTab(k)}>
            {v}
          </button>
        ))}
      </div>
      {tab === "get" && <GetGames />}
      {tab === "mine" && <MyLicenses />}
      {tab === "here" && packages.length === 0 && <p className="muted">No games are here yet. Look in Get games.</p>}
      {tab === "here" && packages.map((p) => (
        <div key={p.id} className="game-card">
          <div className="game-card-head">
            <Icon name="gamepad" size={26} />
            <div className="grow">
              <div className="bold">{p.name}</div>
              <div className="muted small">
                {[p.studio, seatText(p), p.playing ? `${p.playing} playing` : ""].filter(Boolean).join(" · ")}
              </div>
            </div>
            <button className="btn secondary" onClick={() => openGameHub(p.id)}>
              Lobbies
            </button>
          </div>
          <div className="game-list">
            {p.games.map((g) => (
              <div key={g.id} className="game-row">
                <div className="grow">
                  <div>{g.name}</div>
                  {g.blurb && <div className="muted small">{g.blurb}</div>}
                </div>
                <button className="btn" disabled={!canPlay(p)} onClick={() => hostLobby(p.id, g.id).then((r) => r.ok && openGame(p.id, g.id, useGames.getState().lobby?.id))}>
                  Host
                </button>
                <button className="btn secondary" disabled={!canPlay(p)} onClick={() => call(p.id, { op: "quick_match", game: g.id }).then((r) => r.ok && openGameHub(p.id))}>
                  Quick match
                </button>
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

// ---------------------------------------------------------------- a game's hub

export function GameHubView({ scope }: { scope: string }) {
  const id = hubPackage(scope);
  const p = useGames((s) => s.packages.find((x) => x.id === id));
  const lobby = useGames((s) => (s.lobby?.package === id ? s.lobby : null));
  const list = useGames((s) => s.lists[id] ?? NO_LOBBIES);
  const [game, setGame] = useState<string>("");
  useEffect(() => {
    if (!p) loadGames();
    call(id, { op: "list_lobbies", filters: {} });
    const t = setInterval(() => call(id, { op: "list_lobbies", filters: {} }), 15000);
    return () => clearInterval(t);
  }, [id]);
  if (!p) return <div className="games-page muted">Loading…</div>;
  const g = game || p.games[0]?.id || "";
  return (
    <div className="games-page">
      <h1>
        <Icon name="gamepad" size={26} /> {p.name}
      </h1>
      <div className="muted small">{seatText(p)}</div>
      {lobby ? (
        <LobbySpace lobby={lobby} p={p} />
      ) : (
        <>
          <div className="game-host-row">
            {p.games.length > 1 && (
              <select value={g} onChange={(e) => setGame(e.target.value)}>
                {p.games.map((x) => (
                  <option key={x.id} value={x.id}>
                    {x.name}
                  </option>
                ))}
              </select>
            )}
            <button className="btn" disabled={!canPlay(p)} onClick={() => hostLobby(p.id, g)}>
              Host a lobby
            </button>
            <button className="btn secondary" disabled={!canPlay(p)} onClick={() => call(p.id, { op: "quick_match", game: g })}>
              Quick match
            </button>
            <button className="btn secondary" onClick={() => openGame(p.id, g)}>
              Open the game
            </button>
          </div>
          <h3>Lobbies</h3>
          {list.length === 0 && <p className="muted">No open lobbies right now. Host one and invite people.</p>}
          {list.map((l) => (
            <div key={l.id} className="lobby-row">
              <div className="grow">
                <div>
                  {l.host_name}'s {gameName(p.id, l.game)} · {l.players} playing · {l.slots_free} open
                </div>
                <div className="muted small">{spectatorText(l.settings, l.privacy)}</div>
              </div>
              {l.slots_free > 0 && l.state !== "playing" && l.privacy === "open" && (
                <button className="btn" onClick={() => joinLobby(p.id, l.id)}>
                  Join
                </button>
              )}
              {l.settings.spectators !== false && l.state === "playing" && (
                <button className="btn secondary" onClick={() => joinLobby(p.id, l.id, true)}>
                  Watch
                </button>
              )}
            </div>
          ))}
        </>
      )}
    </div>
  );
}

/** The lobby from outside the game: who's where, ready, settings, chat. */
function LobbySpace({ lobby, p }: { lobby: Lobby; p: GamePackage }) {
  const users = useStore((s) => s.users);
  const chat = useGames((s) => s.chat);
  const seat = useGames((s) => s.seat);
  const frame = useGames((s) => s.frame);
  const [text, setText] = useState("");
  const me = lobby.members.find((m) => m.user === lobby.you);
  const host = lobby.host === lobby.you;
  const info = p.games.find((x) => x.id === lobby.game);
  const max = info?.slots?.max ?? 2;
  const names = info?.slots?.names ?? [];
  const send = (msg: Record<string, any>) => call(p.id, msg);
  const playing = lobby.state === "playing";
  const watchers = lobby.members.filter((m) => m.spectator);
  const waiting = lobby.members.filter((m) => m.waiting);
  const notReady = lobby.members.some((m) => m.slot !== null && !m.bot && !m.ready && m.user !== lobby.host);
  const filled = lobby.members.filter((m) => m.slot !== null).length;
  const canStart = host && !playing && filled >= (info?.slots?.min ?? 2) && !notReady;
  return (
    <div className="lobby-space">
      <div className="lobby-head">
        <div className="grow">
          <div className="bold">
            {gameName(p.id, lobby.game)} lobby {playing ? "· playing" : lobby.state === "ended" ? "· game over" : ""}
          </div>
          <div className="muted small">
            Host: {host ? "you" : lobby.members.find((m) => m.user === lobby.host)?.name} · {spectatorText(lobby.settings, lobby.privacy)}
          </div>
        </div>
        <button className="btn" onClick={() => (frame?.package === p.id ? showFrame(true) : openGame(p.id, lobby.game, lobby.id))}>
          {frame?.package === p.id ? "Back to the game" : "Open the game"}
        </button>
      </div>
      {seat && seat.state === "waiting" && <div className="lobby-note">All seats are in use. You're number {seat.position} in line.</div>}
      {seat && seat.state === "offered" && (
        <div className="lobby-note">
          A seat is open for you.{" "}
          <button className="btn small" onClick={() => send({ op: "ready", on: true })}>
            Take it
          </button>
        </div>
      )}
      <div className="lobby-slots">
        {Array.from({ length: max }, (_, i) => {
          const m = lobby.members.find((x) => x.slot === i);
          return (
            <div key={i} className="lobby-slot">
              <span className="slot-name">{names[i] ?? `Slot ${i + 1}`}</span>
              {m ? (
                <span className="grow">
                  {m.name}
                  {m.user === lobby.you ? " (you)" : ""}
                  {m.user === lobby.host ? " · host" : ""}
                  {!m.bot && !playing && m.user !== lobby.host ? (m.ready ? " · ready" : " · not ready") : ""}
                  {m.away ? " · away" : ""}
                </span>
              ) : (
                <span className="grow muted">Open</span>
              )}
              {!m && !playing && me && me.slot !== i && (
                <button className="btn small secondary" onClick={() => send({ op: "pick_slot", slot: i })}>
                  Sit here
                </button>
              )}
              {!m && !playing && host && (
                <button className="btn small secondary" onClick={() => send({ op: "add_bot", slot: i, level: 2 })}>
                  Computer
                </button>
              )}
              {m && host && m.user !== lobby.you && !playing && (
                <button className="btn small secondary" onClick={() => send({ op: "kick", user: m.user })}>
                  {m.bot ? "Remove" : "Kick"}
                </button>
              )}
              {m && !host && m.away && !m.bot && m.user !== lobby.you && (
                <button className="btn small secondary" onClick={() => send({ op: "vote_kick", user: m.user })}>
                  Vote kick
                </button>
              )}
            </div>
          );
        })}
      </div>
      {playing && (me?.spectator || me?.slot === null) && <WatchArea lobby={lobby} p={p} />}
      {(watchers.length > 0 || waiting.length > 0) && (
        <div className="muted small">
          {watchers.length > 0 && <>Watching: {watchers.map((m) => m.name).join(", ")}. </>}
          {waiting.length > 0 && <>Waiting for a seat: {waiting.map((m) => m.name).join(", ")}.</>}
        </div>
      )}
      {host && !playing && (
        <div className="lobby-settings">
          <label>
            Lobby
            <select value={lobby.privacy} onChange={(e) => send({ op: "set_privacy", privacy: e.target.value })}>
              {PRIVACY.map(([k, v]) => (
                <option key={k} value={k}>
                  {v}
                </option>
              ))}
            </select>
          </label>
          <TRow on={lobby.settings.spectators !== false} onChange={(on) => send({ op: "set_setting", key: "spectators", value: on })} label="Spectators" />
          {lobby.settings.spectators !== false && (
            <>
              <TRow on={!!lobby.settings.free_look} onChange={(on) => send({ op: "set_setting", key: "free_look", value: on })} label="Free look" />
              <label>
                Delay
                <select value={lobby.settings.delay_s || 0} onChange={(e) => send({ op: "set_setting", key: "delay_s", value: Number(e.target.value) })}>
                  {DELAYS.map(([k, v]) => (
                    <option key={k} value={k}>
                      {v}
                    </option>
                  ))}
                </select>
              </label>
              <TRow on={!!lobby.settings.talk_to_players} onChange={(on) => send({ op: "set_setting", key: "talk_to_players", value: on })} label="Spectators can talk to players" />
            </>
          )}
        </div>
      )}
      <div className="lobby-actions">
        <button className="btn secondary" onClick={() => leaveLobby()}>
          Leave
        </button>
        <button className="btn secondary" onClick={() => useGames.setState({ inviting: true })}>
          Invite
        </button>
        {me?.spectator ? (
          <button className="btn secondary" onClick={() => send({ op: "spectate", on: false })}>
            Play instead
          </button>
        ) : (
          lobby.settings.spectators !== false && !(playing && me?.slot !== null) && (
            <button className="btn secondary" onClick={() => send({ op: "spectate", on: true })}>
              Watch instead
            </button>
          )
        )}
        {!host && me && me.slot !== null && !playing && (
          <button className="btn" onClick={() => send({ op: "ready", on: !me.ready })}>
            {me.ready ? "Not ready" : "Ready"}
          </button>
        )}
        {host && (
          <button className="btn" disabled={!canStart} onClick={() => send({ op: lobby.state === "ended" ? "rematch" : "start" })} title={notReady ? "Waiting for everyone to be ready" : ""}>
            {lobby.state === "ended" ? "Rematch" : "Start"}
          </button>
        )}
      </div>
      <div className="lobby-chat">
        {chat.length === 0 && <div className="muted small">{me?.spectator ? "Spectators chat with each other here." : "Chat with the lobby."}</div>}
        {chat.map((c, i) => (
          <div key={i} className="lobby-chat-line">
            <span className="bold">{users[c.from]?.display_name || c.name}</span>
            {c.spectator ? <span className="muted small"> (watching)</span> : null}: {c.text}
          </div>
        ))}
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (text.trim()) send({ op: "chat", text });
            setText("");
          }}
        >
          <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Message the lobby" maxLength={500} />
        </form>
      </div>
    </div>
  );
}

/** Watching from the lobby page: the game live, and whose view you're watching. */
function WatchArea({ lobby, p }: { lobby: Lobby; p: GamePackage }) {
  const frame = useGames((s) => s.frame);
  const [of, setOf] = useState<string>("public");
  const info = p.games.find((x) => x.id === lobby.game);
  const names = info?.slots?.names ?? [];
  const players = lobby.members.filter((m) => m.slot !== null).sort((a, b) => (a.slot ?? 0) - (b.slot ?? 0));
  const watching = frame?.package === p.id && frame.inline;
  return (
    <div className="watch-area">
      <div className="watch-area-bar">
        <span className="bold grow">Watching</span>
        <select
          value={of}
          onChange={(e) => {
            setOf(e.target.value);
            const v = e.target.value;
            call(p.id, { op: "watch", of: /^\d+$/.test(v) ? Number(v) : v });
          }}
        >
          <option value="public">The table</option>
          {players.map((m) => (
            <option key={m.user} value={String(m.slot)}>
              {m.name} ({names[m.slot!] ?? `slot ${m.slot! + 1}`})
            </option>
          ))}
          {lobby.settings.free_look && <option value="all">Whole game (free look)</option>}
        </select>
        {!watching && (
          <button className="btn small" onClick={() => openGame(p.id, lobby.game, lobby.id, true)}>
            Watch here
          </button>
        )}
      </div>
      <div className="watch-area-game" ref={(el) => useGames.getState().watchEl !== el && useGames.setState({ watchEl: el })} />
    </div>
  );
}

// ---------------------------------------------------------------- side panel hubs

/** The game hubs in the server list: games being played here that you can play, and yours. */
export function GameHubButtons() {
  const s = useGames();
  const selected = useStore((x) => x.selectedGuild);
  useEffect(() => {
    loadGames();
    const t = setInterval(loadGames, 30000);
    return () => clearInterval(t);
  }, []);
  if (!s.enabled) return null;
  const hubs = shownHubs(s);
  if (!hubs.length) return null;
  return (
    <>
      {hubs.map((p) => (
        <div key={p.id} className="guild-wrap">
          <button className={"guild-btn game-hub-btn" + (selected === "@game:" + p.id ? " active" : "")} title={`${p.name}${p.playing ? ` · ${p.playing} playing` : ""}`} onClick={() => openGameHub(p.id)}>
            <Icon name="gamepad" size={22} />
            {s.lobby?.package === p.id && <span className="discover-dot" />}
          </button>
        </div>
      ))}
      <div className="guild-sep" />
    </>
  );
}

// ---------------------------------------------------------------- the game frame

/** The game, in a sandboxed frame (no access to Llamble or your sign-in). */
export function GameFrame() {
  const frame = useGames((s) => s.frame);
  const ref = useRef<HTMLIFrameElement>(null);
  useEffect(() => {
    setFrameWindow(ref.current?.contentWindow ?? null);
  }, [frame?.url]);
  const watchEl = useGames((s) => s.watchEl);
  if (!frame) return null;
  const p = pkg(frame.package);
  const inline = !!frame.inline && !!watchEl;
  const body = (
    <div className={"game-frame" + (inline ? " inline" : "") + ((frame.inline ? inline : frame.shown) ? "" : " hidden")}>
      <div className="game-frame-bar">
        <Icon name="gamepad" size={18} />
        <span className="grow">{p ? gameName(p.id, frame.game) : "Game"}</span>
        <button
          className="btn small secondary"
          onClick={() => {
            showFrame(false);
            openGameHub(frame.package);
          }}
          title="The lobby in Llamble (the game keeps running)"
        >
          Lobby
        </button>
        <button className="btn small secondary" onClick={() => document.querySelector(".game-frame")?.requestFullscreen?.().catch(() => {})} title="Full screen">
          Full screen
        </button>
        <button className="icon-btn" onClick={() => closeGame()} title="Close the game (you stay in the lobby)">
          <Icon name="x" size={18} />
        </button>
      </div>
      <iframe ref={ref} key={frame.url} src={frame.url} sandbox="allow-scripts" allow="autoplay; fullscreen; gamepad" title="Game" />
    </div>
  );
  // watching from the lobby page: the game draws right there, like a shared screen
  return inline ? createPortal(body, watchEl!) : body;
}

/** Llamble's invite picker for the lobby (games never see friend lists). */
export function GameInvitePicker() {
  const open = useGames((s) => s.inviting);
  const lobby = useGames((s) => s.lobby);
  const friends = useStore((s) => s.friends);
  const [picked, setPicked] = useState<Record<string, boolean>>({});
  if (!open) return null;
  const close = () => {
    useGames.setState({ inviting: false });
    setPicked({});
  };
  const list = Object.values(friends).filter((f) => f.state === "friend" && !lobby?.members.some((m) => m.user === f.user.id));
  return (
    <div className="modal-backdrop game-modal" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal">
        <h2>Invite to the lobby</h2>
        {!lobby && <p className="muted">You're not in a lobby.</p>}
        {lobby && list.length === 0 && <p className="muted">Everyone you know is already here.</p>}
        <div className="invite-pick">
          {list.map((f) => (
            <label key={f.user.id} className="perm-row">
              <span className="grow">{f.user.display_name || f.user.username}</span>
              <input type="checkbox" checked={!!picked[f.user.id]} onChange={(e) => setPicked({ ...picked, [f.user.id]: e.target.checked })} />
            </label>
          ))}
        </div>
        <div className="modal-actions">
          <button className="btn secondary" onClick={close}>
            Cancel
          </button>
          <button
            className="btn"
            disabled={!lobby || !Object.values(picked).some(Boolean)}
            onClick={async () => {
              try {
                await api("/api/games/invite", { body: { lobby: lobby!.id, users: Object.keys(picked).filter((k) => picked[k]) } });
                toast("Invited");
                close();
              } catch (e: any) {
                toast(e.message, "error");
              }
            }}
          >
            Invite
          </button>
        </div>
      </div>
    </div>
  );
}

/** Invites that came in: join from here. */
export function GameInvites() {
  const invites = useGames((s) => s.invites);
  if (!invites.length) return null;
  const i = invites[0];
  const drop = () => useGames.setState((s) => ({ invites: s.invites.slice(1) }));
  return (
    <div className="game-invite">
      <Icon name="gamepad" size={20} />
      <span className="grow">
        {i.from_name} invited you to play {gameName(i.package, i.game)}
      </span>
      <button className="btn small secondary" onClick={drop}>
        Not now
      </button>
      <button
        className="btn small"
        onClick={async () => {
          drop();
          const r = await joinLobby(i.package, i.lobby);
          if (r.ok) openGame(i.package, i.game, i.lobby);
        }}
      >
        Join
      </button>
    </div>
  );
}

// ---------------------------------------------------------------- from a call

/** "Play a game" in a call, party or voice room: everyone here is invited to a locked lobby. */
export function PlayGameButton({ channelId }: { channelId: string }) {
  const { enabled, packages } = useGames();
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (!packages.length) loadGames();
  }, []);
  if (!enabled || !packages.some(canPlay)) return null;
  return (
    <div className="play-game-wrap">
      <button className={"call-btn" + (open ? " on" : "")} onClick={() => setOpen((o) => !o)} title="Play a game with everyone here">
        <Icon name="gamepad" size={22} />
      </button>
      {open && (
        <div className="play-game-menu">
          {packages.filter(canPlay).flatMap((p) =>
            p.games.map((g) => (
              <button
                key={p.id + g.id}
                className="menu-item"
                onClick={async () => {
                  setOpen(false);
                  const r = await hostLobby(p.id, g.id, channelId);
                  if (r.ok) openGame(p.id, g.id, useGames.getState().lobby?.id);
                }}
              >
                {g.name}
                {p.games.length > 1 || packages.length > 1 ? <span className="muted small"> · {p.name}</span> : null}
              </button>
            )),
          )}
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- staff settings

/** Settings → Games on this Llamble: turning games on means linking this Llamble to your Llamble account. */
export function GamesAdmin() {
  const [a, setA] = useState<any>(null);
  const [mgr, setMgr] = useState("");
  const [busy, setBusy] = useState(false);
  const packages = useGames((x) => x.packages);
  const load = () => api("/api/games/admin").then(setA).catch(() => setA({ error: true }));
  useEffect(() => {
    load();
    loadGames();
    const t = setInterval(load, 4000);
    return () => clearInterval(t);
  }, []);
  if (!a) return <p className="muted">Loading…</p>;
  if (a.error) return <p className="muted">Only instance admins (and people they allow) manage games.</p>;
  const put = async (body: Record<string, any>) => {
    try {
      setA(await api("/api/games/admin", { method: "PUT", body }));
      loadGames();
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  const link = async () => {
    try {
      const r = await api("/api/games/admin/link", { body: { server: session.server || location.origin } });
      window.open(r.url, "_blank", "noopener");
      toast("Finish in the browser window that opened");
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  const install = async (file: File) => {
    setBusy(true);
    try {
      const r = await fetch(session.server + "/api/games/packages", { method: "POST", headers: { Authorization: "Bearer " + (session.token || ""), "Content-Type": "application/octet-stream" }, body: file });
      const j = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(j.error || j.message || "The game couldn't be installed");
      toast(`Installed ${j.name} ${j.version}`);
      loadGames();
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };
  return (
    <div>
      <h2>Games</h2>
      <p className="muted small">Games people play together, in lobbies. Games come from the Llamble Store (part of your Llamble account), and the store checks and signs every one.</p>
      {!a.linked ? (
        <div className="perm-row">
          <span className="grow">Games are off. Turning them on links this Llamble to your Llamble account (llamble.com).</span>
          {a.admin ? (
            <button className="btn" onClick={link}>
              Link to your Llamble account
            </button>
          ) : (
            <span className="muted small">An instance admin can turn them on.</span>
          )}
        </div>
      ) : (
        <>
          <div className="perm-row">
            <span className="grow">
              Linked to the Llamble account <b>{a.linked.account}</b>
              {a.linked.name && <> as <b>{a.linked.name}</b></>}
              {a.instance_id && (
                <span className="muted small" style={{ display: "block" }} title={a.instance_id}>
                  This Llamble's ID: {a.instance_id.slice(0, 13)}…
                </span>
              )}
            </span>
            {a.admin && (
              <button className="btn small secondary" onClick={() => api("/api/games/admin/unlink", { method: "POST" }).then(load)}>
                Unlink
              </button>
            )}
          </div>
          {a.admin && <TRow on={a.enabled} onChange={(on) => put({ enabled: on })} label="Games" />}
          {a.admin && <TRow on={a.autojoin} onChange={(on) => put({ autojoin: on })} label="When a seat frees up, the next person in line joins automatically" />}
          {a.admin && (
            <>
              <h3>Who else can add games and accept seats</h3>
              <p className="muted small">Instance admins always can. Add others here (not mods unless you want them).</p>
              {a.managers.map((m: any) => (
                <div key={m.id} className="perm-row">
                  <span className="grow">{m.name || m.username}</span>
                  <button className="btn small secondary" onClick={() => put({ managers: a.managers.filter((x: any) => x.id !== m.id).map((x: any) => x.username) })}>
                    Remove
                  </button>
                </div>
              ))}
              <div className="row-form">
                <input placeholder="Username" value={mgr} onChange={(e) => setMgr(e.target.value)} />
                <button className="btn" disabled={!mgr.trim()} onClick={() => put({ managers: [...a.managers.map((x: any) => x.username), mgr.trim()] }).then(() => setMgr(""))}>
                  Add
                </button>
              </div>
            </>
          )}
          {a.suggestions.length > 0 && <h3>Suggested by members</h3>}
          {a.suggestions.map((g: any) => (
            <div key={g.id} className="perm-row">
              <span className="grow">
                {g.title} <span className="muted small">· {g.by}{g.note ? ` · "${g.note}"` : ""}</span>
              </span>
              <button className="btn small" onClick={() => installFromStore(g.slug).then(load)}>
                Add it
              </button>
              <button className="btn small secondary" onClick={() => api(`/api/games/suggestions/${g.id}`, { method: "DELETE" }).then(load)}>
                Dismiss
              </button>
            </div>
          ))}
          <OfferedSeats />
          <h3>Installed games</h3>
          {packages.length === 0 && <p className="muted small">None yet. Add them from Home → Games → Get games.</p>}
          {packages.map((p) => (
            <div key={p.id} className="perm-row">
              <span className="grow">
                {p.name} <span className="muted small">{p.version} · {seatText(p)}</span>
              </span>
              <button
                className="btn small secondary"
                onClick={async () => {
                  await api(`/api/games/packages/${encodeURIComponent(p.id)}`, { method: "DELETE" });
                  loadGames();
                }}
              >
                Remove
              </button>
            </div>
          ))}
          <label className="link-btn small file-btn">
            {busy ? "Installing…" : "Install from a file instead"}
            <input type="file" accept=".llgame" hidden disabled={busy} onChange={(e) => e.target.files?.[0] && install(e.target.files[0])} />
          </label>
        </>
      )}
    </div>
  );
}

export async function installFromStore(slug: string) {
  try {
    const r = await api("/api/games/store/install", { body: { slug } });
    toast(`Added ${r.name}`);
    loadGames();
    return true;
  } catch (e: any) {
    toast(e.message, "error");
    return false;
  }
}

/** Seat packs members offered to this Llamble: accept them (or not). */
function OfferedSeats() {
  const [list, setList] = useState<any[]>([]);
  const load = () => api("/api/games/licenses").then((r) => setList(r.licenses.filter((l: any) => l.lent === "offered" && !l.mine)));
  useEffect(() => {
    load();
  }, []);
  if (!list.length) return null;
  return (
    <>
      <h3>Seats offered to this Llamble</h3>
      {list.map((l) => (
        <div key={l.id} className="perm-row">
          <span className="grow">
            {l.owner_name}: {l.seats} seats of {pkg(l.package)?.name ?? l.package}
          </span>
          <button className="btn small" onClick={() => api(`/api/games/licenses/${l.id}`, { body: { action: "accept" } }).then(load).then(loadGames)}>
            Accept
          </button>
          <button className="btn small secondary" onClick={() => api(`/api/games/licenses/${l.id}`, { body: { action: "decline" } }).then(load)}>
            Decline
          </button>
        </div>
      ))}
    </>
  );
}

/** Home → Games → Get games: the store's games. Staff add them; everyone else suggests them. */
export function GetGames() {
  const [r, setR] = useState<any>(null);
  const load = () => api("/api/games/store").then(setR).catch(() => setR({ error: true }));
  useEffect(() => {
    load();
  }, []);
  if (!r) return <p className="muted">Loading the store…</p>;
  if (r.error) return <p className="muted">The Llamble Store can't be reached right now.</p>;
  return (
    <div className="game-list">
      {r.items.length === 0 && <p className="muted">No games in the store yet.</p>}
      {r.items.map((i: any) => (
        <div key={i.slug} className="game-row">
          <div className="grow">
            <div>{i.title}</div>
            <div className="muted small">
              {i.free ? "Free" : `$${(i.price_cents / 100).toFixed(2)}`}
              {i.min_seats > 1 ? ` · comes with ${i.min_seats} seats` : ""}
              {i.tagline ? ` · ${i.tagline}` : ""}
            </div>
          </div>
          {i.installed ? (
            <span className="muted small">Here</span>
          ) : r.manager && i.free ? (
            <button className="btn" onClick={() => installFromStore(i.slug).then(load)}>
              Add
            </button>
          ) : (
            <>
              <a className="btn secondary" href={i.url} target="_blank" rel="noopener">
                Store page
              </a>
              {!r.manager && (
                <button className="btn" onClick={() => api("/api/games/suggest", { body: { slug: i.slug, title: i.title } }).then(() => toast("Suggested to the admins"))}>
                  Suggest
                </button>
              )}
            </>
          )}
        </div>
      ))}
    </div>
  );
}

/** Your licenses from the store: add one, offer a seat pack to this Llamble, take it back. */
export function MyLicenses() {
  const [list, setList] = useState<any[]>([]);
  const load = () => api("/api/games/licenses").then((r) => setList(r.licenses.filter((l: any) => l.mine))).catch(() => {});
  useEffect(() => {
    load();
  }, []);
  return (
    <div className="game-list">
      {list.map((l) => (
        <div key={l.id} className="game-row">
          <div className="grow">
            {pkg(l.package)?.name ?? l.package}
            <div className="muted small">
              {l.lent === "instance"
                ? `${l.seats} seats lent to everyone here`
                : `${l.min_seats > 1 ? `You and ${l.min_seats - 1} other${l.min_seats > 2 ? "s" : ""}` : "Just you"}${l.lent === "offered" ? ` · ${l.seats} seats offered to this Llamble` : ""}`}
            </div>
          </div>
          {l.seats > 1 && !l.lent && (
            <button className="btn small secondary" onClick={() => api(`/api/games/licenses/${l.id}`, { body: { action: "offer" } }).then(load)}>
              Offer to this Llamble
            </button>
          )}
          {l.lent && (
            <button className="btn small secondary" onClick={() => api(`/api/games/licenses/${l.id}`, { body: { action: "take_back" } }).then(load).then(loadGames)}>
              Take back
            </button>
          )}
        </div>
      ))}
      <LicenseAdd />
    </div>
  );
}

/** Add a license file from the store. */
export function LicenseAdd() {
  return (
    <label className="btn secondary file-btn">
      Add a license file
      <input
        type="file"
        accept=".llamble-license,.json"
        hidden
        onChange={async (e) => {
          const f = e.target.files?.[0];
          if (!f) return;
          try {
            const r = await api("/api/games/licenses", { body: JSON.parse(await f.text()) });
            toast(`License added: ${r.kind === "instance" ? `${r.seats} seats for everyone here` : "yours"}`);
            loadGames();
          } catch (err: any) {
            toast(err.message || "That isn't a license file", "error");
          }
          e.target.value = "";
        }}
      />
    </label>
  );
}
