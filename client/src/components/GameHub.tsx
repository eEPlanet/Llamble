// Games in the app: Home → Play, each game's hub in the side panel, the lobby space (the
// same lobby the game shows inside itself), the game frame, Play a game from a call, the
// invite picker, and the staff settings.
import { useAllowed } from "../limits";
import { useFeature } from "../features";
import { DeviceAppTiles } from "./DeviceApps";
import { usePlay } from "../play";
import { checkPlay, goPlay, loadPlayGames, usePlayLink } from "../playlink";
import { PlayAddress, PlayJoin, useTestTaps } from "./PlayStart";
import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { create } from "zustand";
import { api, media, session } from "../api";
import { can, useStore } from "../store";
import { P, type Channel } from "../types";
import { openMenu, openModal, toast } from "../ui";
import {
  enterSpace, loadPlaces, newLobby, playSolo, soloGame, launchGame, loadOwnGames, playOwnSlug, type OwnGame, type GameOption, type LobbyAccess, type LobbyChannel, type Places, type Reach,
  askToJoin, call, canPlay, checkGameUpdates, closeGame, okGameRating, updateGame, gameName, hostLobby, hubPackage, joinLobby, leaveLobby, lobbiesFrom, lobbyFilters, loadGames, myCall, openGame, openGameHub, openLauncher, showLobbyPage, passesFilters, pkg, RATINGS, ratingName, setLobbyFilters, reportGameArea, setFrameWindow, setGameFullscreen,
  showFrame, shownHubs, startFromSheet, backToLlamble, nativeGame, retryNative, deviceState, downloadGame, uninstallGame, refreshDevice, sizeText, nativeFor, setGamePanel, gamePanelAction, useFullNote, startLobby, useGames, type GameInfo, type GamePackage, type GameStatus, type JoinRule, type Lobby, type LobbyListing, type LobbyMember, type LobbyOrigin, type Tournament,
} from "../gamehub";
import { useFollowing } from "../gameask";
import { answerAsk, askButtons, askText, useAsks } from "../gameask";
import { setGameVoiceWanted, useGameVoice } from "../gamevoice";
import { leaveVoice, toggleDeafen, toggleMute, useVoice } from "../voice";
import { hotkeyLabel } from "../overlay";
import { useIsPhone } from "../phone";
import { GamePanelCard } from "./GamePanelCard";
import { useApps } from "../apps";
import type { LobbySheet } from "../gamehub";
import { Avatar, Icon, Toggle } from "./common";
import { usePlayFor } from "../play";
import { SafetyLinks } from "./Safety";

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
const MODE_NAMES: Record<string, string> = { feed: "the table", follow: "follow a player", free: "free look" };
const ROTATION_NAMES: Record<string, string> = { hold: "Keep the same players", winner_stays: "Winner stays", everyone_rotates: "Everyone rotates", tournament: "Tournament" };
const STATE_NAMES: Record<string, string> = { open: "Waiting", playing: "Playing", ended: "Finished" };

/** The ways spectators may watch (old lobbies only have free_look). */
function modesOf(s: Record<string, any>): string[] {
  if (Array.isArray(s.spectate_modes)) return s.spectate_modes;
  return s.free_look ? ["feed", "follow", "free"] : ["feed", "follow"];
}

function seatText(p: GamePackage): string {
  if (p.own) return "Your copy · plays from the Llamble Store, only you see it here";
  if (p.free) return "Free";
  const parts: string[] = [];
  if ((p.seats.total ?? 0) >= 1_000_000) parts.push("unlimited seats");
  else if ((p.seats.total ?? 0) > 0) parts.push(`${p.seats.open ?? 0} of ${p.seats.total} seats open`);
  if (p.seats.reserved) parts.push(`${p.seats.reserved} reserved${p.seats.idle_shared ? ` (${p.seats.idle_shared} shared while idle)` : ""}`);
  if (p.seats.my_reserved) parts.push("one is yours");
  if (p.seats.personal) parts.push("you have your own copy");
  return parts.length ? parts.join(" · ") : "Not owned here";
}

/** The game's add-ons in its hub: which come with it, which you own, the seats lent here. */
function AddonsLine({ p }: { p: GamePackage }) {
  const list = (p.addons ?? []).filter((a) => a.installed || a.mine);
  if (!list.length) return null;
  return (
    <div className="muted small game-addons">
      Add-ons:{" "}
      {list.map((a, i) => (
        <span key={a.id}>
          {i > 0 && ", "}
          {a.name}
          {a.included ? " (comes with the game)" : a.free ? " (free)" : a.mine ? " (yours)" : a.unlimited ? " (unlimited seats here)" : a.pool ? ` (${a.pool} seat${a.pool === 1 ? "" : "s"} here)` : " (no seats here)"}
          {!a.installed && " · not on this Llamble yet"}
        </span>
      ))}
    </div>
  );
}

/** A lobby's add-ons: the host turns them on or off; one is only on in a match if everyone
 * playing is covered (their own copy, included, free, or a seat lent here). */
function LobbyAddons({ lobby, send, host, playing }: { lobby: Lobby; send: (m: Record<string, any>) => void; host: boolean; playing: boolean }) {
  const list = lobby.addons ?? [];
  if (!list.length) return null;
  const active = lobby.addons_active ?? [];
  return (
    <div className="lobby-addons">
      <h4>Add-ons</h4>
      {list.map((a) => (
        <div key={a.id} className="perm-row">
          <span className="grow">
            {a.name}
            <span className="muted small">
              {a.included ? " · comes with the game" : a.free ? " · free" : ""}
              {playing && active.includes(a.id) ? " · on in this match" : ""}
              {a.on && !playing && (a.ready ? (a.need ? ` · ${a.need} use${a.need === 1 ? "s" : ""} a seat lent here` : " · everyone has it") : ` · ${a.why}: ${a.uncovered.join(", ")} don't have it`)}
            </span>
          </span>
          {host && !playing ? (
            <button className={"btn small" + (a.on ? "" : " secondary")} onClick={() => send({ op: "set_addon", id: a.id, on: !a.on })}>
              {a.on ? "On" : "Off"}
            </button>
          ) : (
            <span className="muted small">{a.on ? "On" : "Off"}</span>
          )}
        </div>
      ))}
    </div>
  );
}

/** Who may join a lobby without an invite, in words (the call or voice room it started from). */
export function joinText(join: JoinRule, origin?: LobbyOrigin | null): string {
  if (join === "open") return "Open to everyone";
  if (join === "server") return "Anyone in this server";
  if (join === "call") return origin?.kind === "voice_room" ? "Only this voice room" : "Only people in this call";
  if (join === "members") return origin?.kind === "party" ? "Only this party's members" : "Only the people in this chat";
  return "Invite only";
}

/** Where a lobby was started, in words ("" for Home → Play). */
export function originText(o?: LobbyOrigin | null): string {
  if (!o) return "";
  if (o.kind === "voice_room") return `Started in 🔊 ${o.name ?? "a voice room"}`;
  if (o.kind === "private") return "";
  if (o.kind === "party") return `Started in the party ${o.name ?? ""}`.trim();
  if (o.kind === "dm") return "Started in a DM";
  return o.guild && o.name ? `Started in ${o.name}` : "";
}

/** The join rule and spectator rules, as lobby info shows them (so players know before they join). */
export function spectatorText(s: Record<string, any>, privacy: string, join?: JoinRule, origin?: LobbyOrigin | null): string {
  const p = join ? joinText(join, origin) : (PRIVACY.find(([k]) => k === privacy)?.[1] ?? "Open");
  if (s.spectators === false) return `${p} · No spectators`;
  let t = "Spectators: " + modesOf(s).map((m) => MODE_NAMES[m] ?? m).join(", ");
  const d = Number(s.delay_s || 0);
  if (d > 0) t += `, ${d < 60 ? d + " s" : d / 60 + " min"} delay`;
  if (s.talk_to_players) t += ", can talk to players";
  return `${p} · ${t}`;
}

// ---------------------------------------------------------------- Home → Play

/** The Play page: your games in one library. What's on this Llamble, what you own, and (once
 *  you're signed in there) what's only on Llamble Play. */
export function GamesPage({ play }: { play?: boolean } = {}) {
  const { enabled, packages, manager, held } = useGames();
  const [tab, setTab] = useState<"library" | "get" | "mine">("library");
  /** the game whose leaderboards and achievements are open: package + game */
  const [statsOf, setStatsOf] = useState<string>("");
  const [checking, setChecking] = useState(false);
  const [find, setFind] = useState("");
  const hasOwn = useOwnCount((s) => s.n > 0);
  const onPlay = usePlay((p) => p.on);
  const kid = useStore((s) => !!s.me?.is_kid);
  useEffect(() => {
    // opening the page asks the store about updates (the server limits how often)
    loadGames().then(() => checkGameUpdates());
  }, []);
  const tap = useTestTaps();
  const title = <h1 className="library-title" onClick={tap}>🎲 Play</h1>;
  // Llamble Play is for adults, and it's no use from Llamble Play itself
  const net = !onPlay && !kid;
  if (!enabled) {
    return (
      <div className="library games-library">
        {title}
        <p className="muted">Games are turned off on this Llamble.</p>
        {net && <OnlyOnPlay find="" known={[]} />}
      </div>
    );
  }
  const shown = packages.filter((p) => matches(find, p.store?.title || p.name, p.studio, ...p.games.map((g) => g.name)));
  const here = shown.filter((p) => !p.own);
  const own = shown.filter((p) => p.own);
  const tiles = (list: GamePackage[]) => list.map((p) => <GameTile key={p.id} p={p} statsOf={statsOf} setStatsOf={setStatsOf} />);
  return (
    <div className="library games-library">
      {title}
      {/* Llamble Play: just the library (staff add the games) */}
      {!play && (
        <div className="watch-tabs">
          {([["library", "Library"], ["mine", "Licenses and seats"], ["get", "Get games"]] as const).map(([k, v]) => (
            <button key={k} className={"watch-tab" + (tab === k ? " on" : "")} onClick={() => setTab(k)}>
              {v}
            </button>
          ))}
        </div>
      )}
      {tab === "get" && <GetGames />}
      {tab === "mine" && <MyLicenses only="game" />}
      {tab === "library" && (
        <>
          <input className="play-search" type="search" value={find} onChange={(e) => setFind(e.target.value)} placeholder="Search your games" aria-label="Search your games" />
          {manager && (
            <div className="row gap center-v game-updates-bar">
              <span className="muted small grow">Games here check the Llamble Store for updates every hour.</span>
              <button
                className="btn small secondary"
                disabled={checking}
                onClick={async () => {
                  setChecking(true);
                  await checkGameUpdates(true);
                  setChecking(false);
                }}
              >
                {checking ? "Checking…" : "Check now"}
              </button>
            </div>
          )}
          {(held || []).map((h) => (
              <div key={h.id} className="game-card game-held">
                <div className="game-card-head">
                  <Icon name="gamepad" size={26} />
                  <div className="grow">
                    <div className="bold">{h.name}</div>
                    <div className="muted small">
                      Hidden: the store now rates it {ratingName(h.rating)}, above the highest rating allowed here. An admin can show it anyway.
                    </div>
                  </div>
                  <button className="btn secondary" onClick={() => okGameRating(h.id)}>
                    Show it at {ratingName(h.rating)}
                  </button>
                </div>
              </div>
            ))}
          <section className="play-group" data-group="here">
            <h2 className="play-h">{onPlay ? "On Llamble Play" : "On this Llamble"}</h2>
            {here.length > 0 ? (
              <div className="apps-grid">{tiles(here)}</div>
            ) : (
              <p className="muted small">{find ? "Nothing here matches." : `No games are here yet.${manager ? " Look in Get games." : onPlay ? "" : " Ask an admin to add one."}`}</p>
            )}
          </section>
          <section className="play-group" data-group="own" style={!own.length && !hasOwn ? { display: "none" } : undefined}>
            <h2 className="play-h">You own</h2>
            <div className="apps-grid">
              {tiles(own)}
              <OwnGames find={find} />
            </div>
          </section>
          <DeviceAppTiles find={find} />
          {net && <OnlyOnPlay find={find} known={packages.map((p) => p.id)} />}
        </>
      )}
    </div>
  );
}

const matches = (find: string, ...texts: (string | null | undefined)[]) => {
  const f = find.trim().toLowerCase();
  return !f || texts.some((t) => t?.toLowerCase().includes(f));
};

/** Games on Llamble Play that neither this Llamble nor you have. Opening one moves the app to
 *  Llamble Play. Shows nothing but a testers' link while Llamble Play isn't there. */
function OnlyOnPlay({ find, known }: { find: string; known: string[] }) {
  const { state, token, games } = usePlayLink();
  const ownGames = useOwnCount((s) => s.packages);
  const [join, setJoin] = useState(false);
  useEffect(() => {
    checkPlay().then(loadPlayGames);
  }, [token]);
  if (state === "unknown" || state === "checking") return null;
  if (state === "down") return <PlayAddress />;
  const list = (games || []).filter((p) => !p.own && !known.includes(p.id) && !ownGames.includes(p.id));
  const shown = list.filter((p) => matches(find, p.store?.title || p.name, p.studio, ...p.games.map((g) => g.name)));
  return (
    <section className="play-group" data-group="play">
      <div className="row gap center-v wrap">
        <h2 className="play-h grow">Only on Llamble Play</h2>
        {token && (
          <button className="btn secondary small" onClick={() => goPlay()}>
            Go to Llamble Play
          </button>
        )}
      </div>
      {!token ? (
        <div className="play-invite">
          <p>Play with people outside this Llamble: games, quick matches and lobbies with voice. It's run by Llamble, and for people 18 and over.</p>
          {join ? (
            <PlayJoin onDone={() => setJoin(false)} />
          ) : (
            <button className="btn primary" onClick={() => setJoin(true)}>
              Get started
            </button>
          )}
        </div>
      ) : shown.length ? (
        <>
          <p className="muted small">Opening one of these takes you to Llamble Play. Your Llamble's chats and voice wait here until you come back.</p>
          <div className="apps-grid">
            {shown.map((p) => (
              <div key={p.id} className="app-tile game-tile">
                <button className="tile-art" onClick={() => goPlay(p.id)} aria-label={`Open ${p.store?.title || p.name} on Llamble Play`}>
                  {p.store?.cover ? <img className="tile-cover" src={p.store.cover} alt="" /> : <Icon name="gamepad" size={44} />}
                  {p.playing > 0 && <span className="tile-live">{p.playing} playing</span>}
                </button>
                <div>
                  <div className="bold">{p.store?.title || p.name}</div>
                  <div className="muted small">{[p.studio, p.free ? "Free" : ""].filter(Boolean).join(" · ")}</div>
                </div>
                {p.store?.tagline && <p className="small">{p.store.tagline}</p>}
                <div className="row gap wrap tile-actions">
                  <button className="btn primary small" onClick={() => goPlay(p.id)}>
                    Open on Llamble Play
                  </button>
                </div>
              </div>
            ))}
          </div>
        </>
      ) : (
        <p className="muted small">{games === null ? "Loading…" : find && list.length ? "Nothing here matches." : "Nothing there that you don't already have here."}</p>
      )}
      <PlayAddress />
    </section>
  );
}

/** One game in the library. */
function GameTile({ p, statsOf, setStatsOf }: { p: GamePackage; statsOf: string; setStatsOf: (v: string) => void }) {
  return (
    <div className="app-tile game-tile">
      <button className="tile-art" onClick={() => openGameHub(p.id)} aria-label={`Open ${p.store?.title || p.name}`}>
        {p.store?.cover ? <img className="tile-cover" src={p.store.cover} alt="" /> : <Icon name="gamepad" size={44} />}
        {p.playing > 0 && <span className="tile-live">{p.playing} playing</span>}
      </button>
      <div>
        <div className="bold">{p.store?.title || p.name}</div>
        <div className="muted small">{[p.studio, seatText(p)].filter(Boolean).join(" · ")}</div>
      </div>
      {p.store?.tagline && <p className="small">{p.store.tagline}</p>}
      <ul className="tile-games small">
        {p.games.map((g) => (
          <li key={g.id} className="game-row">
            <span className="bold">{g.name}</span>
            {g.rating && <span className="game-rating" title="Age rating (rated by the publisher)"> {ratingName(g.rating)}</span>}
            {g.blurb && <span className="muted"> {g.blurb}</span>}
            {(g as any).hosting?.how === "unavailable" && <div className="muted hosting-unavailable">{(g as any).hosting.text}</div>}
            {(g as any).hosting?.how === "player" && <div className="muted">Hosted by a player on the Llamble Windows app</div>}
          </li>
        ))}
      </ul>
      {p.update && (
        <div className={"muted small game-update-note" + (p.update.status === "failed" ? " error" : "")}>
          {p.update.status === "available"
            ? `Update available: version ${p.update.version}.`
            : p.update.status === "queued"
              ? `Updating to version ${p.update.version} when the matches on this version end.`
              : `The update to version ${p.update.version} didn't install${p.update.error ? `: ${p.update.error}` : ""}.`}
        </div>
      )}
      <div className="row gap wrap tile-actions">
        <button className="btn primary small" onClick={() => openGameHub(p.id)}>
          Open
        </button>
        {(p.update?.status === "available" || p.update?.status === "failed") && (
          <button className="btn secondary small" onClick={() => updateGame(p.id)} title={`Version ${p.update.version} from the Llamble Store`}>
            Update
          </button>
        )}
        <button className={"btn secondary small" + (statsOf.startsWith(p.id + "/") ? " on" : "")} onClick={() => setStatsOf(statsOf.startsWith(p.id + "/") ? "" : p.id + "/" + (p.games[0]?.id ?? ""))}>
          Leaderboards
        </button>
      </div>
      {statsOf.startsWith(p.id + "/") && (
        <div className="tile-stats">
          {p.games.length > 1 && <Seg value={statsOf} onChange={setStatsOf} options={p.games.map((g) => [p.id + "/" + g.id, g.name] as [string, string])} />}
          {p.games.filter((g) => statsOf === p.id + "/" + g.id).map((g) => (
            <GameStats key={g.id} p={p} g={g} />
          ))}
        </div>
      )}
      {p.store?.description && (
        <details className="small muted">
          <summary>About</summary>
          <p className="game-description">{p.store.description}</p>
        </details>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- your own copies

const useOwnCount = create<{ n: number; packages: string[] }>(() => ({ n: 0, packages: [] }));

/** Your own copies this Llamble doesn't know yet: tiles in the same grid, marked "Your copy".
 *  Open keeps the game's signed description here (never its files) and shows its page, like
 *  any game. Only you see them. */
function OwnGames({ find = "" }: { find?: string }) {
  const [items, setItems] = useState<OwnGame[]>([]);
  const known = useGames((s) => s.packages);
  useEffect(() => {
    loadOwnGames().then((r) => {
      setItems(r.items);
      useOwnCount.setState({ packages: r.items.map((g) => g.package).filter((x): x is string => !!x) });
    });
  }, []);
  const mine = items.filter((g) => !known.some((p) => p.own === g.slug || p.id === g.package));
  useEffect(() => useOwnCount.setState({ n: mine.length }), [mine.length]);
  const rest = mine.filter((g) => matches(find, g.title, g.tagline));
  return (
    <>
      {rest.map((g) => (
        <div key={g.slug} className="app-tile game-tile own-game">
          <button className="tile-art" onClick={() => playOwnSlug(g.slug, undefined, "page")} aria-label={`Open ${g.title}`}>
            {g.cover ? <img className="tile-cover" src={g.cover} alt="" /> : <Icon name="gamepad" size={44} />}
          </button>
          <div>
            <div className="bold">{g.title}</div>
            <div className="muted small">Your copy</div>
          </div>
          {g.tagline && <p className="small">{g.tagline}</p>}
          <div className="row gap wrap tile-actions">
            <button className="btn primary small" onClick={() => playOwnSlug(g.slug, undefined, "page")}>
              Open
            </button>
          </div>
        </div>
      ))}
    </>
  );
}

// ---------------------------------------------------------------- a game's hub

export function GameHubView({ scope }: { scope: string }) {
  const id = hubPackage(scope);
  const p = useGames((s) => s.packages.find((x) => x.id === id));
  const lobby = useGames((s) => (s.lobby?.package === id ? s.lobby : null));
  const browsing = useGames((s) => s.browsing);
  useEffect(() => {
    if (!p) loadGames();
  }, [id]);
  // a lobby you just made or joined (or left) shows itself
  useEffect(() => {
    useGames.setState({ browsing: false });
  }, [lobby?.id]);
  if (!p) return <div className="games-page muted">Loading…</div>;
  // in a lobby you can still look at the list ("Lobbies"); your lobby stays as it is
  if (lobby && !browsing)
    return (
      <div className="games-page in-lobby">
        <LobbySpace lobby={lobby} p={p} />
      </div>
    );
  return (
    <div className="games-page">
      <PickLobby p={p} current={lobby} />
    </div>
  );
}

const REACH_NAMES: Record<Reach, string> = { here: "this Llamble", sisters: "sister Llambles", network: "the network" };
const andList = (xs: string[]) => (xs.length <= 2 ? xs.join(" and ") : `${xs.slice(0, -1).join(", ")} and ${xs[xs.length - 1]}`);

/** Opening a game: pick a lobby, or start one. Open lobbies (this Llamble, sister Llambles,
 *  the network), your lobbies and invites, and the game's spaces in your servers. Nothing runs
 *  until someone presses Start. */
function PickLobby({ p, current }: { p: GamePackage; current?: Lobby | null }) {
  const id = p.id;
  const list = useGames((s) => s.lists[id] ?? NO_LOBBIES);
  const roomLobbies = useGames((s) => s.roomLobbies);
  const [places, setPlaces] = useState<Places | null>(null);
  const [tab, setTab] = useState<Reach>("here");
  const [game, setGame] = useState<string>("");
  const [filters, setFilters] = useState<Record<string, string>>({});
  const [mine, setMine] = useState(lobbyFilters());
  const [asking, setAsking] = useState<GameOption[] | null>(null);
  // the desktop app: is this game on this computer yet (Download / Update, no lobby needed)
  const device = useGames((s) => s.device?.[id]);
  const dl = useGames((s) => s.downloads?.[id]);
  const [sureRemove, setSureRemove] = useState(false);
  useEffect(() => {
    refreshDevice();
    setSureRemove(false);
  }, [id]);
  const setMineF = (f: Partial<typeof mine>) => (setLobbyFilters(f), setMine({ ...mine, ...f }));
  // the list didn't come (an older server, or no connection): say so instead of "Loading…" forever
  const [failed, setFailed] = useState<boolean | string>(false);
  const [showFilters, setShowFilters] = useState(false);
  const reload = () => loadPlaces(id).then((x) => (typeof x === "string" || !x ? setFailed(x || true) : (setPlaces(x), setFailed(false))));
  useEffect(() => {
    reload();
    const t = setInterval(reload, 15000);
    return () => clearInterval(t);
  }, [id, mine.adult]);
  // a lobby list or a call's lobbies changed: look again
  useEffect(() => {
    reload();
  }, [list, roomLobbies]);
  const g = game || p.games[0]?.id || "";
  const gi = p.games.find((x) => x.id === g);
  // a one-player game: "Play" opens it (no lobby to pick, nobody to wait for)
  const solo = soloGame(gi);
  // the game's options only as filters for the list
  const filterable = (gi?.options ?? []).filter((o) => o.type === "choice" || o.type === "bool");
  const open = places?.open[tab] ?? [];
  const shown = open.filter((l) => passesFilters(l, mine) && (l.game !== g || filterable.every((o) => !(o.key in filters) || JSON.stringify(l.options?.[o.key] ?? null) === filters[o.key])));
  const genres = [...new Set(p.games.flatMap((x) => x.genres ?? []))];
  const startNew = () => {
    // in a DM or party call: the lobby lives in the call (who comes along, its voice)
    if (myCall()) return startLobby(p.id, g, "games");
    const ask = (gi?.options ?? []).filter((o) => o.ask_each_time);
    if (ask.length) setAsking(ask);
    else newLobby(p.id, g);
  };
  // Quick match only joins: an open lobby here with a free seat, or a running match that lets
  // people join in. With none, the server says so (Host a lobby makes one).
  const quickMatch = () => call(p.id, { op: "quick_match", game: g });
  void device; // (re-renders when this computer's copy changes)
  const dstate = deviceState(p);
  const busy = !!dl && !dl.error;
  const needs = dstate === "none" || dstate === "old";
  const plat = nativeFor(p);
  const dlSize = plat ? p.sizes?.[plat] : undefined;
  const ready = canPlay(p) && !needs && !busy;
  const nFilters = (mine.maxRating !== "ao" ? 1 : 0) + (mine.genre ? 1 : 0) + (mine.mine ? 1 : 0) + (mine.notFull ? 1 : 0) + Object.keys(filters).length;
  return (
    <div className="pick-lobby">
      {current && (
        <div className="in-lobby-bar">
          <span className="grow">
            <b>You're in {current.host === current.you ? "your lobby" : `${current.members.find((m) => m.user === current.host)?.name ?? "someone"}'s lobby`}</b>
            <span className="muted"> · {gameName(p.id, current.game)}. Joining another lobby leaves this one.</span>
          </span>
          <button className="btn primary" onClick={() => useGames.setState({ browsing: false })}>
            Back to my lobby
          </button>
        </div>
      )}
      <div className="pick-top">
        {p.store?.cover ? <img className="pick-icon" src={p.store.cover} alt="" /> : <div className="pick-icon"><Icon name="gamepad" size={28} /></div>}
        <div className="grow">
          <h1>{p.store?.title || p.name}</h1>
          <div className="muted">
            {solo
              ? "Launch game puts you straight in. Host a lobby to invite people to chat and watch."
              : "Launch game puts you straight in. Host a lobby to pick who plays. Quick match joins one that's open."}
          </div>
        </div>
        {/* every game the same buttons in the same order (Bran, Dec 21); until the game is on
            this computer, Download (Update for a new version) takes Launch game's place */}
        <div className="row gap wrap pick-launch">
          {!solo && (
            <button className="btn secondary big" disabled={!ready} onClick={quickMatch} title={needs ? "Download the game first" : "Join an open lobby with a free seat, or a game already running that lets people join in"}>
              Quick match
            </button>
          )}
          <button
            className="btn secondary big"
            disabled={!ready}
            onClick={() => (p.own ? playOwnSlug(p.own, g, "host") : startNew())}
            title={needs ? "Download the game first" : solo ? "Make a lobby first: invite people to chat, talk and watch, then press Start" : "Make a lobby and pick who plays, then press Start"}
          >
            Host a lobby
          </button>
          {!solo && gi?.solo === "device" && !current && (
            <button className="btn secondary big" disabled={!ready} onClick={() => playSolo(p.id, g, true)} title={needs ? "Download the game first" : "Just you, on this device"}>
              Play solo
            </button>
          )}
          {needs || busy ? (
            <button className="btn primary big" disabled={busy || !canPlay(p)} onClick={() => downloadGame(p)} title="Get the game onto this computer from the Llamble Store. No lobby is made.">
              {busy ? "Downloading…" : dstate === "old" ? "Update" : "Download"}
              {!busy && dlSize ? <span className="btn-note"> · {sizeText(dlSize)}</span> : null}
            </button>
          ) : (
            <button className="btn primary big" disabled={!canPlay(p)} onClick={() => launchGame(p, g)} title="Straight into the game">
              Launch game
            </button>
          )}
        </div>
      </div>
      {busy && (
        <div className="game-download" role="progressbar" aria-valuemin={0} aria-valuemax={dl!.total || 1} aria-valuenow={dl!.done}>
          <div className="game-download-bar"><span style={{ width: `${dl!.total ? Math.min(100, Math.round((dl!.done / dl!.total) * 100)) : 0}%` }} /></div>
          <span className="muted small">
            {dl!.total ? `${Math.round((dl!.done / dl!.total) * 100)}% · ${sizeText(dl!.done) || "0 bytes"} of ${sizeText(dl!.total)}` : "Starting the download…"} · from the Llamble Store, checked file by file
          </span>
        </div>
      )}
      {dl?.error && (
        <div className="game-download failed">
          <span className="grow">The download didn't finish: {dl.error}</span>
          <button className="btn secondary" onClick={() => downloadGame(p)}>Try again</button>
        </div>
      )}
      <div className="pick-sub">
        {p.games.length > 1 && (
          <Seg value={g} onChange={setGame} options={p.games.map((x) => [x.id, x.name] as [string, string])} />
        )}
        <span className="grow" />
        {dstate === "ready" || (dstate === "old" && device) ? (
          sureRemove ? (
            <span className="row gap small">
              <span className="muted">Remove {sizeText(device?.size)} from this computer? Your license, achievements and saves stay.</span>
              <button className="link-btn small danger" onClick={() => uninstallGame(id).then(() => setSureRemove(false))}>Uninstall</button>
              <button className="link-btn small" onClick={() => setSureRemove(false)}>Cancel</button>
            </span>
          ) : (
            <span className="row gap small">
              <span className="muted">On this computer · {sizeText(device?.size)}</span>
              <button className="link-btn small" onClick={() => setSureRemove(true)}>Uninstall</button>
            </span>
          )
        ) : null}
        {!solo && !p.own && (
          <button className="link-btn small" onClick={() => openGame(p.id, g)} title="The game's own menu, without a lobby here">
            Open the game's own menu
          </button>
        )}
      </div>
      <div className="muted small">
        {seatText(p)}
        {!!p.seats.lends?.length && (
          <span className="game-lends">
            {" · "}Lent here:{" "}
            {p.seats.lends.map((l) => `${l.mine ? "you" : l.owner_name} (${l.unlimited ? "unlimited" : `${l.seats} seat${l.seats === 1 ? "" : "s"}`}${l.reserved ? `, ${l.reserved} reserved` : ""})`).join(", ")}
          </span>
        )}
      </div>
      <AddonsLine p={p} />
      <div className="pick-grid">
        <div className="lobby-box">
          <div className="pick-head">
            <span className="lobby-group-head grow">Open lobbies</span>
            {tab === "here" && (
              <button className={"btn link small" + (showFilters ? " on" : "")} onClick={() => setShowFilters(!showFilters)}>
                Filters{nFilters ? ` (${nFilters})` : ""}
              </button>
            )}
          </div>
          <Seg value={tab} onChange={setTab} options={[["here", "Here"], ["sisters", "Sister Llambles"], ["network", "Network"]]} />
          {tab === "here" && showFilters && (
            <>
              <LobbyFiltersBar f={mine} set={setMineF} genres={genres} />
              {filterable.length > 0 && (
                <div className="lobby-filters">
                  {filterable.map((o) => (
                    <label key={o.key}>
                      {o.label}
                      <select value={filters[o.key] ?? ""} onChange={(e) => setFilters((f) => { const n = { ...f }; if (e.target.value === "") delete n[o.key]; else n[o.key] = e.target.value; return n; })}>
                        <option value="">Any</option>
                        {(o.type === "bool" ? [{ label: "On", value: true }, { label: "Off", value: false }] : o.choices ?? []).map((c) => (
                          <option key={c.label} value={JSON.stringify(c.value ?? null)}>
                            {c.label}
                          </option>
                        ))}
                      </select>
                    </label>
                  ))}
                </div>
              )}
            </>
          )}
          {!places && !failed && <p className="muted">Loading…</p>}
          {!places && failed && (
            <p className="muted">
              Couldn't get the lobbies from this Llamble{failed === true ? "" : ` (${failed})`}.{" "}
              <button className="link-btn" onClick={reload}>
                Try again
              </button>
            </p>
          )}
          {places && shown.length === 0 && (
            <p className="muted">
              {tab === "here"
                ? `No open lobbies right now${open.length ? " that match your filters" : ""}. Start one and invite people, or open it.`
                : tab === "sisters"
                  ? "No sister Llambles are connected to this one yet."
                  : "This Llamble isn't on the network yet."}
            </p>
          )}
          {shown.map((l) => (
            <LobbyRow key={l.id} l={l} p={p} />
          ))}
        </div>
        <div className="lobby-box">
          <div className="lobby-group-head">Your lobbies and invites</div>
          {places && !places.mine.length && <p className="muted">None right now. A lobby you start or are invited to shows here.</p>}
          {(places?.mine ?? []).map((l) => (
            <div key={l.id} className="lobby-row my-lobby">
              <div className="grow">
                <div className="bold">{l.origin?.kind === "party" || l.origin?.kind === "dm" ? (l.origin_name ? `${l.origin_name}` : "Your party's lobby") : `${l.host_name}'s lobby`}</div>
                <div className="muted small">
                  {[
                    l.origin?.kind === "party" || l.origin?.kind === "dm" ? "the party's lobby" : l.invited ? `${l.host_name} invited you` : accessText(l.access, l.reach),
                    l.here?.length ? `${andList(l.here)} ${l.here.length === 1 ? "is" : "are"} here` : "nobody here",
                    l.summary ?? "",
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </div>
              </div>
              <button className="btn primary" onClick={() => joinLobby(p.id, l.id)}>
                Open
              </button>
            </div>
          ))}
        </div>
        <div className="lobby-box pick-spaces">
          <div className="lobby-group-head">Spaces in your servers (same place every time)</div>
          {places && !places.spaces.length && <p className="muted">No spaces for this yet. A lobby can be kept as a space with Keep it.</p>}
          <div className="pick-space-grid">
            {(places?.spaces ?? []).map((sp) => (
              <div key={sp.channel} className="lobby-row game-space-row">
                <div className="grow">
                  <div className="bold">
                    {sp.guild_name} › {sp.name}
                  </div>
                  <div className="muted small">
                    {[
                      sp.access === "private" ? "private space" : "public space",
                      sp.locked ? "locked by staff" : "",
                      sp.usually.length ? `usually ${andList(sp.usually)}` : "",
                      sp.here.length ? `${andList(sp.here)} ${sp.here.length === 1 ? "is" : "are"} here` : "nobody here",
                      sp.state === "playing" ? "playing" : "",
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </div>
                </div>
                <button className="btn secondary" disabled={sp.locked} onClick={() => enterSpace(p.id, sp.channel).then((r) => r.ok && openGameHub(p.id))}>
                  Go in
                </button>
              </div>
            ))}
          </div>
        </div>
      </div>
      {asking && gi && (
        <AskEachTime
          game={gi}
          options={asking}
          close={() => setAsking(null)}
          go={(opts) => {
            setAsking(null);
            newLobby(p.id, g, opts);
          }}
        />
      )}
    </div>
  );
}

/** The few options a game asks for every new lobby (ask_each_time); the rest keep their defaults. */
function AskEachTime({ game, options, close, go }: { game: GameInfo; options: GameOption[]; close: () => void; go: (o: Record<string, any>) => void }) {
  const [v, setV] = useState<Record<string, any>>(() => Object.fromEntries(options.map((o) => [o.key, o.default ?? o.choices?.[0]?.value ?? null])));
  return (
    <div className="modal-backdrop game-modal" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal ask-each-time">
        <h2>Host a {game.name} lobby</h2>
        {options.map((o) => (
          <OptionControl key={o.key} o={o} value={v[o.key]} set={(x) => setV({ ...v, [o.key]: x })} />
        ))}
        <div className="modal-foot">
          <button className="btn secondary" onClick={close}>
            Cancel
          </button>
          <button className="btn" onClick={() => go(v)}>
            Host a lobby
          </button>
        </div>
      </div>
    </div>
  );
}

/** Who can get into a lobby, in words. */
export function accessText(a?: LobbyAccess, reach?: Reach[], origin?: LobbyOrigin | null): string {
  if (a === "open") return reach?.length ? `Open: ${reach.map((r) => REACH_NAMES[r]).join(", ")}` : "Open";
  if (a === "party") return origin?.kind === "dm" ? "The people in this chat" : "The party's people, always";
  if (a === "space") return "The space's people";
  if (a === "call") return origin?.kind === "voice_room" ? "Only this voice room" : "Only people in this call";
  if (a === "server") return "Anyone in this server";
  return "Invited people";
}

/** A lobby in the hub's list: the game's status, how full, and whether you can join or watch. */
function LobbyRow({ l, p }: { l: LobbyListing; p: GamePackage }) {
  const max = l.slots_max ?? l.players + l.slots_free;
  const canJoin = l.can_join ?? (l.privacy === "open" && l.slots_free > 0 && l.state !== "playing");
  const canWatch = l.can_watch ?? l.settings.spectators !== false;
  return (
    <div className="lobby-row">
      <div className="grow">
        <div>
          {l.host_name}'s {gameName(p.id, l.game)}
          {l.rating && <span className="game-rating">{ratingName(l.rating)}</span>}
          {l.status?.line ? <span className="muted"> · {l.status.line}</span> : null}
        </div>
        <div className="muted small">
          {[
            `${l.players} of ${max} playing`,
            l.queue ? `${l.queue} next up` : "",
            l.tournament === "running" ? "tournament on" : "",
            STATE_NAMES[l.state] ?? l.state,
            originText(l.origin),
            l.access === "open" && l.reach?.length ? accessText(l.access, l.reach) : "",
            l.summary || spectatorText(l.settings, l.privacy, l.join, l.origin),
          ]
            .filter(Boolean)
            .join(" · ")}
        </div>
      </div>
      {canJoin && (
        <button className="btn" onClick={() => joinLobby(p.id, l.id)}>
          {l.slots_free > 0 && l.state !== "playing" ? "Join" : "Join the queue"}
        </button>
      )}
      {canWatch && (
        <button className="btn secondary" onClick={() => joinLobby(p.id, l.id, true)}>
          Watch
        </button>
      )}
      {!canJoin && !canWatch && l.can_ask && (
        <button className="btn secondary" onClick={() => askToJoin(p.id, l.id, l.host_name)} title="Its host gets Let in / No">
          Ask to join
        </button>
      )}
    </div>
  );
}

/** Your own filters for lobby lists (kept on this device). */
function LobbyFiltersBar({ f, set, genres }: { f: ReturnType<typeof lobbyFilters>; set: (f: Partial<ReturnType<typeof lobbyFilters>>) => void; genres: string[] }) {
  return (
    <div className="lobby-filters my-filters">
      <label>
        Ratings up to
        <select value={f.maxRating} onChange={(e) => set({ maxRating: e.target.value })}>
          {RATINGS.map(([k, v]) => (
            <option key={k} value={k}>
              {v}
            </option>
          ))}
        </select>
      </label>
      {genres.length > 0 && (
        <label>
          Type
          <select value={f.genre} onChange={(e) => set({ genre: e.target.value })}>
            <option value="">Any</option>
            {genres.map((x) => (
              <option key={x} value={x}>
                {x[0].toUpperCase() + x.slice(1)}
              </option>
            ))}
          </select>
        </label>
      )}
      <label className="check-row">
        <input type="checkbox" checked={f.mine} onChange={(e) => set({ mine: e.target.checked })} /> Only my servers and parties
      </label>
      <label className="check-row">
        <input type="checkbox" checked={f.notFull} onChange={(e) => set({ notFull: e.target.checked })} /> Not full
      </label>
      <label className="check-row" title="Adults only games are hidden unless you turn them on">
        <input type="checkbox" checked={f.adult} onChange={(e) => set({ adult: e.target.checked })} /> Show Adults only games
      </label>
    </div>
  );
}

/** The game's status: the short line and its fields (mode, map, round...). */
function StatusView({ st }: { st?: GameStatus }) {
  if (!st || (!st.line && !Object.keys(st.fields || {}).length)) return null;
  return (
    <div className="session-status">
      {st.line && <span>{st.line}</span>}
      {Object.entries(st.fields || {}).map(([k, v]) => (
        <span key={k} className="session-field">
          {k}: {v}
        </span>
      ))}
    </div>
  );
}

/**
 * Llamble's lobby page: a staging and viewing area, not a copy of the game's lobby. The
 * session (game, status, state), who's playing this round, who's waiting (next up or
 * watching), the watch area, chat, and the queue buttons. The game's own lobby sets its options.
 */
function LobbySpace({ lobby, p }: { lobby: Lobby; p: GamePackage }) {
  const users = useStore((s) => s.users);
  const chat = useGames((s) => s.chat);
  const seat = useGames((s) => s.seat);
  const frame = useGames((s) => s.frame);
  const [text, setText] = useState("");
  const sheet = useGames((s) => s.lobbySheet);
  const setSheet = (x: LobbySheet) => useGames.setState({ lobbySheet: x });
  const phone = useIsPhone();
  // a sheet belongs to the lobby it was opened in
  useEffect(() => () => useGames.setState({ lobbySheet: null }), [lobby.id]);
  const [tab, setTab] = useState<"lobby" | "people" | "chat" | "voice">("lobby");
  // with lobby voice turned off, that tab still has who can get in, who's here and Keep it
  const voiceOn = useFeature("lobby_voice");
  const me = lobby.members.find((m) => m.user === lobby.you);
  const host = lobby.host === lobby.you;
  const info = p.games.find((x) => x.id === lobby.game);
  const max = lobby.slots_max ?? info?.slots?.max ?? 2;
  const send = (msg: Record<string, any>) => call(p.id, msg);
  const playing = lobby.state === "playing";
  const t = lobby.tournament ?? null;
  const tOn = t?.state === "running";
  const humans = lobby.members.filter((m) => !m.bot || m.slot !== null);
  const waitingList = humans.filter((m) => m.slot === null).sort((a, b) => (a.queue ?? 999) - (b.queue ?? 999));
  // someone still downloading doesn't hold the host up: Start goes without them (they watch,
  // then take a free seat); everyone else still has to be ready
  const notReady = lobby.members.some((m) => m.slot !== null && !m.bot && !m.ready && !m.download && m.user !== lobby.host);
  // joined without the game on this computer: it downloads here, from the store (Bran, Dec 24)
  const dstate = deviceState(p);
  const myDl = useGames((s) => s.downloads?.[p.id]);
  const fetching = !!myDl && !myDl.error;
  useEffect(() => {
    if ((dstate === "none" || dstate === "old") && !myDl) downloadGame(p);
  }, [lobby.id, dstate]);
  const filled = lobby.members.filter((m) => m.slot !== null).length;
  const canStart = host && !playing && !tOn && filled >= (info?.slots?.min ?? 2) && !notReady;
  const inQueue = !!me?.queue;
  const nextMatch = t && t.next !== null ? t.matches[t.next] : null;
  const waitLabel = (m: (typeof lobby.members)[number]) => {
    if (tOn) {
      if (t!.out.includes(m.user)) return "knocked out · watching";
      if (nextMatch && (nextMatch.a === m.user || nextMatch.b === m.user)) return "next up";
      return t!.players.some((x) => x.user === m.user) ? "in the tournament" : "watching";
    }
    if (m.queue) return m.queue === 1 ? "next up" : `next up · #${m.queue}`;
    if (m.waiting) return "waiting for a seat";
    return "watching";
  };
  const inFrame = frame?.package === p.id;
  const solo = soloGame(info);
  const openIt = () => (inFrame ? showFrame(true) : openGame(p.id, lobby.game, lobby.id));
  // Llamble Play: voice only, no lobby chat
  const playOnly = usePlayFor(useStore((s) => s.me));
  const ownCall = useOwnCall(lobby);
  const show = (k: "lobby" | "people" | "chat" | "voice") => (k !== "chat" || !playOnly) && (!phone || tab === k);
  return (
    <div className={"lobby-space" + (phone ? " phone" : "") + (ownCall ? " own-call" : "")}>
      {seat && seat.state === "waiting" && <div className="lobby-note">All seats are in use. You're number {seat.position} in line.</div>}
      {seat && seat.state === "offered" && (
        <div className="lobby-note">
          A seat is open for you.{" "}
          <button className="btn small" onClick={() => send({ op: "ready", on: true })}>
            Take it
          </button>
        </div>
      )}
      {host && lobby.access === "invited" && !playing && humans.filter((m) => !m.bot).length === 1 && (
        <div className="new-lobby-note">
          <span className="grow">
            <b>Closed lobby: it's just you</b>
            <span className="muted">Only people you invite can get in. Invite someone, or open it so others can find it.</span>
          </span>
          <button className="btn secondary" onClick={() => setSheet("access")}>
            Open it
          </button>
          <button className="btn primary" onClick={() => useGames.setState({ inviting: true })}>
            Invite
          </button>
        </div>
      )}
      {phone && (
        <div className="lobby-tabs" role="tablist">
          {(
            [
              ["lobby", "Lobby"],
              ["people", `People · ${lobby.members.filter((m) => !m.bot).length}`],
              ["chat", "Chat"],
              ["voice", voiceOn ? "Voice" : "More"],
            ] as const
          ).filter(([k]) => k !== "chat" || !playOnly).map(([k, v]) => (
            <button key={k} role="tab" aria-selected={tab === k} className={"lobby-tab" + (tab === k ? " on" : "")} onClick={() => setTab(k)}>
              {v}
            </button>
          ))}
        </div>
      )}
      <div className="lobby-cols">
        {show("lobby") && (
          <div className="lobby-main">
            <button className="btn link small lobby-back" onClick={() => useGames.setState({ browsing: true })} title="See the open lobbies. You stay in this one.">
              ‹ All lobbies
            </button>
            <div className="session-card lobby-head">
              <div className="grow">
                <div className="bold">
                  {p.name} · {gameName(p.id, lobby.game)} <span className={"session-state " + lobby.state}>{STATE_NAMES[lobby.state] ?? lobby.state}</span>
                </div>
                <div className="lobby-summary muted small">
                  {[lobby.summary || spectatorText(lobby.settings, lobby.privacy, lobby.join, lobby.origin), lobby.rotation && lobby.rotation !== "hold" ? ROTATION_NAMES[lobby.rotation] : ""].filter(Boolean).join(" · ")}
                  {originText(lobby.origin) ? <span className="lobby-origin"> · {originText(lobby.origin)}</span> : null}
                </div>
                <StatusView st={lobby.status} />
                <SeriesLine lobby={lobby} host={host} send={send} />
              </div>
              {host && (
                <button className="btn secondary" onClick={() => setSheet("settings")}>
                  Settings
                </button>
              )}
            </div>
            {t && <Bracket t={t} />}
            {phone && !playing && !lobby.teams && (
              <div className="lobby-box lobby-seats-phone">
                <LobbySeats lobby={lobby} info={info} send={send} host={host} />
              </div>
            )}
            {!(phone && !playing && !lobby.teams) && (
            <div className="lobby-feed">
              {playing && (me?.spectator || me?.slot === null) ? (
                <WatchArea lobby={lobby} p={p} />
              ) : (
                <div className="lobby-feed-empty muted">
                  {playing ? "You're playing in this match." : lobby.state === "ended" ? "That match is over." : "The feed shows here once a match starts"}
                </div>
              )}
            </div>
            )}
            {/* a phone has no voice bar beside the page (the computer keeps its one hang up above your name) */}
            {phone && <LobbyVoiceBar lobby={lobby} pickRoom={() => setTab("voice")} />}
            {/* one green button, always first: the next step (Bran, Dec 21) */}
            <div className="lobby-actions">
              {playing ? (
                <button className="btn primary" onClick={openIt}>
                  {inFrame || (me?.slot !== null && me?.slot !== undefined) ? "Back to the game" : "Watch the game"}
                </button>
              ) : host && !tOn ? (
                <button className="btn primary" disabled={!canStart} onClick={() => send({ op: lobby.state === "ended" ? "rematch" : "start" })} title={notReady ? "Waiting for everyone to be ready" : ""}>
                  {lobby.state === "ended" ? "Play again" : "Start"}
                </button>
              ) : !host && me && me.slot !== null && !tOn ? (
                <button
                  className="btn primary"
                  disabled={fetching || dstate === "none" || dstate === "old"}
                  title={fetching ? "You can be ready once the game has downloaded" : ""}
                  onClick={() => send({ op: "ready", on: !me.ready })}
                >
                  {fetching ? `Downloading… ${myDl!.total ? Math.round((myDl!.done / myDl!.total) * 100) : 0}%` : me.ready ? "Not ready" : "Ready"}
                </button>
              ) : null}
              {!playing && inFrame && (
                <button className="btn secondary" onClick={openIt}>
                  Back to the game
                </button>
              )}
              {!playing && !inFrame && lobby.options_in === "game" && (
                <button className="btn secondary" onClick={openIt}>
                  Open the game's own menu
                </button>
              )}
              <button className="btn secondary" onClick={() => useGames.setState({ inviting: true })}>
                Invite
              </button>
              {!solo && me && me.slot === null && !inQueue && !tOn && (
                <button className="btn secondary" onClick={() => send({ op: "queue_join" })}>
                  Join the queue
                </button>
              )}
              {!solo && me && (inQueue || (me.slot !== null && !playing && !tOn)) && (
                <button className="btn secondary" onClick={() => send({ op: "queue_leave" })}>
                  Just watch
                </button>
              )}
              {host && playing && lobby.realtime && (
                <button className="btn secondary" onClick={() => send({ op: "stop" })} title="Ends the game for everyone">
                  Stop the game
                </button>
              )}
              <span className="grow" />
              <button className="btn secondary" onClick={() => leaveLobby()}>
                Leave
              </button>
            </div>
            <div className="muted small program-state" data-program={lobby.program ?? "not_running"}>
              {lobby.options_in === "game"
                ? "This game is set up in its own menu: Open the game's own menu."
                : solo
                  ? "Start opens the game. Anyone you invite can chat and watch here."
                  : "This page is the waiting and watching area."}{" "}
              {!solo && !playing && !inFrame && lobby.options_in !== "game" && (
                <button className="link-btn small" onClick={openIt}>
                  Open the game's own menu
                </button>
              )}{" "}
              Status: {programText(lobby)}
            </div>
            {(lobby as any).hosting?.by === "player" && (
              <div className="muted small lobby-hosted">
                Hosted by a player: {(lobby as any).hosting.host_name || "someone here"}'s PC runs this game. Casual stats count; it isn't a ranked match.
              </div>
            )}
            <LobbyAddons lobby={lobby} send={send} host={host} playing={playing} />
          </div>
        )}
        {(show("people") || show("chat")) && (
          <div className="lobby-right">
            {show("people") && (
              <div className="lobby-box lobby-people">
                {lobby.teams ? (
                  <TeamBoxes lobby={lobby} send={send} host={host} playing={playing} levels={info?.bots?.levels} />
                ) : (
                  <LobbySeats lobby={lobby} info={info} send={send} host={host} />
                )}
                <Standings lobby={lobby} />
                <div className="lobby-group">
                  <div className="lobby-group-head">Waiting · {waitingList.length}</div>
                  {waitingList.length === 0 && <div className="muted small">Nobody is waiting.</div>}
                  {waitingList.map((m) => (
                    <div key={m.user} className="lobby-wait">
                      <span className="grow">
                        {m.name}
                        {m.user === lobby.you ? " (you)" : ""}
                        {m.user === lobby.host ? " · host" : ""}
                        {m.away ? " · away" : ""}
                      </span>
                      <span className={"wait-tag" + (waitLabel(m).startsWith("next up") ? " next" : "")}>{waitLabel(m)}</span>
                      {host && m.user !== lobby.you && (
                        <button className="btn small secondary" onClick={() => send({ op: "kick", user: m.user })}>
                          Kick
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            )}
            {show("chat") && (
              <div className="lobby-box lobby-chat">
                <div className="lobby-group-head">Lobby chat</div>
                <div className="lobby-chat-lines">
                  {chat.length === 0 && <div className="muted small">{me?.spectator ? "Spectators chat with each other here." : "Chat with the lobby."}</div>}
                  {chat.map((c, i) => (
                    <div key={(c.at ?? 0) + ":" + i} className="lobby-chat-line">
                      <span className="bold">{users[c.from]?.display_name || c.name}</span>
                      {c.spectator ? <span className="muted small"> (watching)</span> : null}: {c.text}
                    </div>
                  ))}
                </div>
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
            )}
          </div>
        )}
        {phone && tab === "voice" && (
          <div className="lobby-box">
            <LobbySide lobby={lobby} p={p} />
          </div>
        )}
      </div>
      {sheet === "settings" && <SettingsSheet lobby={lobby} info={info} send={send} close={() => setSheet(null)} />}
      {sheet === "access" && <WhoCanJoinSheet lobby={lobby} close={() => setSheet(null)} />}
      {sheet === "keep" && <KeepSheet lobby={lobby} gameName={gameName(p.id, lobby.game)} close={() => setSheet(null)} />}
    </div>
  );
}

/** The seats: who plays, the open ones, and for the host "+ Computer" when the game has
 *  computer players (Bran Dec 20: Llamble's own lobby page had no way to add them, so Start
 *  with just you was a one-player game). On a phone this sits on the Lobby tab. */
/** " · ready", " · not ready", or " · downloading 46%" (the game coming onto their device). */
function readyText(m: LobbyMember): string {
  if (m.download) return ` · downloading ${m.download.total ? Math.round((m.download.done / m.download.total) * 100) : 0}%`;
  return m.ready ? " · ready" : " · not ready";
}

function LobbySeats({ lobby, info, send, host }: { lobby: Lobby; info?: GameInfo; send: (m: Record<string, any>) => void; host: boolean }) {
  // Llamble Play: block or report any player right from their seat
  const playOnly = usePlayFor(useStore((s) => s.me));
  const max = lobby.slots_max ?? info?.slots?.max ?? 2;
  const names = info?.slots?.names ?? [];
  const playing = lobby.state === "playing";
  const locked = playing || lobby.tournament?.state === "running";
  const bots = info?.bots?.fill ? info.bots : null;
  const levels = bots?.levels?.length ? bots.levels : [1];
  const levelName = (lv: number) => bots?.level_names?.[lv - 1] ?? `Level ${lv}`;
  // a new computer player starts in the middle (Medium of Easy / Medium / Hard)
  const midLevel = levels[Math.floor((levels.length - 1) / 2)];
  const playingCount = lobby.members.filter((m) => m.slot !== null).length;
  const openSeats = Array.from({ length: max }, (_, i) => i).filter((i) => !lobby.members.some((m) => m.slot === i)).length;
  const firstOpen = Array.from({ length: max }, (_, i) => i).find((i) => !lobby.members.some((m) => m.slot === i)) ?? max;
  return (
    <div className="lobby-group">
      <div className="lobby-group-head">
        Playing · {playingCount} of {max}
      </div>
      <div className="lobby-slots">
        {Array.from({ length: max }, (_, i) => {
          const m = lobby.members.find((x) => x.slot === i);
          // open seats past the first one fold into one line, so twelve seats aren't twelve rows
          if (!m && i > firstOpen) return null;
          return (
            <div key={i} className={"lobby-slot" + (m ? "" : " open") + (m?.bot ? " bot" : "")} data-slot={i}>
              {names[i] && <span className="slot-name">{names[i]}</span>}
              {m ? (
                <span className="grow">
                  {m.bot ? "Computer" : m.name}
                  {m.user === lobby.you ? " (you)" : ""}
                  {m.user === lobby.host ? " · host" : ""}
                  {!m.bot && !playing && m.user !== lobby.host ? readyText(m) : ""}
                  {m.away ? " · away" : ""}
                </span>
              ) : (
                <span className="grow muted">{openSeats > 1 && !names[i] ? `${openSeats} open seats` : "Open"}</span>
              )}
              {m?.bot && host && !locked && levels.length > 1 ? (
                <select className="bot-level" aria-label="How good" value={m.level ?? midLevel} onChange={(e) => send({ op: "add_bot", slot: i, level: Number(e.target.value) })}>
                  {levels.map((lv) => (
                    <option key={lv} value={lv}>
                      {levelName(lv)}
                    </option>
                  ))}
                </select>
              ) : m?.bot ? (
                <span className="muted small">{levelName(m.level ?? midLevel)}</span>
              ) : null}
              {!m && host && !locked && bots && (
                <button className="btn small add-bot" onClick={() => send({ op: "add_bot", slot: i, level: midLevel })}>
                  + Computer
                </button>
              )}
              {m && host && m.user !== lobby.you && !locked && (
                <button className="btn small secondary" onClick={() => send({ op: "kick", user: m.user })}>
                  {m.bot ? "Remove" : "Kick"}
                </button>
              )}
              {m && !host && m.away && !m.bot && m.user !== lobby.you && (
                <button className="btn small secondary" onClick={() => send({ op: "vote_kick", user: m.user })}>
                  Vote kick
                </button>
              )}
              {m && playOnly && !m.bot && m.user !== lobby.you && <SafetyLinks userId={m.user} name={m.name} />}
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** Lobby voice on the lobby page itself, like a voice room's own page: Join voice when you're
 *  not on it; Mute, Silent and Hang up when you are. Phones only: there the bar above your name
 *  is behind the menu, and Bran (Dec 20) found no way to join or leave voice on the lobby page. */
function LobbyVoiceBar({ lobby, pickRoom }: { lobby: Lobby; pickRoom: () => void }) {
  const gv = useGameVoice();
  const v = useVoice();
  const me = lobby.members.find((m) => m.user === lobby.you);
  const voiceOn = useFeature("lobby_voice");
  const callName = useOwnCall(lobby);
  if (!me || !voiceOn) return null;
  if (callName) {
    // your call is already the voice here: its controls, not a second "Join voice"
    const moved = !!gv.route?.moved && gv.route.lobby === lobby.id;
    const where = moved ? lobby.channels?.find((c) => c.id === me.channel)?.name ?? lobbyChannelName(lobby) : callName;
    return (
      <div className="lobby-voice-bar in">
        <button className="grow lobby-voice-where" onClick={pickRoom} title="Switch channels">
          <div className="voice-label connected">On voice</div>
          <div className="voice-room-name ellipsis">{where} ›</div>
        </button>
        <button className={"call-btn" + (v.muted ? " off" : "")} onClick={toggleMute} title={v.muted ? "Mic off: tap to talk" : "Mute your mic"} aria-label={v.muted ? "Unmute" : "Mute"}>
          <Icon name={v.muted ? "micOff" : "mic"} size={22} />
        </button>
        <button className="call-btn" onClick={() => import("../calls").then((c) => c.hangUp())} title="Hang up the call" aria-label="Hang up">
          <Icon name="phone-off" size={22} />
        </button>
      </div>
    );
  }
  const wanted = gv.wanted === lobby.id;
  const on = wanted && !!gv.joined && gv.route?.lobby === lobby.id;
  const room = lobby.channels?.find((c) => c.id === me.channel)?.name ?? "Lobby";
  // a voice room's voice and lobby voice are one at a time; joining here leaves the room
  const inRoom = v.status !== "idle" && !wanted;
  if (!wanted) {
    return (
      <div className="lobby-voice-bar">
        <button className="btn green big join-voice" onClick={() => setGameVoiceWanted(lobby.id)}>
          <Icon name="headset" size={20} /> Join voice
        </button>
        {(lobby.channels?.length ?? 0) > 0 && (
          <button className="btn secondary pick-room" onClick={pickRoom}>
            Other rooms ›
          </button>
        )}
        {inRoom && <span className="muted small">Leaves the voice room you're in</span>}
      </div>
    );
  }
  return (
    <div className="lobby-voice-bar in">
      {/* which room you're in, like a voice room's page says its name; tap it to switch rooms */}
      <button className="grow lobby-voice-where" onClick={pickRoom} title="Switch rooms">
        <div className={"voice-label " + (on ? "connected" : "connecting")}>{on ? "On voice" : gv.error ? "Not connected" : "Connecting…"}</div>
        <div className="voice-room-name ellipsis">{room} ›</div>
      </button>
      <button className={"call-btn" + (v.muted ? " off" : "")} onClick={toggleMute} title={v.muted ? "Mic off: tap to talk" : "Mute your mic"} aria-label={v.muted ? "Unmute" : "Mute"}>
        <Icon name={v.muted ? "micOff" : "mic"} size={22} />
      </button>
      <button className={"call-btn" + (v.deafened ? " off" : "")} onClick={toggleDeafen} title={v.deafened ? "You hear nobody and nobody hears you" : "Mic off and hear nobody"} aria-label="Silent">
        <Icon name={v.deafened ? "headsetOff" : "headset"} size={22} />
      </button>
      <button className="call-btn hang" onClick={() => setGameVoiceWanted(null)} title="Hang up (you stay in the lobby)" aria-label="Hang up">
        <Icon name="phoneOff" size={22} />
      </button>
    </div>
  );
}

/** The lobby's side column (the left column on a computer, the Voice tab on a phone): whose
 *  lobby it is, who can get in, its voice channels, who's here now, and Keep it. */
/** Whose lobby it is, in a few words (the hub's side row). */
export function lobbyTitle(lobby: Lobby): string {
  const k = lobby.origin?.kind ?? "games";
  if (k === "space" || k === "party" || k === "dm" || k === "voice_room") return lobby.origin?.name || (k === "dm" ? "Your DM's lobby" : "This lobby");
  return lobby.host === lobby.you ? "Your lobby" : `${lobby.members.find((m) => m.user === lobby.host)?.name ?? "Someone"}'s lobby`;
}

export function LobbySide({ lobby, p }: { lobby: Lobby; p: GamePackage }) {
  const users = useStore((s) => s.users);
  const host = lobby.host === lobby.you;
  const send = (msg: Record<string, any>) => call(p.id, msg);
  const setSheet = (x: LobbySheet) => useGames.setState({ lobbySheet: x });
  const k = lobby.origin?.kind ?? "games";
  const here = lobby.members.filter((m) => !m.bot);
  const voiceOn = useFeature("lobby_voice");
  return (
    <div className="lobby-side">
      <LobbyAccessBox lobby={lobby} host={host} send={send} open={(x) => setSheet(x)} />
      {voiceOn && <LobbyVoiceChannels lobby={lobby} />}
      {voiceOn && <GameVoice lobby={lobby} />}
      <div className="lobby-group">
        <div className="lobby-group-head">Here now · {here.length}</div>
        {here.map((m) => (
          <div key={m.user} className="lobby-here">
            <Avatar user={users[m.user]} size={24} />
            <span className="ellipsis">{m.name}</span>
          </div>
        ))}
      </div>
      {host && k !== "space" && (
        <button className="btn link small keep-link" onClick={() => setSheet("keep")} title="A place with the same link every time">
          Keep this lobby…
        </button>
      )}
    </div>
  );
}

/** Who can get into the lobby, in words (a voice room's lobby keeps its rule's words). */
function whoText(l: Lobby): string {
  const k = l.origin?.kind;
  if (k === "games" || k === "space" || !k) return accessText(l.access, l.reach, l.origin) + (k === "space" && l.origin?.name ? ` (${l.origin.name})` : "");
  return joinText(l.join ?? "invite", l.origin);
}

/** The game's program, never called a server: Running, Not running, or Hosted by someone. */
function programText(l: Lobby): string {
  if (l.program === "hosted") return `Hosted by ${l.hosting?.host_name || "a player"}`;
  if (l.program === "running") return "Running";
  // a match is on its way but the game's program isn't up yet
  if (l.state === "playing" || l.state === "starting") return "Starting…";
  return "Not running";
}

/** A series (rounds Llamble counts): where it is, the wins so far, and the host's End the series. */
function SeriesLine({ lobby, host, send }: { lobby: Lobby; host: boolean; send: (m: Record<string, any>) => void }) {
  const sr = lobby.series;
  if (!sr) return null;
  const who = (slot: string) => {
    const i = Number(slot);
    const team = lobby.teams?.find((t) => t.index === i);
    return team?.name ?? lobby.members.find((m) => m.slot === i)?.name ?? `Slot ${i + 1}`;
  };
  const wins = Object.entries(sr.wins || {}).map(([k, n]) => `${who(k)} ${n}`);
  const head = sr.ends === "rounds" ? `Round ${sr.round} of ${sr.rounds}` : sr.ends === "first_to" ? `Round ${sr.round} · first to ${sr.target} wins` : `Round ${sr.round} · until the host ends it`;
  return (
    <div className="lobby-series small">
      <span className="grow">
        {head}
        {wins.length ? ` · ${wins.join(", ")}` : ""}
      </span>
      {host && sr.ends === "host" && lobby.state === "playing" && (
        <button className="btn small secondary" onClick={() => send({ op: "end_series" })} title="After the round being played">
          End the series
        </button>
      )}
    </div>
  );
}

/** Who can get in: the rule, the host's Change (Who can join sheet) or a voice room lobby's
 *  join rule, and Keep it… (a place with the same link every time). */
function LobbyAccessBox({ lobby, host, send, open }: { lobby: Lobby; host: boolean; send: (m: Record<string, any>) => void; open: (s: "access" | "keep") => void }) {
  const k = lobby.origin?.kind ?? "games";
  // a voice room's lobby: its own rule (the room, the server, invited). A DM's or party's lobby
  // is its people's, always; a space's follows the space.
  const ownRule = k === "voice_room" && (lobby.join_options?.length ?? 0) > 1;
  return (
    <div className="lobby-access">
      <span className="lobby-group-head">Who can get in</span>
      <span className="grow">{whoText(lobby)}</span>
      {host && k === "games" && (
        <button className="btn small secondary" onClick={() => open("access")}>
          Change
        </button>
      )}
      {host && ownRule && (
        <select className="lobby-join" value={lobby.join} onChange={(e) => send({ op: "set_join", join: e.target.value })}>
          {lobby.join_options!.map((j) => (
            <option key={j} value={j}>
              {joinText(j, lobby.origin)}
            </option>
          ))}
        </select>
      )}
    </div>
  );
}

/** One game option with its short definition (the settings sheet, and options asked each time). */
function OptionControl({ o, value, set }: { o: GameOption; value: any; set: (v: any) => void }) {
  const same = (a: any, b: any) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
  let control: React.ReactNode;
  if (o.type === "bool") control = <Toggle on={!!value} onChange={(v: boolean) => set(v)} />;
  else if (o.type === "choice" && (o.choices?.length ?? 0) <= 4)
    control = (
      <div className="lb-seg">
        {(o.choices ?? []).map((c) => (
          <button key={c.label} type="button" className={same(c.value, value) ? "on" : ""} onClick={() => set(c.value)}>
            {c.label}
          </button>
        ))}
      </div>
    );
  else if (o.type === "choice")
    control = (
      <select value={JSON.stringify(value ?? null)} onChange={(e) => set(JSON.parse(e.target.value))}>
        {(o.choices ?? []).map((c) => (
          <option key={c.label} value={JSON.stringify(c.value ?? null)}>
            {c.label}
          </option>
        ))}
      </select>
    );
  else if (o.type === "number" || o.type === "int" || o.type === "integer")
    control = <input type="number" value={value ?? ""} min={o.min} max={o.max} onChange={(e) => e.target.value !== "" && set(Number(e.target.value))} />;
  else control = <input value={value ?? ""} maxLength={100} onChange={(e) => set(e.target.value)} />;
  return (
    <div className="setting-row" data-key={o.key}>
      <div className="grow">
        <div className="bold">{o.label}</div>
        {o.help && <div className="muted small">{o.help}</div>}
      </div>
      {control}
    </div>
  );
}

/** The host's settings sheet: a preset at the top, the game's groups (each with a line about
 *  it), then the lobby's own (spectators, voice, after each game, tournaments). At most five options up front
 *  in a group; the rest under More settings. Options that only matter after another choice
 *  show once it's made. */
function SettingsSheet({ lobby, info, send, close }: { lobby: Lobby; info?: GameInfo; send: (m: Record<string, any>) => void; close: () => void }) {
  const inGame = lobby.options_in === "game";
  const opts = inGame ? [] : (info?.options ?? []);
  const groups = [...(info?.option_groups ?? [])];
  if (opts.some((o) => !o.group || !groups.some((g) => g.id === o.group))) groups.push({ id: "", label: "The game" });
  const sections: [string, string][] = [...groups.filter((g) => opts.some((o) => (o.group ?? "") === g.id || (!g.id && !groups.some((x) => x.id && x.id === o.group)))).map((g) => [g.id || "_game", g.label] as [string, string]), ["_llamble", "Lobby"]];
  const [tab, setTab] = useState<string>(sections[0][0]);
  const [more, setMore] = useState(false);
  const presets = inGame ? [] : (info?.presets ?? []);
  const preset = presets.find((p) => p.id === lobby.preset);
  const shownIf = (o: GameOption) => !o.shown_if || Object.entries(o.shown_if).every(([k, v]) => (Array.isArray(v) ? v.some((x) => JSON.stringify(x) === JSON.stringify(lobby.options[k])) : JSON.stringify(v) === JSON.stringify(lobby.options[k])));
  const inTab = opts.filter((o) => (tab === "_game" ? !o.group || !groups.some((g) => g.id && g.id === o.group) : o.group === tab) && shownIf(o));
  const up = inTab.filter((o) => !o.advanced).slice(0, 5);
  const rest = inTab.filter((o) => !up.includes(o));
  const group = groups.find((g) => (g.id || "_game") === tab);
  const changed = preset
    ? opts.filter((o) => o.key in preset.values || o.default !== undefined).filter((o) => JSON.stringify(lobby.options[o.key] ?? null) !== JSON.stringify((o.key in preset.values ? preset.values[o.key] : o.default) ?? null)).map((o) => o.label)
    : [];
  const set = (key: string, value: any) => send({ op: "set_option", key, value });
  return (
    <div className="modal-backdrop game-modal" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal settings-sheet">
        <h2>Lobby settings</h2>
        {lobby.state === "playing" && <p className="muted small">A game is being played: changes count from the next one.</p>}
        {presets.length > 0 && (
          <div className="sheet-preset">
            <div className="lobby-group-head">Preset</div>
            <Seg value={lobby.preset ?? ""} options={presets.map((p) => [p.id, p.label] as [string, string])} onChange={(v) => send({ op: "set_preset", preset: v })} />
            {preset?.help && <div className="muted small">{preset.help}</div>}
          </div>
        )}
        {inGame && <p className="muted small">This game's own settings are set in the game's lobby (Open the game). The lobby's are here.</p>}
        {sections.length > 1 && <Seg value={tab} options={sections} onChange={(v) => (setTab(v), setMore(false))} />}
        {tab === "_llamble" ? (
          <HostSettings lobby={lobby} info={info} send={send} noJoin />
        ) : (
          <div className="sheet-group">
            {group?.help && <p className="muted small">{group.help}</p>}
            {up.map((o) => (
              <OptionControl key={o.key} o={o} value={lobby.options[o.key]} set={(v) => set(o.key, v)} />
            ))}
            {rest.length > 0 && (
              <button className="btn link small" onClick={() => setMore(!more)}>
                {more ? "Fewer settings" : `More settings (${rest.length})`}
              </button>
            )}
            {more && rest.map((o) => <OptionControl key={o.key} o={o} value={lobby.options[o.key]} set={(v) => set(o.key, v)} />)}
          </div>
        )}
        <div className="modal-foot">
          {preset && <span className="muted small grow">Changed from {preset.label}: {changed.length ? changed.join(", ") : "nothing"}</span>}
          <button className="btn" onClick={close}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}

/** Who can get into your own lobby: invited people (they stay until they leave), or open, shown
 *  in Open lobbies for this Llamble, sister Llambles or the network (as the admin allows). With
 *  people and parties to invite. */
function WhoCanJoinSheet({ lobby, close }: { lobby: Lobby; close: () => void }) {
  const friends = useStore((s) => s.friends);
  const users = useStore((s) => s.users);
  const me = useStore((s) => s.me?.id);
  // (the whole map, then filtered here: a selector that makes a new list every time it's asked
  // never settles, and the app stops with "Maximum update depth exceeded")
  const channels = useStore((s) => s.channels);
  const parties = useMemo(() => Object.values(channels).filter((c) => c.kind === "party"), [channels]);
  const [access, setAccess] = useState<"invited" | "open">(lobby.access === "open" ? "open" : "invited");
  const [reach, setReach] = useState<Reach[]>(lobby.reach?.length ? lobby.reach : ["here"]);
  const [allowed, setAllowed] = useState<Reach[]>(["here"]);
  const [people, setPeople] = useState<Record<string, boolean>>({});
  const [picked, setPicked] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    loadPlaces(lobby.package).then((x) => x && typeof x !== "string" && setAllowed(x.reach_allowed));
  }, [lobby.package]);
  const list = Object.values(friends).filter((f) => f.state === "friend" && !lobby.members.some((m) => m.user === f.user.id));
  const invited = (lobby.invited ?? []).map((u) => users[u]?.display_name || users[u]?.username || lobby.members.find((m) => m.user === u)?.name || "someone");
  const save = async () => {
    setBusy(true);
    try {
      const r = await call(lobby.package, { op: "set_access", access, ...(access === "open" ? { reach } : {}) });
      if (!r.ok) return;
      const ids = new Set(Object.keys(people).filter((k) => people[k]));
      for (const c of parties.filter((c) => picked[c.id])) for (const u of c.recipients ?? []) if (u.id !== me) ids.add(u.id);
      if (ids.size) {
        await api("/api/games/invite", { body: { lobby: lobby.id, users: [...ids] } });
        toast("Invited");
      }
      close();
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="modal-backdrop game-modal" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal who-can-join">
        <h2>Who can join</h2>
        <p className="muted small">Who can get into this {gameName(lobby.package, lobby.game)} lobby?</p>
        <label className="check-row">
          <input type="radio" name="lobby-access" checked={access === "invited"} onChange={() => setAccess("invited")} />
          <span>
            <b>Invited people</b>
            <div className="muted small">Only people and parties you invite. They stay until they leave.</div>
          </span>
        </label>
        <label className="check-row">
          <input type="radio" name="lobby-access" checked={access === "open"} onChange={() => setAccess("open")} />
          <span>
            <b>Open</b>
            <div className="muted small">Shows in Open lobbies for:</div>
          </span>
        </label>
        {access === "open" && (
          <div className="reach-pick">
            {(["here", "sisters", "network"] as Reach[]).map((r) => (
              <label key={r} className="check-row" title={allowed.includes(r) ? "" : "Not allowed on this Llamble"}>
                <input
                  type="checkbox"
                  disabled={!allowed.includes(r)}
                  checked={reach.includes(r)}
                  onChange={(e) => setReach(e.target.checked ? [...reach, r] : reach.filter((x) => x !== r))}
                />{" "}
                {REACH_NAMES[r]}
              </label>
            ))}
          </div>
        )}
        <div className="lobby-group-head">People</div>
        <div className="invite-pick">
          {list.length === 0 && <div className="muted small">Everyone you know is already here.</div>}
          {list.map((f) => (
            <label key={f.user.id} className="perm-row">
              <span className="grow">{f.user.display_name || f.user.username}</span>
              <input type="checkbox" checked={!!people[f.user.id]} onChange={(e) => setPeople({ ...people, [f.user.id]: e.target.checked })} />
            </label>
          ))}
        </div>
        {parties.length > 0 && (
          <>
            <div className="lobby-group-head">Parties</div>
            <div className="invite-pick">
              {parties.map((c) => (
                <label key={c.id} className="perm-row">
                  <span className="grow">
                    {c.name} <span className="muted small">(everyone in it)</span>
                  </span>
                  <input type="checkbox" checked={!!picked[c.id]} onChange={(e) => setPicked({ ...picked, [c.id]: e.target.checked })} />
                </label>
              ))}
            </div>
          </>
        )}
        {invited.length > 0 && <div className="muted small">Invited: {invited.join(", ")}</div>}
        <div className="modal-foot">
          <button className="btn secondary" onClick={close}>
            Cancel
          </button>
          <button className="btn" disabled={busy || (access === "open" && !reach.length)} onClick={save}>
            Save
          </button>
        </div>
      </div>
    </div>
  );
}

/** Keep the lobby: as a space in a server (its people and chat move in), or as a new server
 *  (everyone in the lobby becomes a member; the lobby is its first space). It starts like the
 *  lobby was: invited people make a private space or an invite-only server, an open lobby a
 *  public space or an open server. The game still only runs while people are playing. */
function KeepSheet({ lobby, gameName: gname, close }: { lobby: Lobby; gameName: string; close: () => void }) {
  const guilds = useStore((s) => s.guilds);
  const mine = Object.values(guilds).filter((g) => can(g.id, P.MANAGE_CHANNELS));
  const open = lobby.access === "open";
  const [as, setAs] = useState<"space" | "server">(mine.length ? "space" : "server");
  const [guild, setGuild] = useState(mine[0]?.id ?? "");
  const [access, setAccess] = useState<"private" | "public">(open ? "public" : "private");
  const [name, setName] = useState(gname);
  const [busy, setBusy] = useState(false);
  const gName = guilds[guild]?.name ?? "the server";
  const keep = async () => {
    setBusy(true);
    const r = await call(lobby.package, { op: "keep", as, name, ...(as === "space" ? { guild, access } : {}) });
    setBusy(false);
    if (r.ok) close();
  };
  return (
    <div className="modal-backdrop game-modal" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal keep-sheet">
        <h2>Keep this lobby</h2>
        <p className="muted small">A kept lobby is a place to meet with the same link every time. The game still only runs while people are playing.</p>
        <label>
          Name
          <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} />
        </label>
        <label className="check-row">
          <input type="radio" name="keep-as" checked={as === "space"} disabled={!mine.length} onChange={() => setAs("space")} />
          <span>
            <b>As a space in a server</b>
            <div className="muted small">{mine.length ? "Its people and chat move into the space." : "You can't add spaces in any of your servers."}</div>
          </span>
        </label>
        {as === "space" && (
          <div className="keep-space">
            <label>
              Server
              <select value={guild} onChange={(e) => setGuild(e.target.value)}>
                {mine.map((g) => (
                  <option key={g.id} value={g.id}>
                    {g.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="check-row">
              <input type="radio" name="keep-access" checked={access === "private"} onChange={() => setAccess("private")} />
              <span>
                <b>Private space</b>
                {!open && <span className="muted small"> · picked, since your lobby is invited people</span>}
                <div className="muted small">the people in this lobby, plus anyone you choose</div>
              </span>
            </label>
            <label className="check-row">
              <input type="radio" name="keep-access" checked={access === "public"} onChange={() => setAccess("public")} />
              <span>
                <b>Public space</b>
                {open && <span className="muted small"> · picked, since your lobby is open</span>}
                <div className="muted small">everyone in {gName} (anyone, if the server is open)</div>
              </span>
            </label>
          </div>
        )}
        <label className="check-row">
          <input type="radio" name="keep-as" checked={as === "server"} onChange={() => setAs("server")} />
          <span>
            <b>As a new server</b>
            <div className="muted small">Everyone in the lobby becomes a member, and the lobby is its first space.</div>
          </span>
        </label>
        {as === "server" && (
          <p className="muted small">
            Starts like your lobby: {open ? "an open server with a public space (your lobby is open)" : "an invite-only server with a public space (your lobby is invited people)"}. Change either later in the server's settings.
          </p>
        )}
        <div className="modal-foot">
          <button className="btn secondary" onClick={close}>
            Cancel
          </button>
          <button className="btn" disabled={busy || !name.trim() || (as === "space" && !guild)} onClick={keep}>
            Keep it
          </button>
        </div>
      </div>
    </div>
  );
}

/** The lobby's voice, as a list of rooms like a server's voice rooms: Lobby, then the extra
 *  channels people make (+). Tap a room to talk there; tapping another one moves you. The room
 *  you're in has the green headset. Hanging up is the phone button above your name, as
 *  everywhere else (you stay in the lobby with its chat). */
function LobbyVoiceChannels({ lobby }: { lobby: Lobby }) {
  const gv = useGameVoice();
  const [making, setMaking] = useState(false);
  const [newName, setNewName] = useState("");
  const [priv, setPriv] = useState(false);
  const me = lobby.members.find((m) => m.user === lobby.you);
  const chans: LobbyChannel[] = lobby.channels ?? [];
  const playing = lobby.state === "playing";
  const seated = playing && !!me && me.slot !== null && !me.spectator;
  const inLobbyVoice = gv.wanted === lobby.id;
  const mine = chans.find((c) => c.id === me?.channel);
  const team = seated && lobby.voice?.in_game === "team" && lobby.settings.team_voice !== false;
  const send = (m: Record<string, any>) => call(lobby.package, m);
  // on the lobby's DM or party call: the call is a channel here too
  const callName = useOwnCall(lobby);
  const moved = !!callName && !!gv.route?.moved && gv.route.lobby === lobby.id;
  const others = !!callName && (moved || !!me?.stay_call);
  const nameOf = (u: string) => lobby.members.find((m) => m.user === u)?.name ?? "someone";
  /** talk in this room: the lobby's (null) or an extra channel; from no voice at all it joins */
  const go = async (id: string | null) => {
    if ((me?.channel ?? null) !== id) {
      const r = await send({ op: "voice_channel_join", id });
      if (!r.ok) return;
    }
    if (callName) {
      if (me?.stay_call) await send({ op: "voice_back", on: false });
    } else if (!inLobbyVoice) setGameVoiceWanted(lobby.id);
  };
  const backToCall = async () => {
    if (me?.channel) await send({ op: "voice_channel_join", id: null });
    await send({ op: "voice_back", on: true });
  };
  const row = (key: string, name: React.ReactNode, here: boolean, onGo: (() => void) | null, extra?: React.ReactNode, attrs?: Record<string, string>) => (
    <div key={key} className={"voice-chan" + (here ? " here" : "") + (onGo && !here ? " can" : "")} {...attrs}>
      <button className="voice-chan-main" disabled={here || !onGo} onClick={() => onGo?.()} title={here ? "You're talking here" : onGo ? "Talk here" : ""}>
        <Icon name="speaker" size={16} />
        <span className="grow ellipsis">{name}</span>
        {here ? (
          <span className="voice-chan-you" title="You're talking here">
            <Icon name="headset" size={15} />
          </span>
        ) : onGo ? (
          <span className="voice-chan-join">Join</span>
        ) : null}
      </button>
      {extra}
    </div>
  );
  return (
    <div className="lobby-voices">
      <div className="lobby-group-head voice-head">
        <span className="grow">Voice</span>
        {!seated && !making && (
          <button className="icon-btn small" title="New voice channel" aria-label="New voice channel" onClick={() => setMaking(true)}>
            <Icon name="plus" size={15} />
          </button>
        )}
      </div>
      {callName && row("call", <>🔒 {callName}</>, !moved, moved ? backToCall : null, undefined, { "data-channel": "call" })}
      {callName
        ? others && row("lobby", team ? "Team voice" : lobbyChannelName(lobby), moved && !mine, () => go(null), undefined, { "data-channel": "lobby" })
        : team
          ? row("team", "Team voice", inLobbyVoice, inLobbyVoice ? null : () => setGameVoiceWanted(lobby.id))
          : row("lobby", lobbyChannelName(lobby), inLobbyVoice && !mine, seated && inLobbyVoice ? null : () => go(null), undefined, { "data-channel": "lobby" })}
      {chans.map((c) => {
        const here = (inLobbyVoice || moved) && c.id === me?.channel && !team;
        return row(
          c.id,
          <>
            {c.private ? "🔒 " : ""}
            {c.name}
          </>,
          here,
          c.may_join && !seated ? () => go(c.id) : null,
          <>
            {c.in.length > 0 && <div className="voice-chan-in muted small">{c.in.map(nameOf).join(", ")}</div>}
            {here && (c.by === lobby.you || c.private) && (
              <div className="voice-chan-opts">
                {c.by === lobby.you && (
                  <label className="check-row small">
                    <input type="checkbox" checked={c.private} onChange={(e) => send({ op: "voice_channel_private", id: c.id, on: e.target.checked })} /> Private
                  </label>
                )}
                {c.id === me?.channel && c.private && (
                  <select
                    className="voice-chan-invite"
                    value=""
                    onChange={(e) => e.target.value && send({ op: "voice_channel_invite", id: c.id, users: [e.target.value] }).then((r) => r.ok && toast("Invited"))}
                  >
                    <option value="">Invite…</option>
                    {lobby.members
                      .filter((m) => !m.bot && m.user !== lobby.you && !c.in.includes(m.user))
                      .map((m) => (
                        <option key={m.user} value={m.user}>
                          {m.name}
                        </option>
                      ))}
                  </select>
                )}
              </div>
            )}
          </>,
          { "data-channel": c.id },
        );
      })}
      {making && !seated && (
        <form
          className="voice-chan new"
          onSubmit={async (e) => {
            e.preventDefault();
            const r = await send({ op: "voice_channel_new", name: newName, private: priv });
            if (!r.ok) return;
            setMaking(false);
            setNewName("");
            setPriv(false);
            if (!inLobbyVoice) setGameVoiceWanted(lobby.id);
          }}
        >
          <input autoFocus value={newName} onChange={(e) => setNewName(e.target.value)} placeholder={`${me?.name ?? "My"}'s channel`} maxLength={40} />
          <label className="check-row small">
            <input type="checkbox" checked={priv} onChange={(e) => setPriv(e.target.checked)} /> Private
          </label>
          <button className="btn small">Make it</button>
          <button type="button" className="btn small secondary" onClick={() => setMaking(false)}>
            Cancel
          </button>
        </form>
      )}
    </div>
  );
}

/** A game space in a server: the same place every time. Coming in is like joining a voice room:
 *  you're in its lobby (made when the first person comes in). */
export function GameSpaceView({ channel }: { channel: Channel }) {
  const pkgId = channel.app_id ?? "";
  const p = useGames((s) => s.packages.find((x) => x.id === pkgId));
  const lobby = useGames((s) => (s.lobby && s.lobby.origin?.kind === "space" && s.lobby.origin.channel === channel.id ? s.lobby : null));
  const other = useGames((s) => (s.lobby && !(s.lobby.origin?.kind === "space" && s.lobby.origin.channel === channel.id) ? s.lobby : null));
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  // in a match somewhere else: going in would resign it, so it waits for Go in
  const seatedElsewhere = !!other && other.state === "playing" && other.members.some((m) => m.user === other.you && m.slot !== null && !m.spectator);
  const go = async () => {
    setBusy(true);
    const r = await enterSpace(pkgId, channel.id);
    setBusy(false);
    setErr(r.ok ? "" : r.message || "You can't come in here");
  };
  useEffect(() => {
    if (!p) loadGames();
  }, [pkgId]);
  useEffect(() => {
    if (p && !lobby && !seatedElsewhere && !channel.locked) go();
  }, [p?.id, channel.id]);
  if (!p) return <div className="games-page muted">{pkgId ? "Loading…" : "This space's game isn't here."}</div>;
  return (
    <div className="games-page game-space">
      <h1>
        🎮 {channel.name} <span className="muted small">{p.name}</span>
      </h1>
      {lobby ? (
        <LobbySpace lobby={lobby} p={p} />
      ) : (
        <div className="lobby-note">
          <span className="grow">
            {channel.locked
              ? "Staff locked this space for now."
              : err || (seatedElsewhere ? `You're playing in another lobby. Going in here leaves that game.` : busy ? "Coming in…" : "The same place every time. Nothing runs until someone presses Start.")}
          </span>
          {!channel.locked && (
            <button className="btn" disabled={busy} onClick={go}>
              Go in
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/** Team boxes (games with teams): each team's roles, who has them, and empty ones anyone can
 *  take. The host drags people between boxes, puts the computer in a role it can play, and can
 *  balance the teams; the host (or a team's captain when names are custom) names a team. */
function TeamBoxes({ lobby, send, host, playing, levels }: { lobby: Lobby; send: (m: Record<string, any>) => void; host: boolean; playing: boolean; levels?: number[] }) {
  const [drag, setDrag] = useState<string | null>(null);
  const [naming, setNaming] = useState<number | null>(null);
  const [name, setName] = useState("");
  const roles = lobby.roles ?? [];
  const at = (slot: number): LobbyMember | undefined => lobby.members.find((x) => x.slot === slot && !x.spectator);
  const locked = playing || lobby.tournament?.state === "running";
  return (
    <div className="lobby-group">
      <div className="lobby-group-head">
        Teams
        {host && !locked && (
          <button className="link-btn small" style={{ marginLeft: 10 }} onClick={() => send({ op: "balance_teams" })}>
            Balance teams
          </button>
        )}
      </div>
      <div className="team-boxes">
        {(lobby.teams ?? []).map((t) => {
          const mayName = host || (lobby.team_names === "custom" && t.captain === lobby.you);
          return (
            <div key={t.index} className="team-box" data-team={t.index}>
              <div className="team-name">
                {naming === t.index ? (
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      send({ op: "set_team_name", team: t.index, name });
                      setNaming(null);
                    }}
                  >
                    <input autoFocus value={name} maxLength={24} onChange={(e) => setName(e.target.value)} onBlur={() => setNaming(null)} />
                  </form>
                ) : (
                  <>
                    <span className="grow">{t.name}</span>
                    {mayName && !locked && (
                      <button className="link-btn small" onClick={() => (setNaming(t.index), setName(t.name))}>
                        Rename
                      </button>
                    )}
                  </>
                )}
              </div>
              {t.slots.map((slot, ri) => {
                const r = roles[ri];
                const m = at(slot);
                return (
                  <div
                    key={slot}
                    className={"team-role" + (drag ? " droppable" : "")}
                    data-role={r?.id}
                    onDragOver={(e) => host && drag && e.preventDefault()}
                    onDrop={(e) => {
                      e.preventDefault();
                      if (host && drag) send({ op: "move_member", user: drag, team: t.index, role: r?.id });
                      setDrag(null);
                    }}
                  >
                    <span className="slot-name" title={r?.help || ""}>
                      {r?.name ?? `Place ${ri + 1}`}
                      {r?.required ? " *" : ""}
                    </span>
                    {m ? (
                      <span className="grow team-member" draggable={host && !locked} onDragStart={() => setDrag(m.user)} onDragEnd={() => setDrag(null)}>
                        {m.name}
                        {m.user === lobby.you ? " (you)" : ""}
                        {m.user === lobby.host ? " · host" : ""}
                        {!m.bot && !playing && m.user !== lobby.host ? readyText(m) : ""}
                        {m.away ? " · away" : ""}
                      </span>
                    ) : (
                      <span className="grow muted">Open</span>
                    )}
                    {!m && !locked && (
                      <button className="btn small" onClick={() => send({ op: "pick_team", team: t.index, role: r?.id })}>
                        Take
                      </button>
                    )}
                    {!m && host && !locked && r?.bot && (
                      <button className="btn small secondary" onClick={() => send({ op: "add_bot", team: t.index, role: r.id, level: levels?.[0] ?? 1 })}>
                        Computer
                      </button>
                    )}
                    {m && host && m.user !== lobby.you && !locked && (
                      <button className="btn small secondary" onClick={() => send({ op: "kick", user: m.user })}>
                        {m.bot ? "Remove" : "Kick"}
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          );
        })}
      </div>
      {host && !locked && <div className="muted small">Drag someone to another place to move them.</div>}
    </div>
  );
}

/** The game server's standings for this game (real-time games), live. */
function Standings({ lobby }: { lobby: Lobby }) {
  const st = useGames((s) => s.standings);
  if (!st || !st.rows.length || lobby.state === "open") return null;
  const cols = Array.from(new Set(st.rows.flatMap((r) => Object.keys(r)))).slice(0, 8);
  const teamName = (i: any) => lobby.teams?.find((t) => t.index === i)?.name ?? `Team ${Number(i) + 1}`;
  const cell = (k: string, v: any) => {
    if (v === null || v === undefined) return "";
    if (k === "team") return teamName(v);
    if (k.endsWith("_ms") && typeof v === "number") {
      const s = v / 1000;
      return `${Math.floor(s / 60)}:${(s % 60).toFixed(2).padStart(5, "0")}`;
    }
    return String(v);
  };
  return (
    <div className="lobby-group">
      <div className="lobby-group-head">Standings</div>
      <table className="standings">
        <thead>
          <tr>
            {cols.map((c) => (
              <th key={c}>{c.replace(/_ms$/, "").replace(/_/g, " ")}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {st.rows.map((r, i) => (
            <tr key={i}>
              {cols.map((c) => (
                <td key={c}>{cell(c, r[c])}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const DEAD_VOICE_NAMES: Record<string, string> = {
  with_spectators: "Join the spectators",
  team_dead: "Their own room, and listen to their team",
  silent: "Only listen to their team",
  spectators_in_lobby: "A room of their own (spectators in the lobby)",
};

/** A game voice room's name for people. */
function roomName(label: string, team: number | null | undefined, teamNames: (t: number) => string): string {
  if (label === "team") return team != null ? teamNames(team) : "Team";
  if (label === "dead") return team != null ? `Out (${teamNames(team)})` : "Out";
  if (label === "spectators") return "Spectators";
  if (label === "main") return "Call";
  if (label === "extra") return "Voice channel";
  return "Lobby";
}

/** This lobby started from a DM or party call and you're on that call: its name, or null. */
function useOwnCall(lobby: Lobby): string | null {
  const callId = useVoice((s) => s.channelId);
  const kind = lobby.origin?.kind;
  const ch = useStore((s) => (callId ? s.channels[callId] : undefined));
  const me = useStore((s) => s.me?.id);
  if (!callId || callId !== lobby.origin?.channel || (kind !== "dm" && kind !== "party")) return null;
  if (kind === "party") return ch?.name ? `${ch.name} call` : "Party call";
  const other = ch?.recipients?.find((r) => r.id !== me)?.display_name;
  return other ? `Call with ${other}` : "Your call";
}

/** What the lobby's main voice channel is right now. */
function lobbyChannelName(lobby: Lobby): string {
  if (lobby.state !== "playing") return "Lobby: everyone here";
  const me = lobby.members.find((m) => m.user === lobby.you);
  return me && (me.spectator || me.slot === null) && lobby.voice?.spectators !== "with_players" ? "Spectators only" : "Everyone in the game";
}

/** Lobby voice: the lobby's own voice room ("Join lobby voice"); with team voice, where your
 *  voice goes during a game, and which room everyone is in. */
function GameVoice({ lobby }: { lobby: Lobby }) {
  const gv = useGameVoice();
  const callId = useVoice((s) => s.channelId);
  const r = gv.route && gv.route.lobby === lobby.id ? gv.route : null;
  const inCall = !!r?.call && callId === r.call;
  const names = (ids: string[]) => ids.map((u) => lobby.members.find((m) => m.user === u)?.name ?? "someone").join(", ");
  const teamName = (t: number) => lobby.teams?.find((x) => x.index === t)?.name ?? `Team ${t + 1}`;
  const mine = gv.joinedRooms.length ? gv.joinedRooms : r?.rooms ?? [];
  const where = mine.map((g) => roomName(g.room, r?.team, teamName) + (g.talk ? "" : " (listening)")).join(" · ");
  const people = gv.people && gv.people.lobby === lobby.id && lobby.state === "playing" ? gv.people.people : null;
  const teamVoice = lobby.voice?.in_game === "team";
  const me = lobby.members.find((m) => m.user === lobby.you);
  const isWatcher = !!me && (me.spectator || me.slot === null);
  // no voice for this lobby on this server (no voice server, or not yet routed)
  if (!r && !gv.error) return null;
  // in the call server-side, but this device isn't in it (nothing to show or press here)
  if (!inCall && !r?.game_room && !gv.error && !people) return null;
  // lobby voice itself is the Voice list above (tap a room) and the phone button above your
  // name; this box is for a call that could move here, team voice, and who is where in a match
  const otherCall = !inCall && !!r?.game_room && !!callId && gv.wanted !== lobby.id;
  const out = !inCall && !!r?.game_room && gv.joined && r.state === "dead";
  const listenPick = isWatcher && lobby.settings.spectators_hear === "teams" && (lobby.teams?.length ?? 0) > 0 && (!(lobby.competitive || lobby.rotation === "tournament") || lobby.listeners?.includes(lobby.you));
  if (!inCall && !otherCall && !out && !listenPick && !people) return null;
  return (
    <div className={"game-voice" + (inCall || otherCall ? " lobby-note" : " plain")}>
      {inCall && r?.room === "main" && (
        <>
          <span className="grow">
            {r?.split
              ? "Your call stays your voice during the game (the teams aren't split here)."
              : teamVoice
                ? "Your call is this lobby's voice. Team voice splits the lobby's own voice; your call stays as it is."
                : "Your call is this lobby's voice."}
          </span>
          {lobby.origin?.kind === "voice_room" && (
            <button className="btn small" onClick={() => call(lobby.package, { op: "move_call" })} title="You move now; everyone else in the call is asked first">
              Move this call to the lobby
            </button>
          )}
        </>
      )}
      {inCall && r?.moved && !r?.split && (
        <>
          <span className="grow">
            <span className="voice-badge">Lobby voice</span> {gv.joined ? `${where}${r.hear?.length ? ": " + names(r.hear) : ""}` : "Moving you to the lobby's voice..."}
          </span>
          <button className="btn small" onClick={() => call(lobby.package, { op: "voice_back", on: true })}>
            Back to {lobby.origin?.name ?? "the call"}
          </button>
        </>
      )}
      {inCall && r?.split && r.room !== "main" && (
        <span className="grow">
          <span className="voice-badge">Team voice</span> {gv.joined ? `${where}. You hear ${r.hear?.length ? names(r.hear) : "nobody yet"}.` : "Joining your team's voice..."}
          {r.state === "dead" && <span className="muted small"> You're out until the next round.</span>}
        </span>
      )}
      {otherCall && (
        <>
          <span className="grow">You're in another call.</span>
          <button
            className="btn small"
            title="You move now; everyone else in your call is asked first"
            onClick={async () => {
              const res = await call(lobby.package, { op: "move_call" });
              if (!res.ok) return;
              await leaveVoice();
              setGameVoiceWanted(lobby.id);
            }}
          >
            Move this call to the lobby
          </button>
        </>
      )}
      {out && <span className="muted small">You're out until the next round.</span>}
      {isWatcher && lobby.settings.spectators_hear === "teams" && (lobby.teams?.length ?? 0) > 0 && (!(lobby.competitive || lobby.rotation === "tournament") || lobby.listeners?.includes(lobby.you)) && (
        <label className="listen-team">
          Listen to
          <select value={me?.listen_team ?? ""} onChange={(e) => call(lobby.package, { op: "listen_team", team: e.target.value === "" ? null : Number(e.target.value) })}>
            <option value="">Nobody (spectators only)</option>
            {lobby.teams!.map((t) => (
              <option key={t.index} value={t.index}>
                {t.name} (listen only)
              </option>
            ))}
          </select>
        </label>
      )}
      {people && (
        <div className="voice-rooms small">
          {lobby.members
            // only people in voice right now (someone who joined a voice room drops off)
            .filter((m) => !m.bot && people[m.user] && people[m.user].in !== false)
            .map((m) => {
              const p = people[m.user];
              const rooms = p.rooms.length ? p.rooms.map((g) => roomName(g.room, p.team, teamName) + (g.talk ? "" : " (listening)")).join(" + ") : "Call";
              return (
                <span key={m.user} className="voice-room-who" data-user={m.user}>
                  {m.name}: {rooms}
                  {p.alone ? " (on their own)" : ""}
                </span>
              );
            })}
        </div>
      )}
    </div>
  );
}

/** The host's lobby settings: privacy, rotation or a tournament, and how spectators watch. */
function HostSettings({ lobby, info, send, noJoin }: { lobby: Lobby; info?: GameInfo; send: (m: Record<string, any>) => void; noJoin?: boolean }) {
  const [format, setFormat] = useState("single");
  const [seeding, setSeeding] = useState("join");
  const [bestOf, setBestOf] = useState(1);
  const t = lobby.tournament;
  const rotations = info?.rotations ?? ["hold"];
  const gameModes = info?.spectate_modes ?? ["feed", "follow"];
  const modes = modesOf(lobby.settings);
  const setMode = (m: string, on: boolean) => {
    const next = gameModes.filter((x) => (x === m ? on : modes.includes(x)));
    if (next.length) send({ op: "set_setting", key: "spectate_modes", value: next });
    else toast("Leave at least one way to watch", "error");
  };
  return (
    <div className="lobby-settings">
      {noJoin ? null : lobby.join_options?.length ? (
        <label>
          Who can join
          <select className="lobby-join" value={lobby.join} onChange={(e) => send({ op: "set_join", join: e.target.value })}>
            {lobby.join_options.map((j) => (
              <option key={j} value={j}>
                {joinText(j, lobby.origin)}
              </option>
            ))}
          </select>
        </label>
      ) : (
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
      )}
      {rotations.length > 1 && t?.state !== "running" && (
        <label>
          After each game
          <select value={lobby.rotation ?? "hold"} onChange={(e) => send({ op: "set_rotation", rotation: e.target.value })}>
            {rotations.map((r) => (
              <option key={r} value={r}>
                {ROTATION_NAMES[r] ?? r}
              </option>
            ))}
          </select>
        </label>
      )}
      {lobby.rotation === "tournament" && t?.state !== "running" && (
        <div className="tournament-setup">
          <select value={format} onChange={(e) => setFormat(e.target.value)}>
            <option value="single">Single elimination</option>
            <option value="round_robin">Round robin</option>
          </select>
          <select value={seeding} onChange={(e) => setSeeding(e.target.value)}>
            <option value="join">Seeded by join order</option>
            <option value="random">Random seeding</option>
          </select>
          <select value={bestOf} onChange={(e) => setBestOf(Number(e.target.value))}>
            {[1, 3, 5, 7].map((n) => (
              <option key={n} value={n}>
                {n === 1 ? "One game a match" : `Best of ${n}`}
              </option>
            ))}
          </select>
          <button className="btn small" onClick={async () => {
            const r = await call(lobby.package, { op: "tournament_create", format, seeding, best_of: bestOf });
            if (r.ok) call(lobby.package, { op: "tournament_start" });
          }}>
            Start the tournament
          </button>
        </div>
      )}
      {t?.state === "running" && (
        <button className="btn small secondary" onClick={() => send({ op: "tournament_cancel" })}>
          End the tournament
        </button>
      )}
      <TRow on={lobby.settings.spectators !== false} onChange={(on) => send({ op: "set_setting", key: "spectators", value: on })} label="Spectators" />
      {lobby.settings.spectators !== false && (
        <>
          {gameModes.map((m) => (
            <TRow key={m} on={modes.includes(m)} onChange={(on) => setMode(m, on)} label={"Watch: " + (MODE_NAMES[m] ?? m)} />
          ))}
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
          <label>
            Spectators hear
            <select className="spectators-hear" value={lobby.settings.spectators_hear ?? "spectators"} onChange={(e) => send({ op: "set_setting", key: "spectators_hear", value: e.target.value })}>
              <option value="spectators">Only each other</option>
              <option value="lobby">The lobby voice</option>
              {lobby.voice?.in_game === "team" && <option value="teams">The teams (listen only)</option>}
            </select>
          </label>
          {lobby.settings.spectators_hear === "teams" && (lobby.competitive || lobby.rotation === "tournament") && (
            <div className="listeners">
              <div className="muted small">A competitive game: only the spectators you pick may listen to a team (casters, people recording).</div>
              {lobby.members
                .filter((m) => !m.bot && (m.spectator || m.slot === null))
                .map((m) => (
                  <TRow key={m.user} on={!!lobby.listeners?.includes(m.user)} onChange={(on) => send({ op: "set_listener", user: m.user, on })} label={`${m.name} may listen`} />
                ))}
            </div>
          )}
        </>
      )}
      {lobby.voice?.in_game === "team" && lobby.rotation !== "tournament" && (
        <TRow on={lobby.settings.team_voice !== false} onChange={(on) => send({ op: "set_setting", key: "team_voice", value: on })} label="Team voice: during a game each team in the lobby voice hears only itself" />
      )}
      {lobby.voice?.in_game === "team" && lobby.settings.team_voice !== false && lobby.rotation !== "tournament" && (
        <TRow
          on={!!lobby.settings.team_voice_required}
          onChange={(on) => send({ op: "set_setting", key: "team_voice_required", value: on })}
          label="Team voice required: people in a call move to their team's voice too (they're told before joining)"
        />
      )}
      {lobby.voice?.in_game === "team" && lobby.rotation === "tournament" && <div className="muted small">Tournaments always use team voice: players move to their team's voice during each match.</div>}
      {lobby.voice?.in_game === "team" && lobby.settings.team_voice !== false && (lobby.voice.dead_options?.length ?? 0) > 1 && (
        <label>
          Players who are out
          <select className="dead-voice" value={lobby.settings.dead_voice ?? lobby.voice.dead} onChange={(e) => send({ op: "set_setting", key: "dead_voice", value: e.target.value })}>
            {lobby.voice.dead_options!.map((d) => (
              <option key={d} value={d}>
                {DEAD_VOICE_NAMES[d] ?? d}
              </option>
            ))}
          </select>
        </label>
      )}
    </div>
  );
}

/** The tournament, the same in every game: rounds, who's playing now, who's next. */
function Bracket({ t }: { t: Tournament }) {
  const name = (u: string | null, n: string | null) => (u ? n || "Someone" : "—");
  const rounds = Array.from({ length: t.rounds }, (_, r) => t.matches.filter((m) => m.round === r));
  const now = t.current !== null ? t.matches[t.current] : null;
  const next = t.next !== null ? t.matches[t.next] : null;
  const champ = t.players.find((p) => p.user === t.champion)?.name;
  return (
    <div className="bracket">
      <div className="bold">
        {t.format === "round_robin" ? "Round robin" : "Single elimination"}
        {t.best_of > 1 ? ` · best of ${t.best_of}` : ""} · {t.state === "setup" ? "getting ready" : t.state === "done" ? "finished" : "on"}
      </div>
      {champ && <div className="bracket-champ">Winner: {champ}</div>}
      {now && t.state === "running" && (
        <div className="small">
          Now: {name(now.a, now.a_name)} vs {name(now.b, now.b_name)}
          {next ? ` · Next: ${name(next.a, next.a_name)} vs ${name(next.b, next.b_name)}` : ""}
        </div>
      )}
      <div className="bracket-rounds">
        {rounds.map((ms, r) => (
          <div key={r} className="bracket-round">
            <div className="muted small">Round {r + 1}</div>
            {ms.map((m) => (
              <div key={m.id} className={"bracket-match " + m.state}>
                {m.state === "bye" ? (
                  <span>{name(m.a ?? m.b, m.a_name ?? m.b_name)} · bye</span>
                ) : (
                  <>
                    <span className={m.winner && m.winner === m.a ? "bold" : ""}>{name(m.a, m.a_name)}</span>
                    {" "}
                    {m.state === "waiting" && !m.a && !m.b ? "" : `${m.wins_a}–${m.wins_b}`}{" "}
                    <span className={m.winner && m.winner === m.b ? "bold" : ""}>{name(m.b, m.b_name)}</span>
                  </>
                )}
              </div>
            ))}
          </div>
        ))}
      </div>
      {t.standings && (
        <div className="small">
          {t.standings.map((s, i) => (
            <div key={s.user}>
              {i + 1}. {s.name} · {s.points} pts ({s.won}–{s.lost}
              {s.drawn ? `–${s.drawn}` : ""})
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/** Watching from the lobby page: the game live, and how you're watching it (what the host allows). */
function WatchArea({ lobby, p }: { lobby: Lobby; p: GamePackage }) {
  const frame = useGames((s) => s.frame);
  const [of, setOf] = useState<string>("public");
  const info = p.games.find((x) => x.id === lobby.game);
  const names = info?.slots?.names ?? [];
  const modes = modesOf(lobby.settings);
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
          {modes.includes("feed") && <option value="public">The table</option>}
          {modes.includes("follow") &&
            players.map((m) => (
              <option key={m.user} value={String(m.slot)}>
                {m.name} ({names[m.slot!] ?? `slot ${m.slot! + 1}`})
              </option>
            ))}
          {modes.includes("free") && <option value="all">Whole game (free look)</option>}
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

/** A stat value the way the game describes it: time (seconds) as m:ss, percent, or a number with
 *  its unit ("12 wins"). */
export function fmtStat(v: number, def?: { format?: string; unit?: string; name?: string } | null): string {
  if (v == null || !isFinite(v)) return "–";
  const f = def?.format;
  if (f === "time") {
    const t = Math.max(0, Math.round(v));
    const h = Math.floor(t / 3600);
    const m = Math.floor((t % 3600) / 60);
    const sec = String(t % 60).padStart(2, "0");
    return h ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
  }
  const n = Number.isInteger(v) ? v.toLocaleString() : Number(v).toLocaleString(undefined, { maximumFractionDigits: 1 });
  if (f === "percent") return `${n}%`;
  return def?.unit ? `${n} ${def.unit}` : n;
}

function Moved({ m }: { m: number | "new" | null | undefined }) {
  if (m === "new") return <span className="lb-moved new" title="New on the board this week">NEW</span>;
  if (typeof m !== "number" || m === 0) return <span className="lb-moved same" title="Same place as a week ago">–</span>;
  return (
    <span className={"lb-moved " + (m > 0 ? "up" : "down")} title={`${m > 0 ? "Up" : "Down"} ${Math.abs(m)} since last week`}>
      {m > 0 ? "▲" : "▼"}
      {Math.abs(m)}
    </span>
  );
}

function Seg<T extends string>({ value, options, onChange }: { value: T; options: [T, string][]; onChange: (v: T) => void }) {
  return (
    <div className="lb-seg">
      {options.map(([k, label]) => (
        <button key={k} className={k === value ? "on" : ""} onClick={() => onChange(k)}>
          {label}
        </button>
      ))}
    </div>
  );
}

/** A game's leaderboards (this Llamble) and your achievements, on its card in Home → Play. */
function GameStats({ p, g }: { p: GamePackage; g: GameInfo }) {
  const [tab, setTab] = useState<"board" | "ach">("board");
  const [stat, setStat] = useState<string>("");
  const [mode, setMode] = useState<string>("");
  const [period, setPeriod] = useState<"all" | "month" | "week">("all");
  const [scope, setScope] = useState<"everyone" | "friends">("everyone");
  const [board, setBoard] = useState<any>(null);
  const [ach, setAch] = useState<any[] | null>(null);
  const base = `/api/games/stats/${encodeURIComponent(p.id)}`;
  useEffect(() => {
    const q = new URLSearchParams({ game: g.id, period, scope, ...(stat ? { stat } : {}), ...(mode ? { mode } : {}) });
    api(`${base}/leaderboard?${q}`).then(setBoard).catch(() => setBoard({ rows: [], stats: [], modes: [] }));
  }, [p.id, g.id, stat, mode, period, scope]);
  useEffect(() => {
    api(`${base}/achievements/@me`).then((r) => setAch(r.achievements.filter((a: any) => a.game === g.id))).catch(() => setAch([]));
  }, [p.id, g.id]);
  const def = board?.stat_def ?? board?.stats?.find((s: any) => s.id === board?.stat);
  const rows: any[] = board?.rows ?? [];
  const podium = rows.filter((r) => r.rank <= 3).slice(0, 3);
  const rest = rows.filter((r) => !podium.includes(r));
  const me = board?.me && !rows.some((r) => r.me) ? board.me : null;
  const got = ach?.filter((a) => a.unlocked).length ?? 0;
  const hasAch = (g.achievements ?? 0) > 0 || (ach?.length ?? 0) > 0;
  const Row = ({ r }: { r: any }) => (
    <div className={"lb-row" + (r.me ? " me" : "")}>
      <span className="lb-rank">{r.rank}</span>
      <Avatar user={{ id: r.user, username: r.name, display_name: r.name, avatar_file_id: r.avatar } as any} size={32} />
      <span className="grow lb-name">
        {r.me ? "You" : r.name}
        {r.level ? <span className="lb-level">Lv {r.level}</span> : null}
      </span>
      {period === "all" && <Moved m={r.moved} />}
      <span className="lb-value">{fmtStat(r.value, def)}</span>
    </div>
  );
  return (
    <div className="game-stats">
      <div className="watch-tabs">
        <button className={"watch-tab" + (tab === "board" ? " on" : "")} onClick={() => setTab("board")}>
          Leaderboards
        </button>
        {hasAch && (
          <button className={"watch-tab" + (tab === "ach" ? " on" : "")} onClick={() => setTab("ach")}>
            Achievements {ach ? `${got}/${ach.length}` : ""}
          </button>
        )}
      </div>
      {tab === "board" && board && (
        <div className="lb">
          <div className="lb-chips">
            {(board.stats ?? []).map((s: any) => (
              <button key={s.id} className={"lb-chip" + (s.id === board.stat ? " on" : "")} onClick={() => setStat(s.id)}>
                {s.name || s.id}
              </button>
            ))}
          </div>
          {board.modes?.length > 0 && (
            <div className="lb-chips small">
              <button className={"lb-chip" + (mode === "" ? " on" : "")} onClick={() => setMode("")}>
                Every mode
              </button>
              {board.modes.map((m: string) => (
                <button key={m} className={"lb-chip" + (mode === m ? " on" : "")} onClick={() => setMode(m)}>
                  {m}
                </button>
              ))}
            </div>
          )}
          <div className="lb-filters">
            <Seg value={scope} onChange={setScope} options={[["everyone", "Everyone"], ["friends", "Friends"]]} />
            <Seg value={period} onChange={setPeriod} options={[["all", "All time"], ["month", "This month"], ["week", "This week"]]} />
          </div>
          {rows.length === 0 && (
            <div className="lb-empty">
              <Icon name="trophy" size={28} />
              <p className="muted small">{scope === "friends" ? "None of your friends here have played yet." : period === "all" ? `Nobody here has played ${g.name} yet.` : "No games in this stretch yet."}</p>
            </div>
          )}
          {podium.length > 0 && (
            <div className="lb-podium">
              {[podium[1], podium[0], podium[2]].map((r, i) =>
                r ? (
                  <div key={r.user} className={`lb-step place-${r.rank}` + (r.me ? " me" : "")}>
                    <div className="lb-medal">{r.rank}</div>
                    <Avatar user={{ id: r.user, username: r.name, display_name: r.name, avatar_file_id: r.avatar } as any} size={r.rank === 1 ? 64 : 52} />
                    <div className="lb-step-name">{r.me ? "You" : r.name}</div>
                    <div className="lb-step-value">{fmtStat(r.value, def)}</div>
                    {period === "all" && <Moved m={r.moved} />}
                    <div className="lb-block" />
                  </div>
                ) : (
                  <div key={"empty" + i} className="lb-step empty" />
                ),
              )}
            </div>
          )}
          {rest.map((r) => (
            <Row key={r.user} r={r} />
          ))}
          {me && (
            <>
              <div className="lb-gap">⋯</div>
              <Row r={me} />
            </>
          )}
          {board.players > 0 && (
            <p className="muted small lb-foot">
              {board.players} {board.players === 1 ? "player" : "players"} {scope === "friends" ? "among you and your friends" : "on this Llamble"}
              {period === "all" ? " · arrows show the change since last week" : ""}
            </p>
          )}
        </div>
      )}
      {tab === "ach" && ach && (
        <div className="ach">
          <div className="ach-summary">
            <span>
              <b>{got}</b> of {ach.length} unlocked
            </span>
            <div className="ach-bar">
              <div style={{ width: `${ach.length ? (got / ach.length) * 100 : 0}%` }} />
            </div>
          </div>
          <div className="ach-grid">
            {[...ach]
              .sort((a, b) => Number(b.unlocked) - Number(a.unlocked) || (b.unlocked_at ?? 0) - (a.unlocked_at ?? 0) || prog(b) - prog(a))
              .map((a) => (
                <div key={a.id} className={"ach-card" + (a.unlocked ? " got" : " locked") + (a.hidden && !a.unlocked ? " secret" : "")}>
                  <div className="ach-pic">
                    {a.picture ? <img src={media(a.picture)} alt="" draggable={false} /> : <Icon name={a.hidden && !a.unlocked ? "lock" : "trophy"} size={26} />}
                    {!a.unlocked && a.picture && (
                      <span className="ach-lock">
                        <Icon name="lock" size={14} />
                      </span>
                    )}
                  </div>
                  <div className="ach-body">
                    <div className="ach-name">{a.name || a.id}</div>
                    {a.description && <div className="ach-desc">{a.description}</div>}
                    {!a.unlocked && a.progress && (
                      <div className="ach-prog">
                        <div className="ach-bar small">
                          <div style={{ width: `${prog(a) * 100}%` }} />
                        </div>
                        <span>
                          {fmtStat(Math.min(a.progress.value, a.progress.target), { format: a.progress.format })} / {fmtStat(a.progress.target, { format: a.progress.format, unit: a.progress.unit ?? (a.progress.stat_name || "").toLowerCase() })}
                        </span>
                      </div>
                    )}
                    <div className="ach-meta">
                      {a.unlocked ? <span className="ach-when">Unlocked {new Date(a.unlocked_at).toLocaleDateString()}</span> : <span>{a.hidden ? "Secret" : "Locked"}</span>}
                      {a.rarity != null && (
                        <span className={"ach-rarity" + (a.rarity > 0 && a.rarity <= 10 ? " rare" : "")} title="Share of this game's players on this Llamble who have it">
                          {a.rarity > 0 ? `${a.rarity}% of players here${a.rarity <= 10 ? " · rare" : ""}` : "Nobody here has it yet"}
                        </span>
                      )}
                    </div>
                  </div>
                </div>
              ))}
          </div>
        </div>
      )}
    </div>
  );
}

/** How far along a locked achievement is, 0 to 1 (stat goals only). */
function prog(a: any): number {
  if (a.unlocked) return 1;
  const pr = a.progress;
  if (!pr || !pr.target) return 0;
  if (pr.higher_is_better === false) return pr.value <= pr.target ? 1 : 0;
  return Math.max(0, Math.min(1, pr.value / pr.target));
}

// ---------------------------------------------------------------- side panel hubs

/** The one game controller in the server list, there only while a lobby is open (yours, or one
 *  you could play in). Play itself lives in the Home menu. */
export function GameHubButtons() {
  const s = useGames();
  const selected = useStore((x) => x.selectedGuild);
  // your voice is in this game's lobby voice (not a voice room): its side line is green, like a
  // server's when you're in one of its rooms (one voice at a time: never both)
  const lobbyVoice = useGameVoice((g) => (g.joined ? g.route?.lobby ?? null : null));
  const inRoom = useVoice((v) => !!v.channelId);
  useEffect(() => {
    loadGames();
    const t = setInterval(loadGames, 30000);
    return () => clearInterval(t);
  }, []);
  const allowed = useAllowed("games");
  if (!s.enabled || !allowed) return null;
  const hubs = shownHubs(s);
  if (!hubs.length) return null;
  const here = selected.startsWith("@game:");
  const mine = !inRoom && !!lobbyVoice && s.lobby?.id === lobbyVoice;
  const go = (e: React.MouseEvent) => {
    if (hubs.length === 1) openGameHub(hubs[0].id);
    else openMenu(e, hubs.map((p) => ({ label: p.playing ? `${p.name} · ${p.playing} playing` : p.name, onClick: () => openGameHub(p.id) })));
  };
  const title = hubs.length === 1 ? `${hubs[0].name}: a lobby is open` : `${hubs.length} games have open lobbies`;
  return (
    <>
      <div className="guild-wrap">
        {mine && <span className="guild-pill active voice" title="You're in a game lobby's voice" />}
        <button className={"guild-btn game-hub-btn" + (here ? " active" : "")} title={title} aria-label={title} onClick={go}>
          <Icon name="gamepad" size={22} />
          <span className="discover-dot" />
        </button>
      </div>
      <div className="guild-sep" />
    </>
  );
}

// ---------------------------------------------------------------- the game frame

function platformName(p?: string | null): string {
  return p === "windows-x64" ? "Windows" : p === "macos" ? "Mac" : p === "linux-x64" ? "Linux" : "desktop";
}

/** The game, in a sandboxed frame (no access to Llamble or your sign-in), or a native build
 *  the desktop app runs over the game area. */
export function GameFrame() {
  const frame = useGames((s) => s.frame);
  const ref = useRef<HTMLIFrameElement>(null);
  const native = !!frame?.native;
  useEffect(() => {
    if (!native) setFrameWindow(ref.current?.contentWindow ?? null);
  }, [frame?.url, native]);
  const watchEl = useGames((s) => s.watchEl);
  const panel = useGames((s) => s.panel);
  const note = useFullNote((s) => s.text);
  if (!frame) return null;
  const p = pkg(frame.package);
  const inline = !!frame.inline && !!watchEl;
  const shown = frame.inline ? inline : frame.shown;
  const n = frame.native;
  const full = !!frame.full && !inline;
  const body = (
    <div className={"game-frame" + (inline ? " inline" : "") + (shown ? "" : " hidden") + (frame.full ? " full" : "")}>
      <div className="game-frame-bar">
        <Icon name="gamepad" size={18} />
        <span className="grow">{p ? gameName(p.id, frame.game) : "Game"}</span>
        {/* which version runs: the build for this computer, or the browser version */}
        <span className="muted small game-version-tag" data-platform={n ? nativeGame()?.platform : "web"}>
          {n ? `${platformName(nativeGame()?.platform)} version` : "Browser version"}
        </span>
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
        <button className="btn small secondary" onClick={() => setGameFullscreen(!frame.full)} title="Full screen">
          Full screen
        </button>
        <button className="icon-btn" onClick={() => closeGame()} title="Close the game (you stay in the lobby)">
          <Icon name="x" size={18} />
        </button>
      </div>
      {n ? (
        // a native game's window sits over this area: it steps aside while the panel is open
        n.status === "failed" ? (
          // never a quiet switch to the web version: say why, and Try again
          <div className="game-native game-native-failed" role="alert">
            <div className="bold">The {platformName(nativeGame()?.platform)} version couldn't start</div>
            <div className="muted small">{n.error}</div>
            <div className="row gap">
              <button className="btn primary" onClick={() => retryNative()}>
                Try again
              </button>
              <button className="btn secondary" onClick={() => closeGame()}>
                Close
              </button>
            </div>
          </div>
        ) : (
          <NativeArea shown={shown && !(full && panel)} preparing={n.status === "preparing"} done={n.done} total={n.total} />
        )
      ) : (
        <iframe ref={ref} key={frame.url} src={frame.url} sandbox="allow-scripts allow-pointer-lock" allow="autoplay; fullscreen; gamepad" title="Game" />
      )}
      {full && !panel && <FullEdge />}
      {full && note && (
        <div className="full-note" role="status">
          {note}
        </div>
      )}
      {full && panel && <GamePanel name={p ? gameName(p.id, frame.game) : "Game"} />}
    </div>
  );
  // watching from the lobby page: the game draws right there, like a shared screen
  return inline ? createPortal(body, watchEl!) : body;
}

/** Full screen: a thin strip along the top edge. Reaching it shows a "Llamble" tab that opens
 *  the panel (the mouse can always find its way back, like a browser's full screen). */
function FullEdge() {
  const [tab, setTab] = useState(false);
  useEffect(() => {
    if (!tab) return;
    const t = setTimeout(() => setTab(false), 3000);
    return () => clearTimeout(t);
  }, [tab]);
  return (
    <div className="full-edge" onMouseEnter={() => setTab(true)} onTouchStart={() => setTab(true)}>
      {tab && (
        <button className="full-edge-tab" onClick={() => setGamePanel(true)} onMouseEnter={() => setTab(true)}>
          <Icon name="chevron" size={14} /> Llamble
        </button>
      )}
    </div>
  );
}

/** The Llamble panel over a full-screen game: back to the game, to Llamble or the lobby, out of
 *  full screen, voice, or close the game. Its key (desktop app) works from inside the game. */
function GamePanel({ name }: { name: string }) {
  const muted = useVoice((v) => v.muted);
  const deafened = useVoice((v) => v.deafened);
  const key = window.llambleNative?.fullscreen ? hotkeyLabel("llamble") : "";
  return <GamePanelCard name={name} muted={!!muted} deafened={!!deafened} keyLabel={key} leaveFull={true} act={gamePanelAction} />;
}

/** Where a native game draws: the app places the game's window over this area and follows it
 *  as it moves or resizes (and hides the game while the area isn't showing). */
function NativeArea({ shown, preparing, done, total }: { shown: boolean; preparing: boolean; done?: number; total?: number }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let last = "";
    const report = () => {
      const r = el.getBoundingClientRect();
      const a = { x: r.left, y: r.top, w: r.width, h: r.height, shown: shown && r.width > 0 && r.height > 0 };
      const k = JSON.stringify(a);
      if (k !== last) {
        last = k;
        reportGameArea(a);
      }
    };
    report();
    const ro = new ResizeObserver(report);
    ro.observe(el);
    window.addEventListener("resize", report);
    // layout moves the area without resizing it (the side panel, scrolling the lobby page)
    const t = setInterval(report, 500);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", report);
      clearInterval(t);
      reportGameArea({ x: 0, y: 0, w: 0, h: 0, shown: false });
    };
  }, [shown]);
  const pct = total ? Math.floor(((done ?? 0) / total) * 100) : 0;
  return (
    <div className="game-native" ref={ref}>
      {preparing && <div className="game-native-status">{total ? `Getting the game ready… ${pct}%` : "Getting the game ready…"}</div>}
    </div>
  );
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
        <div className="modal-foot">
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

/** Questions from someone in your call about their lobby (Join / Not now, OK / Stay): a small
 *  strip, never a pop-up over a game. No answer in about 20 s = Not now. */
export function GameAsks() {
  const asks = useAsks((s) => s.asks);
  if (!asks.length) return null;
  const a = asks[0];
  const [yes, no] = askButtons(a);
  return (
    <div className="game-invite game-ask" data-ask={a.kind}>
      <Icon name="gamepad" size={20} />
      <span className="grow">{askText(a)}</span>
      <button className="btn small secondary" onClick={() => answerAsk(a.id, false)}>
        {no}
      </button>
      <button className="btn small" onClick={() => answerAsk(a.id, true)}>
        {yes}
      </button>
    </div>
  );
}

/** Starting a lobby while in a DM or party call: who comes along, and which voice. */
export function StartLobbySheet() {
  const st = useGames((s) => s.starting);
  const ch = useStore((s) => (st ? s.channels[st.channel] : undefined));
  if (!st) return null;
  const set = (p: Partial<NonNullable<typeof st>>) => useGames.setState({ starting: { ...st, ...p } });
  const others = (ch?.recipients?.length ?? 0) > 1 || ch?.kind === "party";
  const inCall = myCall() === st.channel;
  return (
    <div className="modal-backdrop over-call" onClick={() => useGames.setState({ starting: null })}>
      <div className="modal start-lobby" onClick={(e) => e.stopPropagation()}>
        <h3>Start {gameName(st.package, st.game)}</h3>
        <label className="check-row">
          <input type="checkbox" checked={st.bring} onChange={(e) => set({ bring: e.target.checked })} />
          <span>
            {inCall ? "Bring everyone from this call" : ch?.kind === "party" ? "Ask everyone in this party to join" : "Ask them to join"}
            <div className="muted small">{others ? "Each of them is asked first." : "They're asked first."}</div>
          </span>
        </label>
        {inCall && ch?.kind !== "dm" && ch?.kind !== "party" && <div className="radio-col">
          <label className="check-row">
            <input type="radio" name="start-voice" checked={st.voice === "keep"} onChange={() => set({ voice: "keep" })} />
            <span>Keep our call</span>
          </label>
          <label className="check-row">
            <input type="radio" name="start-voice" checked={st.voice === "move"} onChange={() => set({ voice: "move" })} />
            <span>
              Move to the lobby voice
              <div className="muted small">Everyone in the call is asked first.</div>
            </span>
          </label>
        </div>}
        <div className="modal-foot">
          <button className="btn secondary" onClick={() => useGames.setState({ starting: null })}>
            Cancel
          </button>
          <button className="btn start-lobby-go" onClick={() => startFromSheet()}>
            Start
          </button>
        </div>
      </div>
    </div>
  );
}

/** On the call screen, having followed the others into the game's voice: say so, with the way back. */
export function FollowingGame() {
  const following = useFollowing((s) => s.following);
  const route = useGameVoice((s) => s.route);
  const callId = useVoice((s) => s.channelId);
  if (!following || !route?.moved || route.lobby !== following.lobby || route.call !== callId) return null;
  return (
    <div className="room-lobby move-call following-game">
      <Icon name="gamepad" size={18} />
      <span className="grow">You're talking with the game</span>
      <button className="btn small" onClick={() => call(following.package, { op: "voice_follow", id: following.lobby, on: false })}>
        Back to the call
      </button>
    </div>
  );
}

/** On a call screen: you're in a lobby that isn't this call's own voice yet: move the call
 *  there (you now; everyone else is asked). */
function MoveCallToLobby({ channelId }: { channelId: string }) {
  const lobby = useGames((s) => s.lobby);
  const route = useGameVoice((s) => s.route);
  const callId = useVoice((s) => s.channelId);
  if (callId !== channelId) return null;
  if (!lobby) return null;
  const own = lobby.origin?.channel === channelId;
  // a DM or party call is its own lobby's voice: nothing to move
  if (own && (lobby.origin?.kind === "dm" || lobby.origin?.kind === "party")) return null;
  const moved = own && !!route?.moved;
  if (moved || (own && route?.split && route.room !== "main")) return null;
  return (
    <div className="room-lobby move-call">
      <Icon name="gamepad" size={18} />
      <span className="grow">You're in the {gameName(lobby.package, lobby.game)} lobby</span>
      <button
        className="btn small"
        onClick={async () => {
          const r = await call(lobby.package, { op: "move_call" });
          if (!r.ok || own) return;
          await leaveVoice();
          setGameVoiceWanted(lobby.id);
        }}
      >
        Move this call to the lobby
      </button>
    </div>
  );
}

// ---------------------------------------------------------------- from a call

/** Games started from this call or voice room that you may join or watch (its Join buttons). */
export function RoomLobbies({ channelId }: { channelId: string }) {
  const enabled = useGames((s) => s.enabled);
  const bump = useGames((s) => s.roomLobbies);
  const mine = useGames((s) => s.lobby?.id ?? null);
  const [list, setList] = useState<LobbyListing[]>([]);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    lobbiesFrom(channelId).then((l) => live && setList(l));
    return () => {
      live = false;
    };
  }, [channelId, bump, mine, enabled]);
  const shown = list.filter((l) => !l.mine && l.id !== mine && (l.can_join || l.can_watch || l.can_ask));
  if (!shown.length) return <MoveCallToLobby channelId={channelId} />;
  return (
    <div className="room-lobbies">
      <MoveCallToLobby channelId={channelId} />
      {shown.map((l) => {
        const pid = l.package ?? "";
        return (
          <div key={l.id} className="room-lobby" data-lobby={l.id}>
            <Icon name="gamepad" size={18} />
            <span className="grow">
              Join {l.host_name} in the {l.game_name ?? gameName(pid, l.game)} lobby
              <span className="muted small"> · {l.players} of {l.slots_max ?? l.players + l.slots_free} playing</span>
            </span>
            {l.can_join && (
              <button className="btn small" onClick={() => joinLobby(pid, l.id)}>
                Join
              </button>
            )}
            {l.can_watch && (
              <button className="btn small secondary" onClick={() => joinLobby(pid, l.id, true)}>
                Watch
              </button>
            )}
            {!l.can_join && !l.can_watch && l.can_ask && (
              <button className="btn small secondary" onClick={() => askToJoin(pid, l.id, l.host_name)}>
                Ask to join
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** A DM's or party's game button (its chat header, and its call screen): opens its launcher.
 *  A dot shows while one of its lobbies is going. */
export function ChatGameButton({ channelId, big }: { channelId: string; big?: boolean }) {
  const { enabled, packages } = useGames();
  const bump = useGames((s) => s.roomLobbies);
  const [going, setGoing] = useState(0);
  useEffect(() => {
    if (!packages.length) loadGames();
  }, []);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    lobbiesFrom(channelId).then((l) => live && setGoing(l.length));
    const t = setInterval(() => lobbiesFrom(channelId).then((l) => live && setGoing(l.length)), 30000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [channelId, bump, enabled]);
  if (!enabled || !packages.some(canPlay)) return null;
  if (big)
    return (
      <button className="dial-btn chat-game-btn" onClick={() => openLauncher(channelId)}>
        <Icon name="gamepad" size={26} />
        {going > 0 && <span className="game-dot" />}
        <span>Game</span>
      </button>
    );
  return (
    <button className="icon-btn chat-game-btn" title={going ? "Games: a lobby is going here" : "Play a game here"} onClick={() => openLauncher(channelId)}>
      <Icon name="gamepad" size={20} />
      {going > 0 && <span className="game-dot" />}
    </button>
  );
}

/** A DM's or party's game launcher: lobbies going from it (Join, Watch, Ask to join), and
 *  games to start (in its call: Bring everyone / which voice; from its chat: its members are
 *  asked). */
export function GameLauncher() {
  const channel = useGames((s) => s.launcher);
  const { packages } = useGames();
  const bump = useGames((s) => s.roomLobbies);
  const mine = useGames((s) => s.lobby?.id ?? null);
  const [list, setList] = useState<LobbyListing[]>([]);
  useEffect(() => {
    if (!channel) return;
    let live = true;
    lobbiesFrom(channel).then((l) => live && setList(l));
    return () => {
      live = false;
    };
  }, [channel, bump, mine]);
  if (!channel) return null;
  const close = () => openLauncher(null);
  const inCall = myCall() === channel;
  return (
    <div className="modal-backdrop over-call" onClick={close}>
      <div className="modal game-launcher" onClick={(e) => e.stopPropagation()}>
        <h3>
          <Icon name="gamepad" size={20} /> Games
        </h3>
        <MoveCallToLobby channelId={channel} />
        {list.length > 0 && (
          <>
            <div className="muted small">Going now</div>
            {list.map((l) => {
              const pid = l.package ?? "";
              return (
                <div key={l.id} className="room-lobby" data-lobby={l.id}>
                  <span className="grow">
                    {l.mine ? "Your" : `${l.host_name}'s`} {l.game_name ?? gameName(pid, l.game)} lobby
                    <span className="muted small"> · {l.players} of {l.slots_max ?? l.players + l.slots_free} playing</span>
                  </span>
                  {l.mine ? (
                    <button className="btn small" onClick={() => (close(), showLobbyPage(), openGameHub(pid))}>
                      Open
                    </button>
                  ) : (
                    <>
                      {l.can_join && (
                        <button className="btn small" onClick={() => (close(), joinLobby(pid, l.id))}>
                          Join
                        </button>
                      )}
                      {l.can_watch && (
                        <button className="btn small secondary" onClick={() => (close(), joinLobby(pid, l.id, true))}>
                          Watch
                        </button>
                      )}
                      {!l.can_join && !l.can_watch && l.can_ask && (
                        <button className="btn small secondary" onClick={() => askToJoin(pid, l.id, l.host_name)}>
                          Ask to join
                        </button>
                      )}
                    </>
                  )}
                </div>
              );
            })}
          </>
        )}
        <div className="muted small">Start a game{inCall ? " with this call" : " with this chat"}</div>
        <div className="launcher-games">
          {packages.filter(canPlay).flatMap((p) =>
            p.games.map((g) => (
              <button
                key={p.id + g.id}
                className="menu-item"
                onClick={() => {
                  close();
                  startLobby(p.id, g.id, inCall ? "call" : "chat", "open", channel);
                }}
              >
                {g.name}
                {g.rating && <span className="game-rating">{ratingName(g.rating)}</span>}
              </button>
            )),
          )}
        </div>
        <div className="modal-foot">
          <button className="btn secondary" onClick={close}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
}

/** "Play a game" in a call, party or voice room: a DM or party call pulls everyone in it into the
 *  lobby; a voice room's people get a Join button (and the host picks who else may join). */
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
                  // a DM or party call: the start screen (who comes along, which voice);
                  // a server's voice room: its people get a Join button
                  const kind = useStore.getState().channels[channelId]?.kind;
                  if (kind === "dm" || kind === "party") {
                    startLobby(p.id, g.id, "call", "open");
                    return;
                  }
                  // the same as Host a lobby anywhere: the lobby page, then Start
                  await hostLobby(p.id, g.id, channelId);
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

/** Player files older installs left on this Llamble (Bran, Dec 24: a Llamble keeps only what it
 *  runs; players get their build from the store). Nothing is removed until a manager presses it. */
function FreeUpSpace() {
  const [r, setR] = useState<{ bytes: number; games: { id: string; name: string; bytes: number }[] } | null>(null);
  const [sure, setSure] = useState(false);
  const load = () => api("/api/games/admin/space").then(setR).catch(() => setR(null));
  useEffect(() => {
    load();
  }, []);
  if (!r || !r.bytes) return null;
  const free = async () => {
    try {
      const x = await api("/api/games/admin/space/free", { method: "POST" });
      toast(`Freed ${sizeText(x.freed)}`);
      setSure(false);
      load();
    } catch (e: any) {
      toast(e?.message || "Couldn't free the space", "error");
    }
  };
  return (
    <div className="perm-row">
      <div className="grow">
        <div className="bold">Free up space</div>
        <div className="muted small">
          Older installs keep players' game files here ({sizeText(r.bytes)}: {r.games.map((g) => g.name).join(", ")}). Players now download their games from the Llamble Store, so this
          Llamble only needs each game's server or referee. The games keep working.
        </div>
      </div>
      {sure ? (
        <span className="row gap">
          <button className="btn small danger" onClick={free}>
            Remove {sizeText(r.bytes)}
          </button>
          <button className="btn small secondary" onClick={() => setSure(false)}>
            Cancel
          </button>
        </span>
      ) : (
        <button className="btn small" onClick={() => setSure(true)}>
          Free up space
        </button>
      )}
    </div>
  );
}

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
  if (a.error) return <p className="muted">The Master Admin (and the people they allow) manage games.</p>;
  // who can turn games on or off: the Master Admin, or admins when allowed
  const canToggle = a.master || (a.admin && a.admins_manage);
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
          {a.master ? (
            <button className="btn" onClick={link}>
              Link to your Llamble account
            </button>
          ) : (
            <span className="muted small">The Master Admin can turn them on.</span>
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
            {a.master && (
              <button className="btn small secondary" onClick={() => api("/api/games/admin/unlink", { method: "POST" }).then(load)}>
                Unlink
              </button>
            )}
          </div>
          {canToggle && <TRow on={a.enabled} onChange={(on) => put({ enabled: on })} label="Games" />}
          <FreeUpSpace />
          {canToggle && <TRow on={a.autojoin} onChange={(on) => put({ autojoin: on })} label="When a seat frees up, the next person in line joins automatically" />}
          {canToggle && (
            <div className="perm-row lobby-reach-admin">
              <span className="grow">
                Open lobbies can show to
                <span className="muted small" style={{ display: "block" }}>
                  Where someone may list a lobby they open. Kids' lobbies never go past this Llamble.
                </span>
              </span>
              {(["here", "sisters", "network"] as Reach[]).map((r) => {
                const cur: Reach[] = a.lobby_reach ?? ["here"];
                return (
                  <label key={r} className="check-row">
                    <input type="checkbox" checked={cur.includes(r)} onChange={(e) => put({ lobby_reach: e.target.checked ? [...cur, r] : cur.filter((x) => x !== r) })} /> {REACH_NAMES[r]}
                  </label>
                );
              })}
            </div>
          )}
          {canToggle && (
            <label className="perm-row">
              <span className="grow">
                Keep a game ready in a lobby for
                <span className="muted small" style={{ display: "block" }}>
                  A game that warms up early stops being kept ready when nobody presses Start for this long. It starts again with Start.
                </span>
              </span>
              <select value={a.warm_minutes ?? 10} onChange={(e) => put({ warm_minutes: Number(e.target.value) })}>
                {[...new Set([5, 10, 15, 30, 60, a.warm_minutes ?? 10])].sort((x, y) => x - y).map((m) => (
                  <option key={m} value={m}>
                    {m} minutes
                  </option>
                ))}
              </select>
            </label>
          )}
          {canToggle && (
            <label className="perm-row">
              <span className="grow">
                Close a quiet lobby after
                <span className="muted small" style={{ display: "block" }}>
                  A lobby with no game going, where nobody is doing anything or talking in its voice for this long, asks "Still here?" and closes 2 minutes later if nobody answers. Lobbies kept as a space come back when someone opens them.
                </span>
              </span>
              <select className="lobby-idle" value={a.lobby_idle_minutes ?? 15} onChange={(e) => put({ lobby_idle_minutes: Number(e.target.value) })}>
                {[...new Set([5, 10, 15, 30, 60, 120, a.lobby_idle_minutes ?? 15])].filter((m) => m > 0).sort((x, y) => x - y).map((m) => (
                  <option key={m} value={m}>
                    {m} minutes
                  </option>
                ))}
                <option value={0}>Never</option>
              </select>
            </label>
          )}
          {canToggle && (
            <>
              <label className="perm-row">
                <span className="grow">
                  New versions of games
                  <span className="muted small" style={{ display: "block" }}>
                    Updates install between matches: a match already playing finishes on its version. Ask first: game managers see "Update available" on Games and press Update.
                  </span>
                </span>
                <select className="game-updates" value={a.updates ?? "auto"} onChange={(e) => put({ updates: e.target.value })}>
                  <option value="auto">Update automatically</option>
                  <option value="ask">Ask first</option>
                </select>
              </label>
            </>
          )}
          {canToggle && (
            <>
              <h3>Game hosting on this Llamble</h3>
              <label className="perm-row">
                <span className="grow">Where matches run</span>
                <select className="game-hosting" value={a.hosting ?? "llamble"} onChange={(e) => put({ hosting: e.target.value })}>
                  <option value="llamble">Llamble runs games</option>
                  <option value="players">Players host</option>
                  <option value="both">Both, Llamble chooses</option>
                </select>
              </label>
              <p className="muted small">
                {a.hosting === "players"
                  ? "No game servers or referees run here. One player's PC (the Llamble Windows app) hosts each match; Llamble still runs the lobby, voice and stats, and relays for players who can't connect straight to the host."
                  : a.hosting === "both"
                    ? "Games run here when there's room, and on a player's PC when this Llamble is busy or the game prefers it."
                    : "Game servers and referees run here, as always. Games that only play on a player's PC still do."}{" "}
                Matches hosted by a player count for casual stats; tournaments need a Llamble-run server. Servers can pick a narrower setting.
              </p>
              <TRow on={!!a.relay_only} onChange={(on) => put({ relay_only: on })} label="Relay only: players never connect straight to a host (nobody sees another player's address)" />
              {a.hosting === "players" && (
                <label className="perm-row">
                  <span className="grow">
                    Games that may still run here
                    <span className="muted small" style={{ display: "block" }}>
                      Games that need a dedicated server, separated by commas (a package, or package/game)
                    </span>
                  </span>
                  <input
                    className="hosting-exceptions"
                    defaultValue={(a.hosting_exceptions || []).join(", ")}
                    onBlur={(e) => put({ hosting_exceptions: e.target.value.split(",").map((x) => x.trim()).filter(Boolean) })}
                  />
                </label>
              )}
            </>
          )}
          {a.master && (
            <>
              <h3>Who else manages games</h3>
              <p className="muted small">
                Only you, the Master Admin, link or unlink this Llamble. Seat packs members lend stay theirs; they can take them back any time.
              </p>
              <label className="perm-row">
                <span className="grow">Highest game rating allowed here</span>
                <select className="max-rating" value={a.max_rating ?? "t"} onChange={(e) => put({ max_rating: e.target.value })}>
                  {RATINGS.map(([k, v]) => (
                    <option key={k} value={k}>
                      {v}
                    </option>
                  ))}
                </select>
              </label>
              <p className="muted small">Games rated higher don't show here and can't be played. Parents can set a lower limit for each kid.</p>
              <TRow on={a.admins_manage} onChange={(on) => put({ admins_manage: on })} label="Admins can manage games (add games, turn games on or off, approve seat packs)" />
              <TRow on={a.managers_approve} onChange={(on) => put({ managers_approve: on })} label="The people below can also approve seat packs" />
              <p className="muted small">People who can add games (not mods unless you want them):</p>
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
                {g.title} <span className="muted small">· {g.by}{g.owners > 1 ? ` · ${g.owners} people here own it` : ""}{g.note ? ` · "${g.note}"` : ""}</span>
              </span>
              <button className="btn small" onClick={() => installFromStore(g.slug).then(load)}>
                Add it
              </button>
              <button className="btn small secondary" onClick={() => api(`/api/games/suggestions/${g.id}`, { method: "DELETE" }).then(load)}>
                Turn down
              </button>
            </div>
          ))}
          <OfferedSeats />
          <RunningServers />
          <h3>Installed games</h3>
          {packages.length === 0 && <p className="muted small">None yet. Add them from Home → Play → Get games.</p>}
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

function askForGame(i: any) {
  api("/api/games/suggest", { body: { slug: i.slug, title: i.title, package: i.package || "" } })
    .then((x: any) => toast(x.already ? "Already asked today. The admins still have it." : i.mine ? "Asked. You'll be told what they decide." : "Suggested to the admins"))
    .catch((e: any) => toast(e.message, "error"));
}

/** An owner adds a game just to host it from a player's PC (no server is kept on the instance). */
async function hostOnMyPc(slug: string) {
  try {
    const r = await api("/api/games/store/install", { body: { slug, host: true } });
    toast(`${r.name} is ready. Open a lobby and host from the Windows app.`);
    loadGames();
  } catch (e: any) {
    toast(e.message, "error");
  }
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

const ago = (t: number) => {
  const s = Math.max(0, Math.round((Date.now() - t) / 1000));
  return s < 60 ? `${s} s ago` : s < 3600 ? `${Math.round(s / 60)} min ago` : `${Math.round(s / 3600)} h ago`;
};

/** Running game servers: each game's server processes (real-time servers and referees), what
 * they hold, memory, crashes and their recent log, with a switch to stop a game's servers. */
function RunningServers() {
  const [r, setR] = useState<any>(null);
  const [live, setLive] = useState<any>(null);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const load = () => api("/api/games/servers").then(setR).catch(() => setR(null));
  useEffect(() => {
    load();
    const t = setInterval(load, 3000);
    // the live readout (round trips, rates, drops) every second
    const readout = () => api("/api/games/servers/readout").then(setLive).catch(() => {});
    readout();
    const t2 = setInterval(readout, 1000);
    return () => {
      clearInterval(t);
      clearInterval(t2);
    };
  }, []);
  if (!r || !r.packages.length) return null;
  const toggle = async (id: string, on: boolean) => {
    try {
      await api(`/api/games/servers/${encodeURIComponent(id)}`, { body: { on } });
      load();
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  return (
    <>
      <h3>Running game servers</h3>
      <p className="muted small">Each game runs its own server here. Turning one off ends the games on it until you turn it back on.</p>
      {(live?.host || r.host) && <HostLine h={live?.host || r.host} />}
      {r.network_blocked === false && (
        <p className="muted small network-note">Network not blocked on this system: game servers here could reach the network. (On Linux they're always blocked.)</p>
      )}
      {r.files_locked === false && (
        <p className="muted small network-note">Files not locked on this system: game and app servers here could read all of Llamble's data. Only add games you trust. (On Linux 5.13 or newer with Landlock on, each one reaches only its own files.)</p>
      )}
      {r.packages.map((p: any) => {
        const procs = r.servers.filter((s: any) => s.package === p.id);
        return (
          <div key={p.id} className="perm-row" style={{ flexDirection: "column", alignItems: "stretch", gap: 6 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              <span className="grow">
                {p.name || p.id}{" "}
                <span className="muted small">
                  {p.version} · {p.kind === "dedicated" ? "real-time server" : "referee"}
                  {!p.on && ` · stopped${p.off_reason ? `: ${p.off_reason}` : ""}`}
                  {p.last_crash && ` · last crash ${ago(p.last_crash)}`}
                </span>
              </span>
              <Toggle on={p.on} onChange={(on) => toggle(p.id, on)} />
            </div>
            {p.games?.map((g: any) => <TickRate key={g.id} pkg={p.id} g={g} reload={load} />)}
            {procs.length === 0 && <span className="muted small">Not running</span>}
            {procs.map((s: any, i: number) => {
              const k = `${p.id}:${s.process ?? s.pid ?? i}`;
              const holds = s.kind === "dedicated" ? `${s.matches.length} of ${s.capacity} matches` : `${s.tables} tables`;
              return (
                <div key={k} className="muted small">
                  {s.kind === "dedicated" ? `Process ${s.process}` : "Referee"}
                  {s.pid ? ` (pid ${s.pid})` : ""} · {holds}
                  {s.kind === "dedicated" && s.matches.length > 0 && ` · ${s.matches.reduce((n: number, m: any) => n + m.conns, 0)} connected`}
                  {s.memory_kb != null && ` · ${Math.round(s.memory_kb / 1024)} MB`}
                  {s.cpu_pct != null && ` · CPU ${s.cpu_pct}%`}
                  {s.started && ` · started ${ago(s.started)}`}
                  {s.stopping && " · stopping"}
                  {s.network_blocked === false && " · network not blocked on this system"}
                  {s.kind === "dedicated" &&
                    s.matches.map((m: any) => <MatchReadout key={m.match} m={live?.matches?.find((x: any) => x.match === m.match) || m} />)}
                  {s.stderr && s.stderr.length > 0 && (
                    <>
                      {" · "}
                      <button className="link-btn small" onClick={() => setOpen({ ...open, [k]: !open[k] })}>
                        {open[k] ? "Hide log" : "Log"}
                      </button>
                      {open[k] && <pre className="cmd">{s.stderr.slice(-60).join("\n")}</pre>}
                    </>
                  )}
                </div>
              );
            })}
            {p.dedicated && <ServerLogs id={p.id} />}
            {p.crash_stderr?.length > 0 && (
              <div className="muted small">
                <button className="link-btn small" onClick={() => setOpen({ ...open, [p.id + ":crash"]: !open[p.id + ":crash"] })}>
                  {open[p.id + ":crash"] ? "Hide the last crash's log" : "The last crash's log"}
                </button>
                {open[p.id + ":crash"] && <pre className="cmd">{p.crash_stderr.join("\n")}</pre>}
              </div>
            )}
          </div>
        );
      })}
    </>
  );
}

/** This computer: CPUs and load, to help pick tick rates. */
function HostLine({ h }: { h: any }) {
  const load = Array.isArray(h.load) && h.load.length ? h.load[0] : null;
  return (
    <p className="muted small">
      This computer: {h.cpus} CPU{h.cpus === 1 ? "" : "s"}
      {load != null && ` · load ${load.toFixed(2)} (${Math.round((load / Math.max(1, h.cpus)) * 100)}% busy)`}
    </p>
  );
}

/** A real-time game's tick rate here: the game's recommended one or another in its range, and
 *  auto (step down when its server keeps falling behind). */
function TickRate({ pkg, g, reload }: { pkg: string; g: any; reload: () => void }) {
  const [lo, hi] = g.tick_range || [g.tick_hz, g.tick_hz];
  const save = async (tick: number | null, auto: boolean) => {
    try {
      await api(`/api/games/servers/${encodeURIComponent(pkg)}/rates`, { body: { game: g.id, tick_hz: tick, auto } });
      reload();
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  const chosen = g.chosen ?? g.tick_hz;
  return (
    <div className="muted small" style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
      <span>
        {g.name}: tick rate
      </span>
      {lo === hi ? (
        <span>{g.tick_hz} a second (the game's only one)</span>
      ) : (
        <select value={chosen} onChange={(e) => save(Number(e.target.value) === g.tick_hz ? null : Number(e.target.value), !!g.auto)}>
          {(g.steps || [g.tick_hz]).map((t: number) => (
            <option key={t} value={t}>
              {t} a second{t === g.tick_hz ? " (recommended)" : ""}
            </option>
          ))}
        </select>
      )}
      <span>
        · snaps {g.rates?.snap_hz}/s · input {g.rates?.input_hz}/s
      </span>
      {lo !== hi && (
        <label style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
          <input type="checkbox" checked={!!g.auto} onChange={(e) => save(g.chosen ?? null, e.target.checked)} /> Lower it when the server can't keep up
        </label>
      )}
      {g.warning && <span className="error-text">{g.warning.text} ({ago(g.warning.at)})</span>}
    </div>
  );
}

const kb = (b: number) => (b >= 1024 ? `${(b / 1024).toFixed(1)} KB` : `${b} B`);
const dropText = (d: any) => {
  if (!d) return "";
  const parts = [d.backed_up ? `${d.backed_up} backed-up socket` : "", d.abuse ? `${d.abuse} over the limit` : "", d.size ? `${d.size} too big` : ""].filter(Boolean);
  return parts.length ? `dropped ${parts.join(", ")}` : "";
};

/** One match's live readout: its rates, how its server keeps up, and per member the round
 *  trip, snaps and inputs a second, bytes, and what was dropped and why. */
function MatchReadout({ m }: { m: any }) {
  if (!m.rates) return null;
  const sv = m.server?.per_s;
  return (
    <div className="rt-readout" style={{ marginTop: 4 }}>
      <div>
        Match {String(m.match).slice(0, 8)} · {m.rates.tick_hz} ticks, {m.rates.snap_hz} snaps, {m.rates.input_hz} inputs a second
        {m.perf && ` · frame ${m.perf.frame_ms_avg.toFixed(1)} ms (max ${m.perf.frame_ms_max.toFixed(1)}, budget ${m.perf.budget_ms.toFixed(1)}) · ${m.perf.late_ticks} late`}
        {m.behind && <span className="error-text"> · falling behind</span>}
        {sv && ` · from the server ${sv.snaps} snaps, ${sv.msgs} messages, ${kb(sv.bytes_in)} a second`}
        {sv && dropText(sv.dropped) && ` · ${dropText(sv.dropped)}`}
      </div>
      {(m.members || []).map((x: any, i: number) => (
        <div key={i} style={{ paddingLeft: 12 }}>
          {x.name} ({x.slot == null ? "watching" : `slot ${x.slot}`}){!x.live && " · away"}
          {x.rtt_ms != null && ` · ${x.rtt_ms} ms round trip`}
          {` · gets ${x.per_s.snaps} snaps and ${x.per_s.msgs} messages, sends ${x.per_s.inputs} inputs and ${x.per_s.sends} messages a second`}
          {` · ${kb(x.per_s.bytes_out)}/s down, ${kb(x.per_s.bytes_in)}/s up`}
          {dropText(x.per_s.dropped) && <span className="error-text"> · {dropText(x.per_s.dropped)} this second</span>}
          {dropText(x.total.dropped) && ` · in all ${dropText(x.total.dropped)}`}
        </div>
      ))}
    </div>
  );
}

/** What a package's game servers logged (the last 7 days; staff only). */
function ServerLogs({ id }: { id: string }) {
  const [lines, setLines] = useState<any[] | null>(null);
  const show = async () => {
    if (lines) return setLines(null);
    try {
      setLines((await api(`/api/games/servers/${encodeURIComponent(id)}/logs`)).lines);
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  return (
    <div className="muted small">
      <button className="link-btn small" onClick={show}>
        {lines ? "Hide the game's log" : "The game's log (7 days)"}
      </button>
      {lines && (
        <pre className="cmd">
          {lines.length ? lines.map((l) => `${new Date(l.at).toLocaleString()} ${l.level} ${l.text}`).join("\n") : "Nothing logged."}
        </pre>
      )}
    </div>
  );
}

/** Lends to this Llamble: approve or decline new ones; what's lent here now. */
function OfferedSeats() {
  const [list, setList] = useState<any[]>([]);
  const load = () => api("/api/games/licenses").then((r) => setList(r.licenses.filter((l: any) => l.lent && !l.mine)));
  useEffect(() => {
    load();
  }, []);
  if (!list.length) return null;
  const pending = list.filter((l) => l.lent === "offered");
  const lent = list.filter((l) => l.lent === "instance");
  const decide = (id: string, action: string) =>
    api(`/api/games/licenses/${id}`, { body: { action } })
      .then(load)
      .then(loadGames)
      .catch((e: any) => toast(e.message, "error"));
  return (
    <>
      {pending.length > 0 && <h3>Seats offered to this Llamble</h3>}
      {pending.map((l) => (
        <div key={l.id} className="perm-row">
          <span className="grow">
            {l.owner_name}: {l.unlimited ? "unlimited seats" : `${l.seats_here ?? l.seats} seats`} of {pkgName(l)}
          </span>
          <button className="btn small" onClick={() => decide(l.id, "accept")}>
            Accept
          </button>
          <button className="btn small secondary" onClick={() => decide(l.id, "decline")}>
            Decline
          </button>
        </div>
      ))}
      {lent.length > 0 && <h3>Lent to this Llamble</h3>}
      {lent.map((l) => (
        <div key={l.id} className="perm-row">
          <span className="grow">
            {l.owner_name}: {l.unlimited ? "unlimited seats" : `${l.seats_here} seats`} of {pkgName(l)}
            <span className="muted small"> · {lendState(l)}</span>
          </span>
        </div>
      ))}
    </>
  );
}

function pkgName(l: any): string {
  const base = l.addon_of ? pkg(l.addon_of)?.name ?? l.addon_of : null;
  const name = pkg(l.package)?.name ?? l.product ?? l.package;
  return base ? `${name} (add-on for ${base})` : name;
}

/** "In use here", "1 seat going back after the current match", "Revoked: ends after the current match" */
function lendState(l: any): string {
  if (l.revoking) return "revoked by the store: ends when the matches on it end";
  if (l.state === "returning" && l.want === 0) return "being taken back when the matches on it end";
  if (l.state === "returning" && l.want != null) return `going down to ${l.want} seats when the matches on them end`;
  if (l.state === "growing") return "more seats coming once they're free elsewhere";
  return typeof l.reserved === "number" && l.reserved ? `${l.reserved} reserved by its owner` : "shared, first come";
}

/** Home → Play → Get games: the store's games. Staff add them; everyone else suggests them. */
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
              {i.mine ? " · you own it" : i.owned_here ? " · someone here owns it" : ""}
              {i.min_seats > 1 ? ` · comes with ${i.min_seats} seats` : ""}
              {i.tagline ? ` · ${i.tagline}` : ""}
            </div>
          </div>
          {/* Bran, Dec 24: "Just for me" (your own copy: your devices only, nothing added here)
              or "For everyone here". An admin's OK only when a server or referee would go on
              this Llamble: anyone may add a free game with nothing to run. */}
          {i.just_for_me && !r.kid && (
            <button
              className="btn secondary"
              title="Your own copy: it plays on your devices from the Llamble Store. Nothing is added to this Llamble."
              onClick={() => getJustForMe(i.slug, !!r.linked)}
            >
              Just for me
            </button>
          )}
          {i.hosted_only ? (
            <>
              <span className="muted small">Hosted on players' PCs</span>
              {r.manager ? (
                <button className="btn" title={addTitle} onClick={() => installFromStore(i.slug).then(load)}>
                  Add the server
                </button>
              ) : (
                !r.kid && (
                  <button className="btn secondary" onClick={() => askForGame(i)}>
                    Ask again for the server
                  </button>
                )
              )}
            </>
          ) : i.installed ? (
            <span className="muted small">Here for everyone</span>
          ) : i.free && (r.manager || (i.just_for_me && !r.kid)) ? (
            <button className="btn" title="Everyone on this Llamble can play it. Only the game's description is kept here; players download it from the Llamble Store." onClick={() => installFromStore(i.slug).then(load)}>
              For everyone here
            </button>
          ) : i.owned_here && r.manager ? (
            <button className="btn" title={addTitle} onClick={() => installFromStore(i.slug).then(load)}>
              Add to this instance
            </button>
          ) : (
            <>
              <a className="btn secondary" href={i.url} target="_blank" rel="noopener">
                Store page
              </a>
              {!r.manager && i.mine && !r.kid && i.kind === "game" && (
                <button className="btn" title="Friends who own it can play while you host, on the Llamble Windows app. Nothing of it runs on this instance." onClick={() => hostOnMyPc(i.slug).then(load)}>
                  Host on my PC
                </button>
              )}
              {!r.manager && (
                <button className="btn secondary" onClick={() => askForGame(i)}>
                  {i.mine ? "Ask an admin to add the server" : "Suggest"}
                </button>
              )}
            </>
          )}
        </div>
      ))}
    </div>
  );
}

const addTitle = "Puts the game's server on this instance so people here can host it. Each plays their own copy, or a seat someone lends.";

/** "Just for me": the game goes into your own Llamble account (free ones; a paid one opens its
 *  store page), then its page opens here. Nothing is added to this Llamble. */
async function getJustForMe(slug: string, linked: boolean) {
  if (!linked) {
    toast("Link your Llamble account first, so the game can be yours");
    openModal({ kind: "userSettings", tab: "llamble" });
    return;
  }
  try {
    const r = await api("/api/games/store/mine", { body: { slug } });
    if (r.buy) {
      window.open(r.buy, "_blank", "noopener");
      return;
    }
    await loadOwnGames();
    await playOwnSlug(slug, undefined, "page");
  } catch (e: any) {
    toast(e?.message || "The game couldn't be added to your account", "error");
  }
}

/** Your games here: the ones from your linked Llamble account (and older license files): lend a
 * seat pack (or part of it) to this Llamble, move seats, reserve seats for people, take it back. */
export function MyLicenses({ only }: { only?: "app" | "game" } = {}) {
  const apps = useApps((s) => s.apps);
  const [all, setList] = useState<any[]>([]);
  // Home → Apps shows what you own for apps, Home → Play the rest
  const isApp = (l: any) => apps.some((a) => a.id === l.package || a.id === l.addon_of);
  const list = only ? all.filter((l) => isApp(l) === (only === "app")) : all;
  const [acct, setAcct] = useState<any>(null);
  const [open, setOpen] = useState<string | null>(null);
  // games you own that aren't on this Llamble yet (only an admin can add them)
  const [toAdd, setToAdd] = useState<Record<string, string>>({});
  const load = () => {
    if (only !== "app") api("/api/games/store").then((r) => setToAdd(r.manager ? Object.fromEntries(r.items.filter((i: any) => i.mine && !i.installed && i.kind === "game").map((i: any) => [i.package, i.slug])) : {})).catch(() => {});
    api("/api/games/licenses").then((r) => setList(r.licenses.filter((l: any) => l.mine))).catch(() => {});
    api("/api/games/account").then(setAcct).catch(() => {});
  };
  useEffect(() => {
    load();
  }, []);
  const act = (id: string, body: Record<string, any>) =>
    api(`/api/games/licenses/${id}`, { body })
      .then(load)
      .then(loadGames)
      .catch((e: any) => toast(e.message, "error"));
  return (
    <div className="game-list">
      {acct && !acct.linked && !acct.kid && (
        <div className="perm-row">
          <span className="grow muted small">What you own comes from your Llamble account. Link it here to use it and lend your seat packs.</span>
          <button className="btn small" onClick={() => openModal({ kind: "userSettings", tab: "llamble" })}>
            Llamble account
          </button>
        </div>
      )}
      {list.length === 0 && <p className="muted small">Nothing here yet.</p>}
      {list.map((l) => (
        <div key={l.id} className="game-row license-row">
          <div className="grow">
            {pkgName(l)}
            <span className="muted small"> · {licenseName(l)}</span>
            {l.bundle && <span className="muted small"> · from a bundle</span>}
            {l.legacy && <span className="muted small"> · older license file</span>}
            <div className="muted small">
              {l.license_kind === "personal"
                ? l.min_seats > 1
                  ? `You and ${l.min_seats - 1} guest${l.min_seats > 2 ? "s" : ""} in your own games`
                  : "Just you"
                : l.lent === "instance"
                  ? `Lent here: ${l.unlimited ? "everyone, no seat limit" : `${l.seats_here ?? l.seats} of ${l.seats} seats`} · ${lendState(l)}`
                  : l.lent === "offered"
                    ? `Offered to this Llamble: ${l.unlimited ? "unlimited seats" : `${l.seats_here ?? l.seats} seats`} (waiting for an admin)`
                    : l.lent_elsewhere
                      ? `Lent to another Llamble${multi(l) ? ": lend the rest here too" : ""}`
                      : "Not lent: lend it here so people can play"}
              {multi(l) && (l.instances === "unlimited" ? " · unlimited Llambles at once" : ` · up to ${l.instances} Llambles at once`)}
            </div>
            {Array.isArray(l.reserved) &&
              l.reserved
                .filter((r: any) => r.notice)
                .map((r: any) => (
                  <div key={r.user} className="muted small">
                    {r.notice}{" "}
                    <button className="link-btn small" onClick={() => act(l.id, { action: "unreserve", users: [r.username] })}>
                      Give it back
                    </button>
                  </div>
                ))}
            {open === l.id && <LendEditor l={l} act={act} close={() => setOpen(null)} />}
          </div>
          {toAdd[l.package] && (
            <button className="btn small" title={addTitle} onClick={() => installFromStore(toAdd[l.package]).then(load)}>
              Add to this Llamble
            </button>
          )}
          {l.license_kind !== "personal" && !l.lent && (!l.lent_elsewhere || multi(l)) && (
            <button className="btn small secondary" onClick={() => (l.license_kind === "seats" ? setOpen(open === l.id ? null : l.id) : act(l.id, { action: "offer" }))}>
              Lend to this Llamble
            </button>
          )}
          {l.lent && l.license_kind === "seats" && (
            <button className="btn small secondary" onClick={() => setOpen(open === l.id ? null : l.id)}>
              Seats…
            </button>
          )}
          {l.lent && (
            <button className="btn small secondary" onClick={() => act(l.id, { action: "take_back" })}>
              Take back
            </button>
          )}
        </div>
      ))}
    </div>
  );
}

function multi(l: any): boolean {
  return l.instances === "unlimited" || Number(l.instances) > 1;
}

/** A seat pack's seats here: how many are lent here, and (only for its owner) who has a
 * reserved seat and whether others may use them while they're idle. */
function LendEditor({ l, act, close }: { l: any; act: (id: string, body: Record<string, any>) => Promise<any>; close: () => void }) {
  const [n, setN] = useState<number>(l.seats_here ?? l.seats);
  const reserved: any[] = Array.isArray(l.reserved) ? l.reserved : [];
  const [names, setNames] = useState(reserved.map((r) => r.username).join(", "));
  const [share, setShare] = useState(!!l.share_idle);
  const lent = !!l.lent;
  return (
    <div className="lend-editor">
      <label>
        Seats on this Llamble (of {l.seats})
        <input type="number" min={1} max={l.seats} value={n} onChange={(e) => setN(Number(e.target.value))} />
      </label>
      <div className="muted small">The seats are a total across every Llamble you lend this pack to. Seats in use move once the match using them ends.</div>
      {!lent ? (
        <button className="btn small" onClick={() => act(l.id, { action: "offer", seats: n }).then(close)}>
          Lend {n} seat{n === 1 ? "" : "s"}
        </button>
      ) : (
        <>
          <button className="btn small" disabled={n === l.seats_here} onClick={() => act(l.id, { action: "seats", seats: n })}>
            Move seats
          </button>
          <h4>Reserved seats</h4>
          {reserved
            .filter((r) => r.notice)
            .map((r) => (
              <div key={r.user} className="perm-row">
                <span className="grow muted small">{r.notice}</span>
                <button className="btn small secondary" onClick={() => act(l.id, { action: "unreserve", users: [r.username] }).then(() => setNames(reserved.filter((x) => x.user !== r.user).map((x) => x.username).join(", ")))}>
                  Give the seat back
                </button>
              </div>
            ))}
          <div className="muted small">People you name here (you too) always have a seat; the rest are shared, first come. Someone with their own copy plays on it, so they don't need one. Only you can change this.</div>
          <input placeholder="usernames, separated by commas" value={names} onChange={(e) => setNames(e.target.value)} />
          <TRow on={share} onChange={setShare} label="Let others use my reserved seats when idle (they get them back when that match ends)" />
          <button
            className="btn small"
            onClick={() => act(l.id, { action: "reserve", users: names.split(/[\s,]+/).filter(Boolean), share_idle: share })}
          >
            Save reserved seats
          </button>
        </>
      )}
    </div>
  );
}

/** "Personal copy", "10-seat pack", "Unlimited seats" */
function licenseName(l: any): string {
  if (l.license_kind === "unlimited") return "Unlimited seats";
  if (l.license_kind === "seats") return `${l.seats}-seat pack`;
  return "Personal copy";
}

function seatsText(l: any): string {
  return l.unlimited ? "everyone, no seat limit" : `${l.seats} seats`;
}

/** My Settings → Llamble account: link your own llamble.com account here, refresh, unlink. */
export function LlambleAccount() {
  const [a, setA] = useState<any>(null);
  const [busy, setBusy] = useState(false);
  const load = () => api("/api/games/account").then(setA).catch(() => setA({ error: true }));
  useEffect(() => {
    load();
    const t = setInterval(load, 4000);
    return () => clearInterval(t);
  }, []);
  if (!a) return <p className="muted">Loading…</p>;
  const run = async (f: () => Promise<any>) => {
    setBusy(true);
    try {
      const r = await f();
      if (r && typeof r === "object" && "linked" in r) setA(r);
      loadGames();
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };
  const link = () =>
    run(async () => {
      const r = await api("/api/games/account/link", { body: { server: session.server || location.origin } });
      window.open(r.url, "_blank", "noopener");
      toast("Finish in the browser window that opened");
    });
  const when = (t?: number) => (t ? new Date(t).toLocaleString() : "not yet");
  return (
    <div>
      <h2>Llamble account</h2>
      <p className="muted small">
        Games and seat packs you get from the Llamble Store are yours, not this Llamble's. Link your Llamble account (llamble.com) here to play your games on this Llamble and to lend your seat
        packs to it. You can take a pack back, or unlink, any time.
      </p>
      {a.error ? (
        <p className="muted">This isn't available right now.</p>
      ) : a.kid ? (
        <p className="muted">Llamble accounts are for grown-ups. Ask a parent.</p>
      ) : !a.games_on ? (
        <p className="muted">Games aren't on here yet. Once the Master Admin links this Llamble, you can link your own Llamble account.</p>
      ) : !a.linked ? (
        <div className="perm-row">
          <span className="grow">Not linked.</span>
          <button className="btn" disabled={busy} onClick={link}>
            Link your Llamble account
          </button>
        </div>
      ) : (
        <>
          <div className="perm-row">
            <span className="grow">
              Linked to <b>{a.account}</b>
              <span className="muted small" style={{ display: "block" }}>
                Last refreshed: {when(a.synced_at)}
                {a.error ? ` · ${a.error}` : ""}
              </span>
            </span>
            <button className="btn small secondary" disabled={busy} onClick={() => run(() => api("/api/games/account/refresh", { method: "POST" }))}>
              Refresh
            </button>
            <button className="btn small secondary" disabled={busy} onClick={() => run(() => api("/api/games/account/unlink", { method: "POST" }))}>
              Unlink
            </button>
          </div>
          <h3>Your games here</h3>
          <MyLicenses />
        </>
      )}
    </div>
  );
}
