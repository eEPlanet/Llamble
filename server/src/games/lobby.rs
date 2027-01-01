//! Lobbies (protocol llamble-lobby/1). The server holds every lobby; games and the app's
//! lobby space only show it and ask for changes, so everything is checked here.
//!
//! - A seat (license seat) is held by every lobby member who isn't spectating, from joining
//!   until they leave or have been disconnected for 60 seconds. Free games have no limit.
//! - When seats run out, joiners wait in line (per package); freed seats go to the front of
//!   the line, joining them automatically unless the instance turned that off.
//! - Spectators hold no seat. They talk only to each other unless the host lets them talk to
//!   players. They watch a player's view, or the whole game (free look) if the game has it
//!   and the host turned it on. The host can delay what spectators see.
//! - The host is just a role: it passes to the next member when the host leaves.
//! - Lobbies live in memory and close when the last person leaves.
//! - Llamble's lobby page is a staging and viewing area: the game's status (set_status), who's
//!   playing this round, and everyone else waiting ("next up" in the queue, or watching).
//! - The next-up queue is for games with fewer slots than people (separate from the line for
//!   seats). Every member who isn't spectating, sitting out or in a slot is in it, in order.
//!   Free slots go to the front of the queue. The host picks a rotation the game allows: hold
//!   (players keep their slots), winner_stays, everyone_rotates (those who leave a slot go to
//!   the back of the queue), or a tournament (tournament.rs; Llamble starts each match).
//! - Stats and achievements from the referee's outcome are kept per person (stats.rs).
//! - Where a lobby starts decides who may join and its voice: from a DM or party call it's
//!   locked to the call, and with "Bring everyone from this call" each person in it is asked to
//!   join (GAME_ASK; nobody is pulled in or moved without saying yes); from a server's voice room its
//!   people get a Join button (only that room, the server, or invites); from Games it's open,
//!   the server's people or invites. The host can change it; invites always work; a server's
//!   bans always apply. Kids join like anyone else; a game above someone's rating limit (the
//!   Master Admin's, or a kid's guardian's) doesn't show and can't start. Lists only show
//!   lobbies you may join or watch.

use super::tournament::{self, Tournament};
use super::{blobs, game_of, hosting, hostlink, is_free, referee, rt, stats, voice};
use crate::error::{new_id, now_ms};
use crate::state::{AuthUser, Shared};
use once_cell::sync::Lazy;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;
use tokio::sync::Mutex;

pub const GRACE_MS: i64 = 60_000;

/// An idle lobby (no game going, nobody doing anything) asks "Still here?" after 15 minutes
/// (tests shorten it with LLAMBLE_LOBBY_IDLE_MS), and closes 2 minutes later unless someone
/// answers (LLAMBLE_LOBBY_STILL_MS).
/// The admin sets how long (Settings → Games on this Llamble; 15 minutes unless changed).
/// None: lobbies never close by themselves.
fn idle_ms(state: &Shared) -> Option<i64> {
    if let Some(v) = std::env::var("LLAMBLE_LOBBY_IDLE_MS").ok().and_then(|v| v.parse().ok()) {
        return Some(v);
    }
    match state.s().games_lobby_idle_minutes {
        0 => None,
        m => Some(m as i64 * 60_000),
    }
}
fn still_here_ms() -> i64 {
    std::env::var("LLAMBLE_LOBBY_STILL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2 * 60_000)
}

/// (tests shorten it with LLAMBLE_GAME_GRACE_MS)
fn grace_ms() -> i64 {
    std::env::var("LLAMBLE_GAME_GRACE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(GRACE_MS)
}
const OFFER_MS: i64 = 30_000;
const DELAYS: [i64; 3] = [0, 30, 120];
pub const ROTATIONS: [&str; 4] = ["hold", "winner_stays", "everyone_rotates", "tournament"];
/// feed: the table everyone may see; follow: one player's view; free: the whole game (free look)
pub const MODES: [&str; 3] = ["feed", "follow", "free"];
const STATUS_LINE: usize = 100;
/// Where an open lobby may show: this Llamble, sister Llambles, the network (the admin picks
/// which are offered; kids never reach the network).
pub const REACHES: [&str; 3] = ["here", "sisters", "network"];
/// A lobby's chat kept with it (it moves into the space when the lobby is kept)
const CHAT_KEEP: usize = 500;
/// Extra voice channels a lobby may have at once
const MAX_CHANNELS: usize = 8;

/// A warm lobby (the game starts its program when a lobby opens) stops keeping the game running
/// after the admin's minutes with nobody pressing Start (tests: LLAMBLE_GAME_WARM_MS).
fn warm_ms(state: &Shared) -> i64 {
    std::env::var("LLAMBLE_GAME_WARM_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(state.s().games_warm_minutes.max(1) as i64 * 60_000)
}

/// The pause between a series' rounds (tests: LLAMBLE_GAME_ROUND_PAUSE_MS).
fn round_pause_ms() -> i64 {
    std::env::var("LLAMBLE_GAME_ROUND_PAUSE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(3000)
}
const STATUS_FIELDS: usize = 8;

/// Pause between tournament matches (tests shorten it with LLAMBLE_GAME_MATCH_PAUSE_MS)
fn match_pause_ms() -> i64 {
    std::env::var("LLAMBLE_GAME_MATCH_PAUSE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(4000)
}

/// The rotations a game allows: its manifest's list (hold is always there), tournaments only
/// for competitive games.
pub fn rotations(g: &Value) -> Vec<String> {
    let competitive = g["competitive"].as_bool().unwrap_or(false);
    let mut r: Vec<String> = match g["rotations"].as_array() {
        Some(a) => a.iter().filter_map(|x| x.as_str()).filter(|x| ROTATIONS.contains(x)).map(String::from).collect(),
        None => ["hold", "winner_stays", "everyone_rotates"].map(String::from).to_vec(),
    };
    if !r.iter().any(|x| x == "hold") {
        r.insert(0, "hold".into());
    }
    if competitive && !r.iter().any(|x| x == "tournament") {
        r.push("tournament".into());
    }
    if !competitive {
        r.retain(|x| x != "tournament");
    }
    r
}

/// The ways a game can be watched. Older manifests only have the free_look flag.
pub fn spectate_modes(g: &Value) -> Vec<String> {
    if let Some(a) = g["spectate"]["modes"].as_array() {
        let v: Vec<String> = a.iter().filter_map(|x| x.as_str()).filter(|x| MODES.contains(x)).map(String::from).collect();
        if !v.is_empty() {
            return v;
        }
    }
    let mut v = vec!["feed".to_string(), "follow".to_string()];
    if g["spectate"]["free_look"].as_bool().unwrap_or(false) {
        v.push("free".into());
    }
    v
}

/// The game's status, size-capped: {line, fields: {k: v}, picture?}.
fn clean_status(msg: &Value) -> Result<Value, (String, String)> {
    let line: String = msg["line"].as_str().unwrap_or("").trim().chars().take(STATUS_LINE).collect();
    let mut fields = Map::new();
    if let Some(o) = msg["fields"].as_object() {
        for (k, v) in o.iter().take(STATUS_FIELDS) {
            let k: String = k.chars().take(24).collect();
            let v: String = match v {
                Value::String(s) => s.chars().take(40).collect(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            if !k.is_empty() {
                fields.insert(k, json!(v));
            }
        }
    }
    let mut out = json!({ "line": line, "fields": fields });
    if let Some(p) = msg["picture"].as_str() {
        // a file in the game's own client files, nothing else
        if p.len() > 200 || p.contains("..") || p.contains(':') || p.starts_with('/') || p.contains('\\') {
            return Err(err("bad_status", "The picture must be a file in the game"));
        }
        out["picture"] = json!(p);
    }
    Ok(out)
}

type CallResult = Result<(), (String, String)>;

fn err(code: &str, msg: &str) -> (String, String) {
    (code.to_string(), msg.to_string())
}

// ---------------------------------------------------------------- teams and roles

#[derive(Clone, Debug)]
pub struct Role {
    pub id: String,
    pub name: String,
    pub required: bool,
    pub bot: bool,
    pub help: String,
}

/// A game's teams (manifest `teams`). A member's team and role come from their slot:
/// slot = team * size.max + role index, so slots stay stable.
#[derive(Clone, Debug)]
pub struct TeamConf {
    pub size_min: usize,
    pub size_max: usize,
    pub count_min: usize,
    pub count_max: usize,
    pub roles: Vec<Role>,
    /// "numbered", "custom", or a list of names
    pub names: Value,
    pub mixed: bool,
}

pub fn team_conf(m: &Value, game: &str) -> Option<TeamConf> {
    let g = game_of(m, game)?;
    let t = &g["teams"];
    if !t.is_object() {
        return None;
    }
    let size_max = t["size"]["max"].as_u64().unwrap_or(1).clamp(1, 16) as usize;
    let size_min = (t["size"]["min"].as_u64().unwrap_or(1) as usize).clamp(1, size_max);
    let count_max = t["count"]["max"].as_u64().unwrap_or(2).clamp(1, 64) as usize;
    let count_min = (t["count"]["min"].as_u64().unwrap_or(1) as usize).clamp(1, count_max);
    let bots = g["bots"]["fill"].as_bool().unwrap_or(false);
    let mut roles: Vec<Role> = t["roles"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    let id: String = r["id"].as_str()?.chars().take(32).collect();
                    Some(Role {
                        name: r["name"].as_str().map(|n| n.chars().take(40).collect()).unwrap_or_else(|| id.clone()),
                        id,
                        required: r["required"].as_bool().unwrap_or(false),
                        bot: r["bot"].as_bool().unwrap_or(false) && bots,
                        help: r["help"].as_str().unwrap_or("").chars().take(200).collect(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if roles.is_empty() {
        // no roles named: plain places in the team
        roles = (0..size_max).map(|i| Role { id: format!("p{}", i + 1), name: format!("Player {}", i + 1), required: false, bot: bots, help: String::new() }).collect();
    }
    roles.truncate(size_max);
    Some(TeamConf { size_min, size_max, count_min, count_max, roles, names: t["names"].clone(), mixed: t["mixed_sizes"].as_bool().unwrap_or(true) })
}

impl TeamConf {
    pub fn slot(&self, team: usize, role: usize) -> usize {
        team * self.size_max + role
    }
    pub fn team_of(&self, slot: usize) -> usize {
        slot / self.size_max
    }
    pub fn role_of(&self, slot: usize) -> Option<&Role> {
        self.roles.get(slot % self.size_max)
    }
    pub fn valid(&self, slot: usize) -> bool {
        self.team_of(slot) < self.count_max && slot % self.size_max < self.roles.len()
    }
    pub fn slots_max(&self) -> usize {
        self.count_max * self.size_max
    }
    fn role_index(&self, id: &str) -> Option<usize> {
        self.roles.iter().position(|r| r.id == id)
    }
    /// The team's name: the host's (or captain's) name for it, else from the manifest.
    fn name(&self, team: usize, custom: &HashMap<usize, String>) -> String {
        if let Some(n) = custom.get(&team) {
            return n.clone();
        }
        if let Some(n) = self.names.as_array().and_then(|a| a.get(team)).and_then(|n| n.as_str()) {
            return n.chars().take(24).collect();
        }
        format!("Team {}", team + 1)
    }
}

#[derive(Clone)]
struct Member {
    user: String,
    name: String,
    slot: Option<usize>,
    spectator: bool,
    ready: bool,
    bot: Option<i64>,
    /// "free" | "instance" | "personal"; None while waiting in line (or spectating)
    seat: Option<String>,
    waiting: bool,
    offline_since: Option<i64>,
    joined: i64,
    watch: Value,
    kick_votes: HashSet<String>,
    /// "Just watch": keeps their seat but stays out of the queue
    sit_out: bool,
    /// in the lobby's own voice instead of the call it started from (they said OK to moving,
    /// or moved themselves); nobody is moved without saying so
    moved: bool,
    /// tapped back to their DM or party call after others joined the lobby
    stay_call: bool,
    /// a spectator listening (only) to this team ("Spectators hear: the teams")
    listen_team: Option<usize>,
    /// the extra voice channel they're in (game lobbies: "+ New voice channel"), if any
    channel: Option<String>,
    /// still downloading the game onto their device (done, total bytes): everyone sees it, and
    /// they can't be Ready until it's done (Bran, Dec 24). The host may start without them.
    download: Option<(u64, u64)>,
}

impl Member {
    fn human(&self) -> bool {
        self.bot.is_none()
    }
}

struct Lobby {
    id: String,
    package: String,
    version: String,
    game: String,
    host: String,
    /// who may join without an invite: open, server, call or invite (see `join_refusal`)
    join: String,
    /// not listed for people who may not join without an invite (privacy `hidden`)
    hidden: bool,
    settings: Map<String, Value>,
    options: Map<String, Value>,
    members: Vec<Member>,
    invited: HashSet<String>,
    state: String,
    table: Option<String>,
    session_n: u64,
    v: u64,
    /// where it was started (a DM or party call, a server's voice room, or Games)
    origin: Origin,
    /// what people in the origin's voice room last heard about it (they're told when it changes)
    room_sig: String,
    delayed: Vec<(i64, String, Value)>,
    /// slots to act now (from the referee's last answer)
    to_act: Vec<usize>,
    /// when the computer makes its next move (the ticker plays it)
    bot_due: Option<i64>,
    /// what the game says about itself: {line, fields, picture?}
    status: Value,
    /// next up (user ids, in order)
    queue: Vec<String>,
    rotation: String,
    tournament: Option<Tournament>,
    /// this round's human players (slot, user), for results
    round: Vec<(usize, String)>,
    /// when the tournament's next match starts (the ticker starts it)
    match_due: Option<i64>,
    /// a real-time game (dedicated server): its settings. The match id is `table`.
    rt: Option<rt::Conf>,
    /// this lobby keeps the game's server warm (warm: on_lobby, or speech in the lobby)
    held: bool,
    /// the game makes speech while the lobby waits (manifest `speech.lobby`, no pre-game world)
    speech_lobby: bool,
    /// the id the next match will have: its game server gets `voice_lobby` with it now
    speech_pre: Option<String>,
    /// moments the game server pointed out (for the spectator feed), newest last
    highlights: Vec<Value>,
    /// people told they're playing this match (start with their slot)
    seated: HashSet<String>,
    /// the game's teams, if it has them
    teams: Option<TeamConf>,
    /// team names the host (or a captain) set
    team_names: HashMap<usize, String>,
    /// blobs stored with this session
    blobs: Vec<blobs::Meta>,
    /// the game server's latest standings (real-time games)
    standings: Value,
    /// times the game server flagged each member this match (warn, then remove)
    flagged: HashMap<String, u32>,
    /// the game's voice rules (manifest `voice`)
    voice: voice::Conf,
    /// slots the game says are out right now (team voice's dead rooms); everyone is alive
    /// again at each match and when the game says a new round began
    dead: HashSet<usize>,
    /// spectators the host trusts to listen to a team in a competitive game (casters, people
    /// recording): only they get "Spectators hear: the teams" there
    listeners: HashSet<String>,
    /// a competitive game (tournaments): spectators hear the teams only when trusted
    competitive: bool,
    /// the last thing anyone in it did (an idle lobby asks "Still here?" and then closes)
    last_active: i64,
    /// when it asked "Still here?" (no answer in 2 minutes: it closes)
    idle_asked: Option<i64>,
    /// "Ask to join" requests: who asked and when (one per minute each)
    join_asks: HashMap<String, i64>,
    /// player-hosted (or coordinated): who hosts the match and on what. None: this Llamble
    /// runs it, exactly as before.
    hosted: Option<Hosted>,
    /// a player-hosted turn-based game's shared save (options, seed, moves), after every move:
    /// a new host reloads from it
    save: Option<Value>,
    /// the player hosting the match disconnected: the match waits for them until then
    host_wait: Option<HostWait>,
    /// a real-time game whose host (and only opponent) left: its forfeit at this time if the
    /// game hasn't ended itself (the leaver's slot)
    forfeit_due: Option<(Option<usize>, i64)>,
    /// the game's reconnect window (manifest `reconnect_s`); None: Llamble's
    reconnect_ms: Option<i64>,
    /// this match is hosted by a player (its results are marked so, even after its host is gone)
    by_player: bool,
    /// a game's solo mode (`"solo": "device"`): one person, the game runs on their device alone
    solo: bool,
    /// this match has nothing running for it here or on a player's PC (hosting `none`): the
    /// player's own game is the whole game, and reports its own end (`game_ended`)
    local: bool,
    /// add-ons the host turned on (included ones start on)
    addons: Vec<String>,
    /// the add-ons as the lobby shows them (who's covered), worked out before each push
    addon_view: Value,
    /// the add-ons in the match being played (everyone covered at its start)
    addons_active: Vec<String>,
    /// an open lobby's reach: where it shows (`REACHES`); empty when it isn't open
    reach: Vec<String>,
    /// the preset the host picked (manifest `presets`), if any
    preset: Option<String>,
    /// the lobby's chat so far: {from, name, text, at, spectator}
    chat_log: Vec<Value>,
    /// a game played over several rounds (manifest `series`): the series in play
    series: Option<Series>,
    /// when the series' next round starts (the ticker starts it)
    round_due: Option<i64>,
    /// the match being started is the series' next round (not a new series)
    series_cont: bool,
    /// the last round's outcome (a series ended between rounds reports it)
    last_outcome: Value,
    /// the game asked to be warm while a lobby is open (`warm: on_lobby`, or speech in the lobby)
    warm: bool,
    /// since when the lobby has kept the game warm without anyone pressing Start
    warm_since: i64,
    /// people on the lobby's call who aren't in the lobby but followed its voice
    followers: HashSet<String>,
    /// extra voice channels made on the fly ("+ New voice channel")
    channels: Vec<VoiceChannel>,
    /// the one-line summary of its settings (preset and changes), worked out before each push
    summary: String,
    /// where the game's options are set: "llamble" (Llamble's settings sheet) or "game" (the
    /// game's own lobby)
    options_in: String,
}

/// An extra voice channel in a game lobby: anyone in the lobby can make one, make it private
/// and invite people from the lobby. It's gone when everyone hangs up. While a match runs,
/// players holding a seat can't be in one.
#[derive(Clone, Debug)]
struct VoiceChannel {
    id: String,
    name: String,
    by: String,
    private: bool,
    /// private: who may come in (its maker, and people invited from the lobby)
    invited: HashSet<String>,
}

/// A game played over several rounds (a checkers match to 3, an 8-race Grand Prix): the game
/// keeps everyone in it from the first round to the last. Rotation, the next-up queue, idle
/// stops and rematch only act when the series ends.
#[derive(Clone, Debug)]
struct Series {
    /// "rounds" | "first_to" | "host"
    ends: String,
    rounds: u32,
    target: u32,
    /// the round being played (from 1)
    round: u32,
    /// rounds won per slot
    wins: HashMap<usize, u32>,
    /// the host asked to end it after this round (`ends: "host"`)
    end_now: bool,
}

impl Series {
    fn from_manifest(g: &Value) -> Option<Series> {
        let s = &g["series"];
        let ends = s["ends"].as_str().filter(|e| ["rounds", "first_to", "host"].contains(e))?.to_string();
        let rounds = s["rounds"].as_u64().unwrap_or(3).clamp(1, 100) as u32;
        let target = s["target"].as_u64().unwrap_or(2).clamp(1, 100) as u32;
        Some(Series { ends, rounds, target, round: 1, wins: HashMap::new(), end_now: false })
    }
    /// A round ended with these winners: is the series over now?
    fn record(&mut self, winners: &[usize]) -> bool {
        if winners.len() == 1 {
            *self.wins.entry(winners[0]).or_insert(0) += 1;
        }
        match self.ends.as_str() {
            "rounds" => self.round >= self.rounds,
            "first_to" => self.wins.values().any(|w| *w >= self.target) || self.round >= 100,
            _ => self.end_now || self.round >= 100,
        }
    }
    fn json(&self) -> Value {
        let wins: Map<String, Value> = self.wins.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
        json!({ "ends": self.ends, "rounds": if self.ends == "rounds" { json!(self.rounds) } else { Value::Null }, "target": if self.ends == "first_to" { json!(self.target) } else { Value::Null }, "round": self.round, "wins": wins })
    }
}

#[derive(Clone)]
struct HostWait {
    user: String,
    slot: Option<usize>,
    until: i64,
    /// a real-time game's state to go on from
    checkpoint: Option<Value>,
}

/// A match hosted on a player's PC.
#[derive(Clone)]
struct Hosted {
    host: String,
    /// "player_hosted" | "coordinated"
    kind: &'static str,
    /// the real-time server on their PC (rt.rs's process number)
    proc: Option<u64>,
    /// the referee on their PC (turn-based)
    referee: Option<std::sync::Arc<referee::Referee>>,
    /// the host left mid-match: the game was asked to end; then the server stops
    leaving: bool,
    relay_only: bool,
}

// ---------------------------------------------------------------- where a lobby started, who may join

// Who may join a lobby without an invite (`join`; invites always work, a server's bans always
// apply, kids join only when invited):
// - `open`: anyone here
// - `server`: anyone who can see the lobby's server (and the voice room it started in)
// - `call`: the people in the call, party call or voice room it started from, right now
// - `invite`: invited people only

/// Where a lobby was started.
#[derive(Clone, Debug, Default)]
pub struct Origin {
    /// "dm" | "party" | "voice_room" | "games" | "space" (a game space in a server: the same
    /// place every time; or a lobby someone kept as a space)
    pub kind: String,
    /// the call's channel (DM, party or voice room)
    pub channel: Option<String>,
    /// its server (a voice room's, or Games started inside a server)
    pub guild: Option<String>,
    /// the voice room's, party's or server's name
    pub name: Option<String>,
}

impl Origin {
    fn games() -> Origin {
        Origin { kind: "games".into(), ..Default::default() }
    }
    /// The call the lobby shares for its voice: a DM or party call, or a server's voice room.
    /// None when that kind of call is turned off on this instance: the lobby has its own voice.
    pub fn call(&self) -> Option<&String> {
        let on = match self.kind.as_str() {
            "dm" | "party" => crate::features::kind_off(&self.kind).is_none() && crate::features::now().calls(),
            "voice_room" => crate::features::kind_off("voice").is_none(),
            _ => false,
        };
        if on {
            self.channel.as_ref()
        } else {
            None
        }
    }
    /// The join rules the host may pick from; the first is the default.
    fn join_options(&self) -> Vec<&'static str> {
        match self.kind.as_str() {
            // the DM's or party's members (default), only who's in its call, invites, anyone
            "dm" | "party" => vec!["members", "call", "invite", "open"],
            "voice_room" => vec!["call", "server", "invite"],
            // a space: whoever may come into the space (its member access, and the staff lock)
            "space" => vec!["space"],
            _ if self.guild.is_some() => vec!["open", "server", "invite"],
            _ => vec!["open", "invite"],
        }
    }
    fn json(&self) -> Value {
        json!({ "kind": self.kind, "channel": self.channel, "guild": self.guild, "name": self.name })
    }
}

/// Where the host is starting a lobby from: `origin` is a call's channel id (or `{channel}`),
/// `{guild}` for Games inside a server, or nothing (Home → Play, a game's hub).
async fn origin_from(state: &Shared, uid: &str, o: &Value) -> Result<Origin, (String, String)> {
    if let Some(cid) = o.as_str().or(o["channel"].as_str()) {
        let here = state.hub.voice.get(uid).map(|v| v.channel_id == cid).unwrap_or(false);
        let ch = crate::models::load_channel(&state.db, cid).await.map_err(|_| err("not_in_call", "Join the call first"))?;
        if let Some(why) = crate::features::off(&state.db, &ch).await {
            return Err(err("turned_off", why));
        }
        // a DM's or party's chat (its game button) works without being in its call
        if !here && !(matches!(ch.kind.as_str(), "dm" | "party") && dm_member(state, cid, uid).await) {
            return Err(err("not_in_call", "Join the call first"));
        }
        let kind = match ch.kind.as_str() {
            "dm" => "dm",
            "party" => "party",
            "voice" => "voice_room",
            _ => return Err(err("bad_origin", "Games start from a call, a party or a voice room")),
        };
        let name = if ch.kind == "dm" { None } else { Some(ch.name.clone()) };
        return Ok(Origin { kind: kind.into(), channel: Some(ch.id.clone()), guild: ch.guild_id.clone(), name });
    }
    if let Some(cid) = o["space"].as_str() {
        // a game space: whoever may come into it
        let ch = crate::models::load_channel(&state.db, cid).await.map_err(|_| err("not_found", "That space is gone"))?;
        let origin = Origin { kind: "space".into(), channel: Some(ch.id.clone()), guild: ch.guild_id.clone(), name: Some(ch.name.clone()) };
        if ch.kind != "game" {
            return Err(err("bad_origin", "That isn't a game space"));
        }
        if let Some(e) = space_refusal(state, &origin, uid).await {
            return Err(e);
        }
        return Ok(origin);
    }
    if let Some(gid) = o["guild"].as_str() {
        if crate::perms::guild_perms(&state.db, gid, uid).await.unwrap_or(0) & crate::perms::VIEW == 0 {
            return Err(err("not_member", "You're not in that server"));
        }
        let name: Option<String> = sqlx::query_scalar("SELECT name FROM guilds WHERE id = ?").bind(gid).fetch_optional(&state.db).await.ok().flatten();
        return Ok(Origin { kind: "games".into(), channel: None, guild: Some(gid.to_string()), name });
    }
    Ok(Origin::games())
}

async fn banned(state: &Shared, gid: &str, uid: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM bans WHERE guild_id = ? AND user_id = ?").bind(gid).bind(uid).fetch_optional(&state.db).await.ok().flatten().is_some()
}

/// Can they see the lobby's server, and the voice room it started in (the server's roles).
async fn sees_origin(state: &Shared, o: &Origin, uid: &str) -> bool {
    let Some(gid) = &o.guild else { return true };
    if let Some(cid) = &o.channel {
        let Ok(ch) = crate::models::load_channel(&state.db, cid).await else { return false };
        return crate::perms::channel_perms(&state.db, &ch, uid).await.map(|p| p & crate::perms::VIEW != 0).unwrap_or(false);
    }
    crate::perms::guild_perms(&state.db, gid, uid).await.map(|p| p & crate::perms::VIEW != 0).unwrap_or(false)
}

/// Did this lobby start in a place this restricted member can use?
async fn in_places(state: &Shared, o: &Origin, uid: &str) -> bool {
    match &o.channel {
        Some(cid) => match crate::models::load_channel(&state.db, cid).await {
            Ok(ch) => crate::perms::sees_space(&state.db, &ch, uid).await,
            Err(_) => false,
        },
        None => sees_origin(state, o, uid).await,
    }
}

/// In this DM or party (its members, in the call or not).
async fn dm_member(state: &Shared, channel: &str, uid: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM dm_members WHERE channel_id = ? AND user_id = ?").bind(channel).bind(uid).fetch_optional(&state.db).await.ok().flatten().is_some()
}

fn in_origin_call(state: &Shared, o: &Origin, uid: &str) -> bool {
    o.call().map(|c| state.hub.voice.get(uid).map(|v| &v.channel_id == c).unwrap_or(false)).unwrap_or(false)
}

/// Why someone may not join (or watch) a lobby; None when they may. Members may; a server's
/// bans always apply (invited or not); invites always work otherwise; everyone else (kids too:
/// the game's rating and their guardian's limit are checked elsewhere) goes by the lobby's
/// join rule.
async fn join_refusal(state: &Shared, l: &Lobby, uid: &str, _is_kid: bool) -> Option<(String, String)> {
    if l.member(uid).is_some() {
        return None;
    }
    // a restricted member: only lobbies from a server, party or DM of theirs, invited or not
    if let Some(r) = crate::restrict::of(uid) {
        let theirs = r.limits.games && (l.origin.guild.is_some() || l.origin.channel.is_some()) && in_places(state, &l.origin, uid).await;
        if !theirs {
            return Some(err("restricted", "Your account can only join lobbies in its own servers and parties"));
        }
    }
    if let Some(gid) = &l.origin.guild {
        if banned(state, gid, uid).await {
            return Some(err("banned", "You can't join games from that server"));
        }
    }
    if l.invited.contains(uid) {
        return None;
    }
    match l.join.as_str() {
        "open" if l.reach.iter().any(|r| r == "here") => None,
        "server" if sees_origin(state, &l.origin, uid).await => None,
        "server" => Some(err("server_only", "This lobby is for the people in its server")),
        "members" if dm_member(state, l.origin.channel.as_deref().unwrap_or(""), uid).await => None,
        "members" => Some(err("members_only", "This lobby is for the people in its chat")),
        "call" if in_origin_call(state, &l.origin, uid) && sees_origin(state, &l.origin, uid).await => None,
        "call" if l.origin.kind == "voice_room" => Some(err("call_only", "This lobby is for the people in its voice room")),
        "call" => Some(err("call_only", "This lobby is for the people in its call")),
        // an open lobby: anyone on this Llamble when it reaches here
        "open" => Some(err("invite_only", "This lobby is invite only")),
        "space" => space_refusal(state, &l.origin, uid).await,
        _ => Some(err("invite_only", "This lobby is invite only")),
    }
}

/// The reaches this person may give an open lobby: what the admin offers, never the network
/// for kids.
fn reach_allowed(state: &Shared, auth: &AuthUser) -> Vec<String> {
    state.s().games_lobby_reach.into_iter().filter(|r| REACHES.contains(&r.as_str()) && !(auth.is_kid && r == "network")).collect()
}

/// An open lobby's reach from a request: a list of reaches this person may give (left out:
/// this Llamble, if offered).
fn pick_reach(state: &Shared, auth: &AuthUser, want: &Value) -> Result<Vec<String>, (String, String)> {
    let allowed = reach_allowed(state, auth);
    let want: Vec<String> = match want.as_array() {
        Some(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        None => vec!["here".into()],
    };
    if want.is_empty() {
        return Err(err("bad_reach", "Pick where it shows: this Llamble, sister Llambles or the network"));
    }
    if let Some(x) = want.iter().find(|x| !allowed.contains(x)) {
        return Err(match x.as_str() {
            "network" if auth.is_kid => err("not_for_kids", "Kids' lobbies never show on the network"),
            "here" | "sisters" | "network" => err("reach_off", "This Llamble doesn't offer that reach for open lobbies"),
            _ => err("bad_reach", "This Llamble, sister Llambles or the network"),
        });
    }
    Ok(REACHES.iter().filter(|r| want.iter().any(|w| w == *r)).map(|r| r.to_string()).collect())
}

/// Why someone may not come into a space's lobby: its member access (public: the server's
/// people; private: its chosen people and roles), and the staff lock (staff only while locked;
/// people already in stay, which `join_refusal` covers).
async fn space_refusal(state: &Shared, o: &Origin, uid: &str) -> Option<(String, String)> {
    let Some(cid) = &o.channel else { return Some(err("not_found", "That space is gone")) };
    let Ok(ch) = crate::models::load_channel(&state.db, cid).await else { return Some(err("not_found", "That space is gone")) };
    let p = crate::perms::channel_perms(&state.db, &ch, uid).await.unwrap_or(0);
    if p & crate::perms::VIEW == 0 {
        return Some(err("space_only", "This lobby is for the people in its space"));
    }
    if !crate::perms::open_to(&ch, p) {
        return Some(err("locked", "This space is locked right now"));
    }
    None
}

/// People in a voice room (or call) hear that its lobbies changed, so its Join buttons update.
fn room_hint(state: &Shared, channel: &str, package: &str) {
    let ids: Vec<String> = state.hub.voice.iter().filter(|v| v.channel_id == channel).map(|v| v.user_id.clone()).collect();
    state.hub.send_users(&ids, "GAME_LOBBIES", &json!({ "channel": channel, "package": package }));
}

/// Ask people in a call about a lobby (GAME_ASK): nobody joins a lobby or moves their voice
/// without saying yes. `kind`:
/// - `bring`: join the lobby (they're invited)
/// - `bring_move`: join it and use its voice instead of the call
/// - `move`: (already in the lobby) use its voice instead of the call
/// - `call_move`: join it and move from their call (not the lobby's) to its voice
/// Their app shows a small strip (spoken on a phone in the background, a box over another
/// game on a PC); no answer in about 20 seconds means Not now.
#[allow(clippy::too_many_arguments)]
fn ask(state: &Shared, users: &[String], kind: &str, lobby: &str, package: &str, game: &str, game_name: &str, from: &str, from_name: &str, channel: Option<String>) {
    for u in users {
        state.hub.send_user(
            u,
            "GAME_ASK",
            &json!({ "id": new_id(), "kind": kind, "lobby": lobby, "package": package, "game": game, "game_name": game_name, "from": from, "from_name": from_name, "channel": channel }),
        );
    }
}

fn origin_channel(g: &Games, lobby: &str) -> Option<String> {
    g.lobbies.get(lobby).and_then(|l| l.origin.channel.clone())
}

struct Wait {
    user: String,
    lobby: Option<String>,
    /// offered a seat until this time (the seat is kept for them meanwhile)
    offered_until: Option<i64>,
    offer_kind: Option<String>,
}

#[derive(Default)]
struct Games {
    lobbies: HashMap<String, Lobby>,
    /// user -> lobby id (one lobby at a time)
    by_user: HashMap<String, String>,
    /// package -> line for seats
    waiting: HashMap<String, VecDeque<Wait>>,
}

static G: Lazy<Mutex<Games>> = Lazy::new(|| Mutex::new(Games::default()));

pub fn send(state: &Shared, uid: &str, package: &str, msg: Value) {
    state.hub.send_user(uid, "GAME", &json!({ "package": package, "msg": msg }));
}

async fn display_name(state: &Shared, uid: &str) -> String {
    sqlx::query_scalar::<_, String>("SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten().unwrap_or_else(|| "Someone".into())
}

fn slots_max(m: &Value, game: &str) -> usize {
    if let Some(t) = team_conf(m, game) {
        return t.slots_max();
    }
    game_of(m, game).and_then(|g| g["slots"]["max"].as_u64()).unwrap_or(2) as usize
}

fn slots_min(m: &Value, game: &str) -> usize {
    game_of(m, game).and_then(|g| g["slots"]["min"].as_u64()).unwrap_or(2) as usize
}

impl Lobby {
    fn member(&self, uid: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.user == uid)
    }
    fn member_mut(&mut self, uid: &str) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.user == uid)
    }
    fn at(&self, slot: usize) -> Option<&Member> {
        self.members.iter().find(|m| m.slot == Some(slot))
    }
    fn humans(&self) -> impl Iterator<Item = &Member> {
        self.members.iter().filter(|m| m.human())
    }
    fn players(&self) -> usize {
        self.members.iter().filter(|m| m.slot.is_some()).count()
    }
    fn free_slot(&self, max: usize) -> Option<usize> {
        (0..max).find(|s| self.at(*s).is_none() && self.teams.as_ref().map(|t| t.valid(*s)).unwrap_or(true))
    }
    /// A slot's team and role (games with teams).
    fn team_role(&self, slot: Option<usize>) -> (Option<usize>, Option<String>) {
        match (&self.teams, slot) {
            (Some(t), Some(s)) => (Some(t.team_of(s)), t.role_of(s).map(|r| r.id.clone())),
            _ => (None, None),
        }
    }
    /// A member's team (None: no teams, watching, or not in a slot).
    fn team_of_member(&self, m: &Member) -> Option<usize> {
        if m.spectator {
            return None;
        }
        self.team_role(m.slot).0
    }
    /// The team boxes: every team with its slots, name and captain (the first person in it).
    fn teams_json(&self) -> Value {
        let Some(t) = &self.teams else { return Value::Null };
        let v: Vec<Value> = (0..t.count_max)
            .map(|i| {
                let slots: Vec<usize> = (0..t.roles.len()).map(|r| t.slot(i, r)).collect();
                let mut ms: Vec<&Member> = self.members.iter().filter(|m| m.human() && !m.spectator && m.slot.map(|s| t.team_of(s) == i).unwrap_or(false)).collect();
                ms.sort_by_key(|m| m.joined);
                json!({ "index": i, "name": t.name(i, &self.team_names), "slots": slots, "captain": ms.first().map(|m| m.user.clone()) })
            })
            .collect();
        json!(v)
    }
    /// Teams with someone in them (a person or a bot): `[{index, slots}]` for the game's server.
    fn teams_used(&self) -> Option<Value> {
        let t = self.teams.as_ref()?;
        let mut v = vec![];
        for i in 0..t.count_max {
            let slots: Vec<usize> = (0..t.roles.len()).map(|r| t.slot(i, r)).filter(|s| self.at(*s).map(|m| !m.spectator).unwrap_or(false)).collect();
            if !slots.is_empty() {
                v.push(json!({ "index": i, "slots": slots }));
            }
        }
        Some(json!(v))
    }
    /// Who's in a slot: {"slot": "role id"} (games with teams).
    fn roles_map(&self) -> Option<Value> {
        let t = self.teams.as_ref()?;
        let mut o = Map::new();
        for m in self.members.iter().filter(|m| !m.spectator) {
            if let Some(s) = m.slot {
                if let Some(r) = t.role_of(s) {
                    o.insert(s.to_string(), json!(r.id));
                }
            }
        }
        Some(Value::Object(o))
    }
    /// Can a game with teams start: enough teams, sizes, every required role filled.
    fn teams_ready(&self) -> Result<(), (String, String)> {
        let Some(t) = &self.teams else { return Ok(()) };
        let mut sizes = vec![];
        for i in 0..t.count_max {
            let filled: Vec<usize> = (0..t.roles.len()).filter(|r| self.at(t.slot(i, *r)).map(|m| !m.spectator).unwrap_or(false)).collect();
            if filled.is_empty() {
                continue;
            }
            if filled.len() < t.size_min {
                return Err(err("team_small", &format!("{} needs at least {} players", t.name(i, &self.team_names), t.size_min)));
            }
            if let Some(r) = t.roles.iter().enumerate().find(|(ri, r)| r.required && !filled.contains(ri)) {
                return Err(err("role_required", &format!("{} needs a {}", t.name(i, &self.team_names), r.1.name)));
            }
            sizes.push(filled.len());
        }
        if sizes.len() < t.count_min {
            return Err(err("not_enough", &format!("This game needs at least {} teams", t.count_min)));
        }
        if !t.mixed && sizes.iter().any(|x| *x != sizes[0]) {
            return Err(err("team_sizes", "Every team needs the same number of players"));
        }
        Ok(())
    }


    /// Who can get in, in the model people see: "invited" (invited people), "open" (with a
    /// reach), "party" (a DM's or party's people, always), "space" (the space's access), or a
    /// voice room's own rules ("call", "server").
    fn access(&self) -> &'static str {
        match self.join.as_str() {
            "open" => "open",
            "members" => "party",
            "space" => "space",
            "call" => "call",
            "server" => "server",
            _ => "invited",
        }
    }

    /// The extra voice channels, and who's in each (members see the private ones they may join).
    fn channels_json(&self, you: &str) -> Value {
        json!(self
            .channels
            .iter()
            .map(|c| {
                let inside: Vec<&String> = self.members.iter().filter(|m| m.channel.as_deref() == Some(&c.id)).map(|m| &m.user).collect();
                json!({ "id": c.id, "name": c.name, "by": c.by, "private": c.private, "in": inside, "may_join": !c.private || c.invited.contains(you) || c.by == you })
            })
            .collect::<Vec<_>>())
    }

    fn json(&self, you: &str, max: usize) -> Value {
        let members: Vec<Value> = self
            .members
            .iter()
            .map(|m| {
                let mut o = json!({
                    "user": m.user, "name": m.name, "slot": m.slot, "spectator": m.spectator, "ready": m.ready,
                    "download": m.download.map(|(d, t)| json!({ "done": d, "total": t })),
                    "away": m.offline_since.is_some(), "waiting": m.waiting, "sitting_out": m.sit_out,
                    "queue": self.queue.iter().position(|u| *u == m.user).map(|i| i + 1),
                    "moved": m.moved, "stay_call": m.stay_call, "listen_team": m.listen_team, "channel": m.channel,
                });
                if let Some(l) = m.bot {
                    o["bot"] = json!(true);
                    o["level"] = json!(l);
                }
                if self.teams.is_some() {
                    let (t, r) = if m.spectator { (None, None) } else { self.team_role(m.slot) };
                    o["team"] = json!(t);
                    o["role"] = json!(r);
                }
                o
            })
            .collect();
        let mut out = json!({
            "v": self.v, "id": self.id, "package": self.package, "game": self.game, "host": self.host,
            "privacy": self.privacy(), "join": self.join, "join_options": self.origin.join_options(), "scope": "instance", "settings": self.settings, "options": self.options,
            "members": members, "slots_free": max.saturating_sub(self.players()), "state": self.state, "you": you,
            "origin": self.origin.json(), "status": self.status, "queue": self.queue, "rotation": self.rotation,
            "tournament": self.tournament.as_ref().map(|t| t.json()), "slots_max": max,
            "listeners": self.listeners, "competitive": self.competitive,
            "realtime": self.rt.is_some(),
            "hosting": self.hosting_json(),
            // add-ons: which the host turned on, and whether everyone playing is covered
            "addons": self.addon_view, "addons_active": self.addons_active,
            // who can get in (invited people, or open with a reach; a party's or a space's people)
            "access": self.access(), "reach": self.reach,
            // the settings in one line, the preset picked, and where the game's options are set
            "summary": self.summary, "preset": self.preset, "options_in": self.options_in,
            "series": self.series.as_ref().map(|s| s.json()),
            "channels": self.channels_json(you),
            // the game's program: Running, Not running, or Hosted by a player
            "program": self.program(),
            "invited": self.invited,
        });
        if let Some(t) = &self.teams {
            out["teams"] = self.teams_json();
            out["roles"] = json!(t.roles.iter().map(|r| json!({ "id": r.id, "name": r.name, "required": r.required, "bot": r.bot, "help": r.help })).collect::<Vec<_>>());
            out["team_size"] = json!({ "min": t.size_min, "max": t.size_max });
            out["team_names"] = json!(if t.names.as_str() == Some("custom") { "custom" } else { "fixed" });
        }
        // every lobby has voice (its own room); team voice and dead rooms when the game has them
        out["voice"] = json!({ "in_game": self.voice.in_game, "spectators": self.voice.spectators, "lobby": self.voice.lobby, "dead": self.voice.dead, "dead_options": self.voice.dead_options });
        out
    }

    /// Who runs the match: this Llamble, or a player ("hosted by a player": casual stats and
    /// achievements count; ranked play and tournaments need a Llamble-run server).
    fn hosting_json(&self) -> Value {
        match &self.hosted {
            None => json!({ "by": "llamble" }),
            Some(h) => json!({
                "by": "player", "kind": h.kind, "host": h.host,
                "host_name": self.member(&h.host).map(|m| m.name.clone()).unwrap_or_default(),
                "links": self.table.as_deref().filter(|_| self.rt.is_some()).map(hostlink::links).unwrap_or(Value::Null),
                "relay_only": h.relay_only,
            }),
        }
    }

    /// The game's view of the join rule: `open` (people may join without an invite, per
    /// `join`), `invite` (invited people only) or `hidden` (that, and not listed).
    fn privacy(&self) -> &'static str {
        if self.hidden {
            "hidden"
        } else if self.join == "invite" {
            "invite"
        } else {
            "open"
        }
    }

    fn tournament_on(&self) -> bool {
        self.tournament.as_ref().map(|t| t.running()).unwrap_or(false)
    }

    /// Real-time games with join_in_progress seat people into free slots mid-match.
    fn late_join(&self) -> bool {
        self.rt.as_ref().map(|c| c.join_in_progress).unwrap_or(false) && !self.tournament_on()
    }

    /// The queue is everyone who isn't playing, spectating or sitting out, in order (new
    /// people at the back). During a tournament the bracket decides instead.
    fn normalize_queue(&mut self) {
        if self.tournament_on() {
            self.queue.clear();
            return;
        }
        let want = |m: &Member| m.human() && !m.spectator && !m.sit_out && m.slot.is_none();
        let keep: Vec<String> = self.queue.iter().filter(|u| self.member(u).map(want).unwrap_or(false)).cloned().collect();
        let mut rest: Vec<&Member> = self.members.iter().filter(|m| want(m) && !keep.contains(&m.user)).collect();
        rest.sort_by_key(|m| m.joined);
        let rest: Vec<String> = rest.into_iter().map(|m| m.user.clone()).collect();
        self.queue = keep;
        self.queue.extend(rest);
    }

    /// Free slots go to the front of the queue (people with a seat; the rest wait for one).
    fn fill_from_queue(&mut self, max: usize) {
        if (self.state == "playing" && !self.late_join()) || self.tournament_on() {
            return;
        }
        while let Some(s) = self.free_slot(max) {
            let Some(i) = self.queue.iter().position(|u| self.member(u).map(|m| m.seat.is_some() && m.slot.is_none()).unwrap_or(false)) else { break };
            let u = self.queue.remove(i);
            if let Some(m) = self.member_mut(&u) {
                m.slot = Some(s);
                // they asked to play: no need to confirm again
                m.ready = true;
            }
        }
    }

    /// After a round: who leaves their slot (to the back of the queue), then the queue fills.
    fn rotate(&mut self, outcome: &Value, max: usize) {
        self.normalize_queue();
        let someone_waits = self.queue.iter().any(|u| self.member(u).map(|m| m.seat.is_some()).unwrap_or(false));
        if self.rotation != "hold" && someone_waits {
            let winners: Vec<usize> = outcome["winners"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect()).unwrap_or_default();
            let rot = self.rotation.clone();
            for m in self.members.iter_mut().filter(|m| m.human()) {
                let Some(s) = m.slot else { continue };
                let leave = match rot.as_str() {
                    // a draw: everyone rotates
                    "winner_stays" => winners.is_empty() || !winners.contains(&s),
                    "everyone_rotates" => true,
                    _ => false,
                };
                if leave {
                    m.slot = None;
                    m.ready = false;
                }
            }
            self.normalize_queue();
        }
        self.fill_from_queue(max);
    }

    /// A lobby in a list, for someone who may (or may not) join it without an invite.
    fn listing(&self, max: usize, may: bool) -> Value {
        let host_name = self.member(&self.host).map(|m| m.name.clone()).unwrap_or_default();
        json!({
            "id": self.id, "game": self.game, "host_name": host_name, "players": self.players(),
            "slots_free": max.saturating_sub(self.players()), "options": self.options, "privacy": self.privacy(),
            "join": self.join, "origin": self.origin.json(), "package": self.package,
            "settings": self.settings, "state": self.state, "status": self.status, "slots_max": max,
            "queue": self.queue.len(), "rotation": self.rotation,
            "tournament": self.tournament.as_ref().map(|t| t.state.clone()),
            "can_join": may && !self.tournament_on(),
            "hosted_by_player": self.hosted.is_some(),
            "can_watch": may && self.settings.get("spectators").and_then(|v| v.as_bool()).unwrap_or(true),
            "access": self.access(), "reach": self.reach, "summary": self.summary,
            "here": self.humans().map(|m| m.name.clone()).collect::<Vec<_>>(),
        })
    }

    /// The game's program, in the words the app uses (never "server"): running, not running,
    /// or hosted by a player.
    fn program(&self) -> &'static str {
        if self.hosted.is_some() {
            "hosted"
        } else if self.state == "playing" || self.held || self.table.is_some() && self.rt.as_ref().map(|c| c.lobby_world).unwrap_or(false) {
            "running"
        } else {
            "not_running"
        }
    }

    /// Who a spectator's / player's text reaches (the talk rule).
    fn can_talk(&self, a: &Member, b: &Member) -> bool {
        let talk = self.settings.get("talk_to_players").and_then(|v| v.as_bool()).unwrap_or(false);
        let a_watch = a.spectator || (self.state == "playing" && a.slot.is_none());
        let b_watch = b.spectator || (self.state == "playing" && b.slot.is_none());
        a_watch == b_watch || talk || self.state != "playing"
    }
}

async fn manifest(state: &Shared, l: &Lobby) -> Value {
    super::manifest_of(state, &l.package, &l.version).await.unwrap_or(Value::Null)
}

async fn push_lobby(state: &Shared, l: &mut Lobby) {
    push_only(state, l).await;
    rt_sync(l);
    speech_sync(state, l);
    links_sync(state, l);
    voice_sync(state, l);
    // a real-time game seated someone mid-match (join_in_progress): they start playing
    if l.rt.is_some() && l.state == "playing" {
        let new: Vec<String> = l.members.iter().filter(|x| x.human() && !x.spectator && x.slot.is_some() && !l.seated.contains(&x.user)).map(|x| x.user.clone()).collect();
        for u in new {
            l.seated.insert(u.clone());
            send_start(state, l, &u).await;
        }
    }
}

/// Everyone gets the lobby (no change to the game server's conns).
async fn push_only(state: &Shared, l: &mut Lobby) {
    l.v += 1;
    let m = manifest(state, l).await;
    let max = slots_max(&m, &l.game);
    l.normalize_queue();
    if l.state != "playing" || l.late_join() {
        l.fill_from_queue(max);
    }
    l.addon_view = addon_view(state, l, &m).await;
    l.summary = settings_summary(&m, l);
    // an extra voice channel stays while someone is in it or its maker is still in the lobby
    // (so they can step into Lobby voice and come back); after that it's gone
    let used: HashSet<String> = l.members.iter().filter_map(|x| x.channel.clone()).collect();
    let here: HashSet<String> = l.members.iter().filter(|m| m.human()).map(|x| x.user.clone()).collect();
    l.channels.retain(|c| used.contains(&c.id) || here.contains(&c.by));
    for mem in l.members.iter().filter(|m| m.human()) {
        send(state, &mem.user, &l.package, json!({ "op": "lobby", "lobby": l.json(&mem.user, max) }));
    }
    // the people in the voice room (or call) it started from see its Join button change
    if let Some(c) = l.origin.call().cloned() {
        let sig = format!("{}|{}|{}|{}|{}", l.join, l.hidden, l.state, l.players(), l.members.len());
        if sig != l.room_sig {
            l.room_sig = sig;
            room_hint(state, &c, &l.package);
        }
    }
}

/// The real-time match's conns follow the lobby: everyone in it is a conn (players with their
/// slot, everyone else watching), away people are away. After a match (not a pre-game world)
/// slots stay as they were until the next one.
fn rt_sync(l: &Lobby) {
    let (Some(c), Some(t)) = (&l.rt, &l.table) else { return };
    let delay = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
    let want: Vec<rt::Want> = l
        .members
        .iter()
        .filter(|m| m.human())
        .map(|m| {
            let slot = if m.spectator { None } else { m.slot };
            let (team, role) = l.team_role(slot);
            rt::Want { user: m.user.clone(), name: m.name.clone(), slot, away: m.offline_since.is_some(), team, role }
        })
        .collect();
    rt::sync(t, delay, &want, l.state != "playing" && !c.lobby_world);
}

/// Speech while the lobby waits (manifest `speech.lobby`): the game server gets `voice_lobby`
/// with the id the next match will have and who's here, again whenever that changes, so it
/// can make lines ahead (players' names). Start creates the match with that id.
fn speech_sync(state: &Shared, l: &mut Lobby) {
    if !l.speech_lobby || l.hosted.is_some() {
        if let Some(m) = l.speech_pre.take() {
            rt::pre_close(&m);
        }
        return;
    }
    if l.state == "playing" {
        return;
    }
    let mid = l.speech_pre.get_or_insert_with(new_id).clone();
    let players: Vec<Value> = l.members.iter().filter(|m| m.human()).map(|m| json!({ "name": m.name, "slot": if m.spectator { None } else { m.slot } })).collect();
    rt::pre_sync(state, &mid, &l.package, &l.version, &l.game, &l.id, l.origin.guild.clone(), json!(players));
}

/// A player-hosted real-time match: each conn is offered a direct link to the host, or told
/// it's relayed (hostlink.rs). Llamble-run matches: nothing (everyone is on this Llamble).
fn links_sync(state: &Shared, l: &Lobby) {
    let (Some(h), Some(t), true) = (&l.hosted, &l.table, l.rt.is_some()) else { return };
    hostlink::sync(state, hostlink::LinkCtx {
        package: l.package.clone(), lobby: l.id.clone(), mid: t.clone(), host: h.host.clone(), guild: l.origin.guild.clone(),
        spectators: l.members.iter().filter(|m| m.spectator).map(|m| m.user.clone()).collect(),
    });
}

/// The referee for this lobby: the host's (player-hosted), or this Llamble's.
async fn referee_for(state: &Shared, l: &Lobby) -> Result<std::sync::Arc<referee::Referee>, String> {
    match l.hosted.as_ref().and_then(|h| h.referee.clone()) {
        Some(r) if r.alive() => Ok(r),
        Some(_) => Err("The host's game isn't running".into()),
        None if l.hosted.is_some() => Err("The host's game isn't running".into()),
        None => referee::get(state, &l.package, &l.version).await,
    }
}

/// Stop the match's server on the host's PC (the lobby closed, or a new host takes over).
fn end_hosted(l: &mut Lobby) {
    if let Some(h) = l.hosted.take() {
        if let Some(n) = h.proc {
            rt::end_hosted(n);
        }
        if let Some(r) = h.referee {
            r.end();
        }
        if let Some(t) = &l.table {
            hostlink::forget(t);
        }
    }
}

/// Who could host this lobby's match: people here on an app that can host (the Windows app),
/// with the game's server build for their computer, and kids only when a parent allows it.
async fn host_candidates(state: &Shared, l: &Lobby, m: &Value) -> Vec<(hosting::Cand, u64)> {
    let mut out = vec![];
    for x in l.members.iter().filter(|x| x.human() && x.offline_since.is_none()) {
        let Some(conn) = hostlink::host_conn(&x.user) else { continue };
        if !hosting::may_host(state, &x.user).await {
            continue;
        }
        let plat = hostlink::platform_of(conn);
        if !host_build(m, &l.game, l.rt.is_some(), &plat) {
            continue;
        }
        out.push((hosting::Cand { user: x.user.clone(), lobby_host: x.user == l.host, rtt: rt::rtt(&x.user), joined: x.joined }, conn));
    }
    out
}

/// Does the package have a server for the host's computer (a coordinated game needs none).
fn host_build(m: &Value, game: &str, realtime: bool, platform: &str) -> bool {
    if hosting::hosting_of(m, game).iter().any(|h| h == "coordinated") && !realtime {
        return true;
    }
    let b = if realtime { rt::dconf(m).map(|d| &d["builds"]) } else { Some(&m["server"]["builds"]) };
    b.and_then(|b| b[platform].as_str()).is_some()
}

/// Where this lobby's next match runs (and whether its links are relay only).
async fn plan_for(state: &Shared, l: &Lobby, m: &Value) -> Result<(hosting::Plan, bool), (String, String)> {
    let (mode, relay_only) = hosting::for_guild(state, l.origin.guild.as_deref()).await;
    let hl = hosting::hosting_of(m, &l.game);
    let can_host = !host_candidates(state, l, m).await.is_empty();
    let plan = hosting::plan(&hosting::Inputs {
        mode: &mode,
        exception: hosting::exception(state, &l.package, &l.game),
        hosting: &hl,
        room: l.rt.is_none() || rt::has_room(&l.package),
        can_host,
        external: hosting::external_server(state, &l.package, &l.game).await,
    })?;
    Ok((plan, relay_only))
}

/// Does the game take a running match over on a new host (manifest `handoff: true`: the
/// server answers `handoff` with its state, sends `checkpoint`s, and resumes from `resume`).
fn supports_handoff(m: &Value, game: &str) -> bool {
    game_of(m, game).and_then(|g| g["handoff"].as_bool()).or(rt::dconf(m).and_then(|d| d["handoff"].as_bool())).unwrap_or(false)
}

/// Get a host ready for the next match: the current one if they still can, else the lobby's
/// host or the best connection. Starts the game's server (or referee) on their PC.
async fn ensure_host(state: &Shared, l: &mut Lobby, m: &Value, kind: &'static str, relay_only: bool, not: &[String]) -> CallResult {
    let cands = host_candidates(state, l, m).await;
    if let Some(h) = &l.hosted {
        let alive = h.proc.and_then(rt::proc_of).is_some() || h.referee.as_ref().map(|r| r.alive()).unwrap_or(false) || (h.kind == "coordinated");
        if alive && h.kind == kind && !h.leaving && !not.contains(&h.host) && cands.iter().any(|(c, _)| c.user == h.host) {
            if let Some(x) = l.hosted.as_mut() {
                x.relay_only = relay_only;
            }
            return Ok(());
        }
    }
    end_hosted(l);
    let list: Vec<hosting::Cand> = cands.iter().map(|(c, _)| c.clone()).collect();
    let Some(host) = hosting::pick_host(&list, not) else { return Err(err("no_host", hosting::NO_HOST)) };
    let conn = cands.iter().find(|(c, _)| c.user == host).map(|(_, n)| *n).unwrap();
    let platform = hostlink::platform_of(conn);
    let link = rt::HostLink { user: host.clone(), conn, lobby: l.id.clone() };
    let start = json!({
        "package": l.package, "version": l.version, "game": l.game, "lobby": l.id, "platform": platform,
        "base": super::host_build_base(state, &host, &l.package, &l.version, &platform),
        "ticket": hostlink::launch_ticket(&l.id, &host),
    });
    let mut h = Hosted { host: host.clone(), kind, proc: None, referee: None, leaving: false, relay_only };
    if kind == "player_hosted" {
        if l.rt.is_some() {
            let p = rt::spawn_hosted(state, &l.package, &l.version, link, start).await.map_err(|e| err("host", &e))?;
            h.proc = Some(p.n);
        } else {
            let r = referee::spawn_hosted(state, &l.package, &l.version, link, start).await.map_err(|e| err("host", &e))?;
            h.referee = Some(r);
        }
    }
    l.hosted = Some(h);
    Ok(())
}

/// Who should hear whom: every lobby has its own voice room (or the call it was started from),
/// and team voice splits it during a game. The voice module routes the calls and game rooms.
fn voice_sync(state: &Shared, l: &Lobby) {
    if l.voice.in_game == "unchanged" && !crate::voice_server::enabled(state) {
        return;
    }
    // tournaments always use team voice, and require it
    let tournament = l.rotation == "tournament";
    let team_voice = tournament || l.settings.get("team_voice").and_then(|v| v.as_bool()).unwrap_or(false);
    // the host's "Team voice required": people in the call move to their team rooms too (they
    // were told before joining); otherwise their call stays their voice
    let required = team_voice && (tournament || l.settings.get("team_voice_required").and_then(|v| v.as_bool()).unwrap_or(false));
    let hear = spectators_hear(l);
    // a competitive game: only spectators the host trusts may listen to a team
    let may_listen = |u: &str| !(l.competitive || l.rotation == "tournament") || l.listeners.contains(u);
    let members: Vec<voice::Who> = l
        .members
        .iter()
        .filter(|m| m.human())
        .map(|m| {
            let player = !m.spectator && m.slot.is_some();
            let dead = l.state == "playing" && player && m.slot.map(|s| l.dead.contains(&s)).unwrap_or(false);
            let listen = if !player && hear == "teams" && may_listen(&m.user) { m.listen_team.filter(|t| l.teams.as_ref().map(|c| *t < c.count_max).unwrap_or(false)) } else { None };
            // an extra voice channel (never for someone holding a seat in a match)
            let channel = m.channel.clone().filter(|_| !(l.state == "playing" && player));
            voice::Who { user: m.user.clone(), name: m.name.clone(), team: l.team_of_member(m), player, dead, moved: m.moved || channel.is_some(), stay: m.stay_call, guest: false, here: m.offline_since.is_none(), listen, channel }
        })
        .chain(l.followers.iter().filter(|u| !l.members.iter().any(|m| &m.user == *u)).map(|u| voice::Who { user: u.clone(), name: String::new(), team: None, player: false, dead: false, moved: true, stay: false, guest: true, here: true, listen: None, channel: None }))
        .collect();
    let dead_voice = l.settings.get("dead_voice").and_then(|v| v.as_str()).filter(|d| l.voice.dead_options.iter().any(|x| x == d)).unwrap_or(&l.voice.dead).to_string();
    voice::update(
        state,
        voice::View {
            lobby: l.id.clone(),
            package: l.package.clone(),
            host: l.host.clone(),
            origin: l.origin.call().cloned(),
            private_call: matches!(l.origin.kind.as_str(), "dm" | "party"),
            playing: l.state == "playing",
            team_voice,
            required,
            dead_voice,
            spectators_hear: hear,
            talk_to_players: l.settings.get("talk_to_players").and_then(|v| v.as_bool()).unwrap_or(false),
            conf: l.voice.clone(),
            members,
        },
    );
}

/// What spectators hear during a match: "spectators" (each other), "lobby" (the lobby's
/// voice) or "teams" (a team they pick, listen-only).
fn spectators_hear(l: &Lobby) -> String {
    let h = l.settings.get("spectators_hear").and_then(|v| v.as_str()).unwrap_or("spectators");
    if h == "teams" && l.voice.in_game != "team" {
        return "spectators".into();
    }
    h.to_string()
}

/// `voice_state` from a referee: one `{slot, state}` or a list of them. A missing slot means
/// everyone (a new round). States other than alive / dead are ignored.
fn voice_changes(v: &Value) -> Vec<(Option<usize>, bool)> {
    let one = |x: &Value| -> Option<(Option<usize>, bool)> {
        let dead = match x["state"].as_str()? {
            "dead" => true,
            "alive" => false,
            _ => return None,
        };
        Some((x["slot"].as_u64().map(|s| s as usize), dead))
    };
    match v {
        Value::Array(a) => a.iter().take(64).filter_map(one).collect(),
        Value::Object(_) => one(v).into_iter().collect(),
        _ => vec![],
    }
}

/// Players out of (or back in) the match: their voice moves per the host's `dead_voice`.
/// Only during a match and only for slots someone plays.
fn life_state(state: &Shared, l: &mut Lobby, changes: &[(Option<usize>, bool)]) {
    if l.state != "playing" || changes.is_empty() {
        return;
    }
    let played: HashSet<usize> = l.members.iter().filter(|m| !m.spectator).filter_map(|m| m.slot).collect();
    let before = l.dead.clone();
    for (slot, dead) in changes {
        match (slot, dead) {
            (None, false) => l.dead.clear(),
            (None, true) => l.dead = played.clone(),
            (Some(s), true) if played.contains(s) => {
                l.dead.insert(*s);
            }
            (Some(s), false) => {
                l.dead.remove(s);
            }
            _ => {}
        }
    }
    if l.dead != before {
        voice_sync(state, l);
    }
}

// ---------------------------------------------------------------- add-ons

/// Pool seats each match in progress takes from each add-on's pool: lobby -> add-on -> seats.
/// A match's seats go back when it ends (the ticker forgets matches that aren't playing).
/// Lobbies playing at the last tick (a match that ended there has the store asked again).
static PLAYING: Lazy<std::sync::Mutex<HashSet<String>>> = Lazy::new(Default::default);

static ADDON_USED: Lazy<std::sync::Mutex<HashMap<String, HashMap<String, usize>>>> = Lazy::new(Default::default);

/// Add-ons on in a new lobby: the ones that come with the base game (when installed here).
async fn default_addons(state: &Shared, package: &str, m: &Value) -> Vec<String> {
    let inc = super::licenses::included(state, package, m).await;
    super::installed_addons(state, package).await.into_iter().map(|(id, _, _)| id).filter(|id| inc.contains(id)).collect()
}

/// How one person is covered for an add-on: "free", "included", "owns" or None (needs a pool seat).
async fn addon_cover(state: &Shared, base: &str, base_m: &Value, addon: &str, am: &Value, uid: &str) -> Option<&'static str> {
    if is_free(am) {
        return Some("free");
    }
    if super::licenses::included(state, base, base_m).await.iter().any(|x| x == addon) {
        return Some("included");
    }
    if super::licenses::owns(state, addon, uid).await {
        return Some("owns");
    }
    None
}

/// Free seats in an add-on's pool right now (other matches' seats taken out).
async fn addon_free(state: &Shared, addon: &str, but: &str) -> i64 {
    let pool = super::licenses::addon_pool(state, addon).await;
    let used: usize = ADDON_USED.lock().unwrap().iter().filter(|(l, _)| l.as_str() != but).map(|(_, m)| m.get(addon).copied().unwrap_or(0)).sum();
    pool - used as i64
}

/// Who plays this match (people in slots).
fn match_players(l: &Lobby) -> Vec<(String, String)> {
    l.members.iter().filter(|x| x.human() && !x.spectator && x.slot.is_some()).map(|x| (x.user.clone(), x.name.clone())).collect()
}

/// The lobby's add-ons as it shows them: every add-on here for this game, on or off, and for
/// the ones that are on, whether everyone playing is covered (and if not, why).
async fn addon_view(state: &Shared, l: &Lobby, m: &Value) -> Value {
    let mut out = vec![];
    let players = match_players(l);
    for (id, _, am) in super::installed_addons(state, &l.package).await {
        if !super::licenses::accepts(m, &am) {
            continue;
        }
        let mut need = vec![];
        for (u, n) in &players {
            if addon_cover(state, &l.package, m, &id, &am, u).await.is_none() {
                need.push(n.clone());
            }
        }
        // everyone here who has it without a seat from the pool (their own, included, free)
        let mut owners = vec![];
        for x in l.members.iter().filter(|x| x.human()) {
            if addon_cover(state, &l.package, m, &id, &am, &x.user).await.is_some() {
                owners.push(x.user.clone());
            }
        }
        let free = addon_free(state, &id, &l.id).await;
        let short = (need.len() as i64 - free).max(0);
        let included = super::licenses::included(state, &l.package, m).await.contains(&id);
        let provides = &am["provides"];
        out.push(json!({
            "id": id, "name": am["name"], "on": l.addons.contains(&id), "included": included, "free": is_free(&am),
            "kind": if provides["games"].is_array() { "games" } else { "content" }, "provides": provides,
            "games": provides["games"].as_array().map(|g| g.iter().map(|x| json!({ "id": x["id"], "name": x["name"] })).collect::<Vec<_>>()).unwrap_or_default(),
            // pool seats the players without their own copy need, and how many are free
            "need": need.len(), "pool_free": free.max(0), "short": short, "ready": short == 0,
            "uncovered": if short > 0 { json!(need) } else { json!([]) }, "owners": owners,
            "why": if short > 0 { json!(format!("{short} more {} needed", if short == 1 { "seat" } else { "seats" })) } else { Value::Null },
        }));
    }
    json!(out)
}

/// The add-ons on for this match, and the pool seats they take: an add-on is on only if every
/// player is covered (owns it, it's free or included, or a pool seat is free now). Not enough
/// seats: the start is refused, saying so (play without it, fewer players, or wait).
async fn addons_for_match(state: &Shared, l: &Lobby, m: &Value) -> Result<HashMap<String, usize>, (String, String)> {
    let mut take = HashMap::new();
    let installed = super::installed_addons(state, &l.package).await;
    for id in &l.addons {
        let Some((_, _, am)) = installed.iter().find(|(x, _, _)| x == id) else { continue };
        let mut need = 0usize;
        for (u, _) in match_players(l) {
            if addon_cover(state, &l.package, m, id, am, &u).await.is_none() {
                need += 1;
            }
        }
        let free = addon_free(state, id, &l.id).await;
        if need as i64 > free {
            let short = need as i64 - free.max(0);
            let name = am["name"].as_str().unwrap_or(id);
            return Err(err(
                "addon_seats",
                &format!("Not enough seats for {name}: {short} more needed. Play without it, with fewer players, or wait (anyone can buy or lend more)."),
            ));
        }
        take.insert(id.clone(), need);
    }
    Ok(take)
}

fn take_addon_seats(l: &mut Lobby, take: HashMap<String, usize>) {
    let mut ids: Vec<String> = take.keys().cloned().collect();
    ids.sort();
    l.addons_active = ids;
    ADDON_USED.lock().unwrap().insert(l.id.clone(), take);
}

/// The match's add-ons for its referee or game server: id, version, and where its files are
/// (server-only content ships only to the game server).
async fn addons_payload(state: &Shared, l: &Lobby) -> Value {
    let mut out = vec![];
    for (id, v, am) in super::installed_addons(state, &l.package).await {
        if l.addons_active.contains(&id) {
            out.push(json!({ "id": id, "version": v, "provides": am["provides"], "dir": super::package_dir(state, &id, &v).join("files").to_string_lossy() }));
        }
    }
    json!(out)
}

/// Is this add-on on in a match this person is in (their client may load its files)?
pub async fn addon_in_my_match(uid: &str, addon: &str) -> bool {
    let g = G.lock().await;
    g.by_user.get(uid).and_then(|id| g.lobbies.get(id)).map(|l| l.addons_active.iter().any(|a| a == addon) || l.addons.iter().any(|a| a == addon)).unwrap_or(false)
}

// ---------------------------------------------------------------- seats

/// Seats in the shared line (reserved seats are never in it).
async fn instance_seats(state: &Shared, package: &str) -> i64 {
    super::licenses::shared_seats(state, package).await
}

/// Your own license for a package (not yet accepted by the instance): (id, minimum seats).
/// It works for you plus guests in your lobby, up to the game's minimum seats.
async fn personal(state: &Shared, package: &str, uid: &str) -> Option<(String, i64)> {
    sqlx::query_as("SELECT id, min_seats FROM game_licenses WHERE package_id = ? AND owner_kind = 'user' AND owner_id = ? AND (lent_to IS NULL OR lent_to = 'offered') ORDER BY min_seats DESC LIMIT 1")
        .bind(package)
        .bind(uid)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
}

async fn has_personal(state: &Shared, package: &str, uid: &str) -> bool {
    personal(state, package, uid).await.is_some()
}

fn instance_used(g: &Games, package: &str) -> i64 {
    let held = g.lobbies.values().filter(|l| l.package == package).flat_map(|l| l.members.iter()).filter(|m| m.seat.as_deref() == Some("instance")).count() as i64;
    let reserved = g.waiting.get(package).map(|q| q.iter().filter(|w| w.offer_kind.as_deref() == Some("instance")).count() as i64).unwrap_or(0);
    held + reserved
}

/// Who holds a reserved seat ("reserved:<lid>:<uid>" by its person, "borrowed:<lid>:<uid>"
/// by someone else while its person is idle), if anyone.
fn reserved_holder(g: &Games, package: &str, lid: &str, person: &str) -> Option<(String, String)> {
    let a = format!("reserved:{lid}:{person}");
    let b = format!("borrowed:{lid}:{person}");
    let held = g
        .lobbies
        .values()
        .filter(|l| l.package == package)
        .flat_map(|l| l.members.iter().map(move |m| (l, m)))
        .find(|(_, m)| m.seat.as_deref() == Some(a.as_str()) || m.seat.as_deref() == Some(b.as_str()))
        .map(|(l, m)| (l.id.clone(), m.user.clone()));
    // offered to someone in line (kept for them meanwhile)
    held.or_else(|| {
        g.waiting.get(package)?.iter().find(|w| w.offer_kind.as_deref() == Some(a.as_str()) || w.offer_kind.as_deref() == Some(b.as_str())).map(|w| (String::new(), w.user.clone()))
    })
}

/// Is this member in the middle of a match (playing in a slot, or in a running tournament)?
/// Seats are never taken from someone mid-game.
fn mid_game(l: &Lobby, m: &Member) -> bool {
    (l.state == "playing" && m.slot.is_some() && !m.spectator) || l.tournament_on()
}

/// An idle reserved seat others may use (its pack owner turned on idle sharing).
async fn borrowable(state: &Shared, g: &Games, package: &str, uid: &str) -> Option<String> {
    for l in super::licenses::lends(state, package).await {
        if !l.share_idle {
            continue;
        }
        for person in l.reserved_seats() {
            // idle: its person isn't in a lobby of this game (or plays there on their own copy)
            let on_copy = g.by_user.get(&person).and_then(|id| g.lobbies.get(id)).and_then(|x| x.member(&person)).and_then(|x| x.seat.as_deref()).map(|s| s.starts_with("personal:")).unwrap_or(false);
            let here = !on_copy
                && (g.by_user.get(&person).and_then(|id| g.lobbies.get(id)).map(|x| x.package == package).unwrap_or(false)
                    || g.waiting.get(package).map(|q| q.iter().any(|w| w.user == person)).unwrap_or(false));
            if person == uid || here {
                continue;
            }
            if reserved_holder(g, package, &l.id, &person).is_none() {
                return Some(format!("borrowed:{}:{person}", l.id));
            }
        }
    }
    None
}

/// A seat for this person, if one is free: their own copy first (a reserved seat stays free for
/// others while its person plays on their own copy), then a seat reserved for them, then a
/// shared seat, then an idle reserved seat someone shares, then a guest seat on the license of
/// someone in the same lobby.
async fn acquire(state: &Shared, g: &mut Games, package: &str, m: &Value, uid: &str, lobby: Option<&str>) -> Option<String> {
    if is_free(m) {
        return Some("free".into());
    }
    // their own copy (played from the store on their device, the store checked it's theirs)
    if super::own_copy(state, package, uid).await.is_some() && super::active(state, package).await.is_none() {
        return Some(format!("own:{uid}"));
    }
    if let Some((lid, _)) = personal(state, package, uid).await {
        let mine = format!("personal:{lid}");
        let in_use = g.lobbies.values().flat_map(|l| l.members.iter()).any(|x| x.seat.as_deref() == Some(mine.as_str()));
        if !in_use {
            // a seat offered to them from the line goes back to it
            if let Some(q) = g.waiting.get_mut(package) {
                q.retain(|w| w.user != uid);
            }
            return Some(mine);
        }
    }
    // their own reserved seat (the pack owner named them); someone borrowing it gives it back
    // now unless they're mid-game (then at the end of their match)
    if let Some(lid) = super::licenses::reserved_for(state, package, uid).await {
        match reserved_holder(g, package, &lid, uid) {
            None => return Some(format!("reserved:{lid}:{uid}")),
            Some((blid, borrower)) if borrower != uid => {
                let busy = g.lobbies.get(&blid).and_then(|l| l.member(&borrower).map(|m| mid_game(l, m))).unwrap_or(true);
                if !busy {
                    take_seat(state, g, &blid, &borrower, "The person this reserved seat belongs to is back").await;
                    return Some(format!("reserved:{lid}:{uid}"));
                }
            }
            _ => {}
        }
    }
    // a seat offered to them from the line
    if let Some(q) = g.waiting.get_mut(package) {
        if let Some(i) = q.iter().position(|w| w.user == uid && w.offer_kind.is_some()) {
            let w = q.remove(i).unwrap();
            return w.offer_kind;
        }
    }
    if instance_used(g, package) < instance_seats(state, package).await {
        return Some("instance".into());
    }
    if let Some(b) = borrowable(state, g, package, uid).await {
        return Some(b);
    }
    // a guest on a license someone in this lobby owns (board games: they and one other)
    if let Some(l) = lobby.and_then(|id| g.lobbies.get(id)) {
        let owners: Vec<String> = l.members.iter().filter(|x| x.human() && x.user != uid).map(|x| x.user.clone()).collect();
        for o in owners {
            if let Some((lid, min)) = personal(state, package, &o).await {
                let guest = format!("guest:{lid}");
                let guests = g.lobbies.values().flat_map(|l| l.members.iter()).filter(|m| m.seat.as_deref() == Some(guest.as_str())).count() as i64;
                if guests < min - 1 {
                    return Some(guest);
                }
            }
        }
    }
    None
}

/// Someone's seat ends (not mid-game): out of their slot, into the line.
async fn take_seat(state: &Shared, g: &mut Games, lid: &str, uid: &str, why: &str) {
    let Some(l) = g.lobbies.get_mut(lid) else { return };
    let package = l.package.clone();
    let Some(mem) = l.member_mut(uid) else { return };
    mem.seat = None;
    mem.waiting = true;
    mem.slot = None;
    mem.ready = false;
    send(state, uid, &package, json!({ "op": "notice", "code": "seat_ended", "text": why }));
    push_lobby(state, l).await;
    enqueue(state, g, &package, uid, Some(lid.to_string()));
}

/// Seats that no longer exist end at the end of the match, never mid-game: seats on a revoked
/// or taken-back license, shared seats over what's lent now, reserved seats no longer reserved,
/// borrowed seats whose person wants them back (or idle sharing turned off). Then a revoked
/// license nobody plays on any more is reported free to the store.
async fn settle(state: &Shared, g: &mut Games, package: &str) {
    let m = match super::active(state, package).await {
        Some((_, m)) => m,
        None => return,
    };
    if is_free(&m) {
        return;
    }
    let holders: Vec<(String, String, String, bool, i64)> = g
        .lobbies
        .values()
        .filter(|l| l.package == package)
        .flat_map(|l| l.members.iter().filter(|x| x.human()).map(move |x| (l, x)))
        .filter_map(|(l, x)| x.seat.clone().map(|s| (l.id.clone(), x.user.clone(), s, mid_game(l, x), x.joined)))
        .collect();
    let mut drop: Vec<(String, String, &'static str)> = vec![];
    // waiting people whose reserved seat someone borrowed
    let mut waiting_people: HashSet<String> = g.lobbies.values().filter(|l| l.package == package).flat_map(|l| l.members.iter()).filter(|x| x.waiting && !x.spectator).map(|x| x.user.clone()).collect();
    waiting_people.extend(g.waiting.get(package).map(|q| q.iter().map(|w| w.user.clone()).collect::<Vec<_>>()).unwrap_or_default());
    for (lid, uid, seat, busy, _) in &holders {
        if *busy {
            continue;
        }
        let parts: Vec<&str> = seat.splitn(3, ':').collect();
        let gone = match parts.as_slice() {
            ["reserved", l, p] => !super::licenses::reserved_valid(state, package, l, p, false).await,
            ["borrowed", l, p] => !super::licenses::reserved_valid(state, package, l, p, true).await || waiting_people.contains(*p),
            ["personal", l] | ["guest", l] => !super::licenses::license_ok(state, l).await,
            _ => false,
        };
        if gone {
            let why = if seat.starts_with("borrowed") { "The reserved seat you were using went back to its person" } else { "The seat you were using was taken back" };
            drop.push((lid.clone(), uid.clone(), why));
        }
    }
    // more shared seats held than lent now: the newest holders who aren't mid-game go first
    let total = instance_seats(state, package).await;
    let mut shared: Vec<&(String, String, String, bool, i64)> = holders.iter().filter(|h| h.2 == "instance").collect();
    let mut over = shared.len() as i64 - total;
    shared.sort_by_key(|h| -h.4);
    for h in shared {
        if over <= 0 {
            break;
        }
        if !h.3 {
            drop.push((h.0.clone(), h.1.clone(), "The seat you were using was taken back"));
            over -= 1;
        }
    }
    for (lid, uid, why) in drop {
        take_seat(state, g, &lid, &uid, why).await;
        // another seat may be free for them right away
        let mf = m.clone();
        if let Some(seat) = acquire(state, g, package, &mf, &uid, Some(&lid)).await {
            dequeue(g, &uid);
            seat_waiter(state, g, package, &uid, &seat).await;
        }
    }
    offer_seats(state, g, package).await;
    // seats the store asked back (moved, taken back, revoked) that no match uses any more:
    // release them
    let held_shared = instance_used(g, package);
    if held_shared <= total {
        for l in super::licenses::giving_back(state, package).await {
            let prefix = format!(":{}:", l.id);
            let holders = g.lobbies.values().flat_map(|x| x.members.iter()).filter(|x| x.seat.as_deref().map(|s| s.contains(&prefix)).unwrap_or(false)).count();
            if holders <= l.reserved_seats().len() {
                super::account::queue_release(&l.id);
            }
        }
    }
}

fn enqueue(state: &Shared, g: &mut Games, package: &str, uid: &str, lobby: Option<String>) {
    let q = g.waiting.entry(package.to_string()).or_default();
    if !q.iter().any(|w| w.user == uid) {
        q.push_back(Wait { user: uid.to_string(), lobby, offered_until: None, offer_kind: None });
    }
    let pos = q.iter().position(|w| w.user == uid).unwrap_or(0) + 1;
    send(state, uid, package, json!({ "op": "seat", "state": "waiting", "position": pos }));
}

fn dequeue(g: &mut Games, uid: &str) {
    for q in g.waiting.values_mut() {
        q.retain(|w| w.user != uid);
    }
}

/// Seats may have freed up: hand them to the line.
async fn offer_seats(state: &Shared, g: &mut Games, package: &str) {
    let m = match super::active(state, package).await {
        Some((_, m)) => m,
        None => return,
    };
    if is_free(&m) {
        // free games: everyone in line just gets in
        let q: Vec<Wait> = g.waiting.remove(package).map(|q| q.into_iter().collect()).unwrap_or_default();
        for w in q {
            seat_waiter(state, g, package, &w.user, "free").await;
        }
        return;
    }
    // people in line whose reserved seat is free, or who can use an idle reserved seat
    let line: Vec<(String, bool)> = g.waiting.get(package).map(|q| q.iter().filter(|w| w.offer_kind.is_none()).map(|w| (w.user.clone(), w.lobby.is_some())).collect()).unwrap_or_default();
    for (u, in_lobby) in line {
        let mut seat = None;
        if let Some(lid) = super::licenses::reserved_for(state, package, &u).await {
            if reserved_holder(g, package, &lid, &u).is_none() {
                seat = Some(format!("reserved:{lid}:{u}"));
            }
        }
        if seat.is_none() && instance_used(g, package) >= instance_seats(state, package).await {
            seat = borrowable(state, g, package, &u).await;
        }
        if let Some(seat) = seat {
            if in_lobby {
                dequeue(g, &u);
                seat_waiter(state, g, package, &u, &seat).await;
            } else if let Some(w) = g.waiting.get_mut(package).and_then(|q| q.iter_mut().find(|w| w.user == u)) {
                // not in a lobby yet: offered (kept for them) until they host or join
                w.offer_kind = Some(seat);
                w.offered_until = Some(now_ms() + OFFER_MS);
                send(state, &u, package, json!({ "op": "seat", "state": "offered", "countdown": OFFER_MS / 1000 }));
            }
        }
    }
    let auto = state.s().game_waitlist_autojoin;
    loop {
        let total = instance_seats(state, package).await;
        if instance_used(g, package) >= total {
            break;
        }
        let Some(q) = g.waiting.get_mut(package) else { break };
        let Some(i) = q.iter().position(|w| w.offer_kind.is_none()) else { break };
        let others_behind = q.len() > i + 1;
        if auto && q[i].lobby.is_some() {
            let w = q.remove(i).unwrap();
            seat_waiter(state, g, package, &w.user, "instance").await;
        } else {
            let w = &mut q[i];
            w.offer_kind = Some("instance".into());
            // a countdown only when others are waiting behind them
            w.offered_until = if others_behind { Some(now_ms() + OFFER_MS) } else { None };
            let msg = json!({ "op": "seat", "state": "offered", "countdown": if others_behind { OFFER_MS / 1000 } else { 0 } });
            send(state, &w.user.clone(), package, msg);
        }
    }
    // tell the rest where they are in line
    if let Some(q) = g.waiting.get(package) {
        for (i, w) in q.iter().enumerate() {
            if w.offer_kind.is_none() {
                send(state, &w.user, package, json!({ "op": "seat", "state": "waiting", "position": i + 1 }));
            }
        }
    }
}

/// A waiting lobby member gets their seat (and a free slot, if the lobby is open).
async fn seat_waiter(state: &Shared, g: &mut Games, package: &str, uid: &str, kind: &str) {
    let Some(lid) = g.by_user.get(uid).cloned() else { return };
    let Some(l) = g.lobbies.get_mut(&lid) else { return };
    let m = manifest(state, l).await;
    let max = slots_max(&m, &l.game);
    let free = if l.state != "playing" { l.free_slot(max) } else { None };
    if let Some(mem) = l.member_mut(uid) {
        mem.seat = Some(kind.to_string());
        mem.waiting = false;
        if mem.slot.is_none() {
            mem.slot = free;
        }
    }
    send(state, uid, package, json!({ "op": "seat", "state": "held" }));
    push_lobby(state, l).await;
}

pub async fn seats_changed(state: &Shared, package: &str) {
    let mut g = G.lock().await;
    offer_seats(state, &mut g, package).await;
    settle(state, &mut g, package).await;
}

/// Would taking this lend away now take a seat from someone? (Its shared seats are more than
/// the idle ones, or someone holds one of its reserved seats.)
pub async fn lend_in_use(state: &Shared, package: &str, lid: &str) -> bool {
    let g = G.lock().await;
    let Some(l) = super::licenses::lends(state, package).await.into_iter().find(|l| l.id == lid) else { return false };
    let prefix = format!(":{lid}:");
    if g.lobbies.values().flat_map(|x| x.members.iter()).any(|x| x.seat.as_deref().map(|s| s.contains(&prefix)).unwrap_or(false)) {
        return true;
    }
    let idle = (instance_seats(state, package).await - instance_used(&g, package)).max(0);
    l.shared().min(super::licenses::UNLIMITED_SEATS) > idle && instance_used(&g, package) > 0
}

pub async fn seat_summary(state: &Shared, package: &str, m: &Value, uid: &str) -> Value {
    if is_free(m) {
        return json!({ "free": true });
    }
    let g = G.lock().await;
    let total = instance_seats(state, package).await;
    let used = instance_used(&g, package);
    // reserved seats (not in the shared line), and each lend's seats here, for the game hub
    let lends = super::licenses::lends(state, package).await;
    let mut lent = vec![];
    let mut reserved = 0;
    let mut reserved_used = 0;
    let mut idle_shared = 0;
    for l in &lends {
        let rs = l.reserved_seats();
        reserved += rs.len() as i64;
        for p in &rs {
            if reserved_holder(&g, package, &l.id, p).is_some() {
                reserved_used += 1;
            } else if l.share_idle {
                idle_shared += 1;
            }
        }
        let name: String = sqlx::query_scalar("SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE id = ?").bind(&l.owner).fetch_optional(&state.db).await.ok().flatten().unwrap_or_default();
        lent.push(json!({ "license": l.id, "owner_name": name, "seats": if l.unlimited { Value::Null } else { json!(l.seats) }, "unlimited": l.unlimited, "reserved": rs.len(), "share_idle": l.share_idle, "mine": l.owner == uid }));
    }
    let my_reserved = lends.iter().any(|l| l.reserved_seats().iter().any(|u| u == uid));
    json!({
        "free": false, "total": total, "used": used, "open": (total - used).max(0), "personal": has_personal(state, package, uid).await,
        "reserved": reserved, "reserved_used": reserved_used, "idle_shared": idle_shared, "my_reserved": my_reserved, "lends": lent,
    })
}

pub async fn activity(package: &str) -> (usize, usize) {
    let g = G.lock().await;
    let ls: Vec<&Lobby> = g.lobbies.values().filter(|l| l.package == package).collect();
    let playing = ls.iter().filter(|l| l.state == "playing").map(|l| l.humans().filter(|m| m.slot.is_some()).count()).sum();
    (playing, ls.len())
}

pub async fn lobby_of(uid: &str) -> Value {
    let g = G.lock().await;
    match g.by_user.get(uid).and_then(|id| g.lobbies.get(id)) {
        Some(l) => json!({ "id": l.id, "package": l.package, "version": l.version, "game": l.game, "state": l.state }),
        None => Value::Null,
    }
}

/// The lobby as the app's lobby space shows it (members, invited people, and people who may join).
pub async fn lobby_for(state: &Shared, id: &str, auth: &AuthUser) -> Option<Value> {
    let g = G.lock().await;
    let l = g.lobbies.get(id)?;
    if join_refusal(state, l, &auth.id, auth.is_kid).await.is_some() {
        return None;
    }
    Some(l.json(&auth.id, 0))
}

/// Lobbies someone may join or watch (every game here), optionally only those started from a
/// call or voice room: its Join buttons. Their own lobby is marked `mine`.
pub async fn lobbies_for(state: &Shared, auth: &AuthUser, channel: Option<&str>, adult: bool) -> Vec<Value> {
    let g = G.lock().await;
    let mut out = vec![];
    let mut ls: Vec<&Lobby> = g.lobbies.values().filter(|l| channel.map(|c| l.origin.channel.as_deref() == Some(c)).unwrap_or(true)).collect();
    ls.sort_by_key(|l| l.members.first().map(|m| m.joined).unwrap_or(0));
    for l in ls {
        if let Some(gi) = super::manifest_of(state, &l.package, &l.version).await {
            if let Some(mut v) = visible(state, l, &auth.id, auth.is_kid, &gi, adult).await {
                v["mine"] = json!(l.member(&auth.id).is_some());
                v["game_name"] = game_of(&gi, &l.game).and_then(|x| x["name"].as_str()).map(|x| json!(x)).unwrap_or(Value::Null);
                out.push(v);
            }
        }
    }
    out
}

/// A lobby as someone sees it in a list, or None when it isn't listed for them. Every lobby on
/// this Llamble shows, so people know what's going and can try to play (joining still goes by
/// its rule: "Ask to join" when they may not). Not listed: hidden ones (on the host's own copy),
/// games above their rating limit, a server that banned them, and Adults only games unless
/// they turned those on. Where it started stays private: a party's name only for its members,
/// a server's (and its room's) only for people who see them.
async fn visible(state: &Shared, l: &Lobby, uid: &str, is_kid: bool, m: &Value, adult: bool) -> Option<Value> {
    let inside = l.member(uid).is_some() || l.invited.contains(uid);
    if l.hidden && !inside {
        return None;
    }
    let gi = game_of(m, &l.game).cloned().unwrap_or(Value::Null);
    if !super::rating_allowed(state, uid, &gi).await {
        return None;
    }
    if super::rating_of(&gi) == "ao" && !adult && !inside {
        return None;
    }
    let refusal = join_refusal(state, l, uid, is_kid).await;
    if refusal.as_ref().map(|e| e.0 == "banned" || e.0 == "restricted").unwrap_or(false) {
        return None;
    }
    let may = refusal.is_none();
    let mut v = l.listing(slots_max(m, &l.game), may);
    v["can_ask"] = json!(!may && !l.tournament_on());
    v["rating"] = json!(super::rating_of(&gi));
    v["genres"] = gi["genres"].clone();
    if !inside {
        let shown = match (l.origin.kind.as_str(), l.origin.channel.as_deref()) {
            ("party", Some(c)) => dm_member(state, c, uid).await,
            ("dm", _) => false,
            _ => sees_origin(state, &l.origin, uid).await,
        };
        if !shown {
            v["origin"] = json!({ "kind": "private" });
        }
    }
    Some(v)
}

// ---------------------------------------------------------------- membership

/// Out of whatever lobby they're in (resigning a game in progress), seat freed, host passed on.
async fn remove_member(state: &Shared, g: &mut Games, uid: &str, reason: Option<(&str, &str)>) {
    dequeue(g, uid);
    let Some(lid) = g.by_user.remove(uid) else { return };
    let Some(mut l) = g.lobbies.remove(&lid) else { return };
    let Some(idx) = l.members.iter().position(|m| m.user == uid) else {
        g.lobbies.insert(lid, l);
        return;
    };
    let gone = l.members.remove(idx);
    // a player leaving a game in progress resigns it (a real-time game's server just hears
    // that they left)
    if let (Some(t), true) = (&l.table, l.rt.is_some()) {
        rt::leave(t, uid, if reason.is_some() { "kicked" } else { "left" });
    }
    if l.state == "playing" && l.rt.is_none() {
        if let (Some(slot), Some(table)) = (gone.slot, l.table.clone()) {
            if let Ok(r) = referee_for(state, &l).await {
                let resp = r.call(json!({ "op": "apply", "table": table, "seat": slot, "action": { "type": "resign" }, "with_views": true })).await;
                if resp["ok"].as_bool() == Some(true) {
                    distribute(state, &mut l, &resp).await;
                }
            }
        }
    }
    if let Some((by, why)) = reason {
        send(state, uid, &l.package, json!({ "op": "kicked", "by": by, "reason": why }));
    }
    let package = l.package.clone();
    if l.humans().next().is_none() {
        // last person out: the lobby closes
        if let Some(t) = &l.table {
            if l.rt.is_some() {
                rt::close(t);
            } else if let Ok(r) = referee_for(state, &l).await {
                r.call(json!({ "op": "close", "table": t })).await;
            }
        }
        end_hosted(&mut l);
        if let Some(m) = l.speech_pre.take() {
            rt::pre_close(&m);
        }
        crate::tts::games::lobby_closed(&l.id);
        if l.held {
            rt::unhold(&l.package, &l.version);
        }
        if let Some(t) = &l.table {
            blobs::drop_session(state, t).await;
        }
        voice::closed(state, &l.id);
        if let Some(c) = l.origin.call() {
            room_hint(state, c, &l.package);
        }
    } else {
        if l.host == uid {
            // the host role passes to the next person: players first, in join order
            let mut hs: Vec<&Member> = l.humans().collect();
            hs.sort_by_key(|m| (m.spectator, m.joined));
            if let Some(n) = hs.first() {
                l.host = n.user.clone();
            }
            let host = l.host.clone();
            if let Some(h) = l.member_mut(&host) {
                h.ready = true;
            }
        }
        // the player hosting the match left: hand it to someone else, or end it cleanly
        if l.hosted.as_ref().map(|h| h.host == uid).unwrap_or(false) {
            host_left(state, &mut l, uid, gone.slot).await;
        }
        // nobody left to play against in a game in progress: it's over (the referee said so)
        push_lobby(state, &mut l).await;
        g.lobbies.insert(lid, l);
    }
    if gone.seat.is_some() {
        offer_seats(state, g, &package).await;
    }
}

/// Into a lobby: a seat if one's free (or in line), a free slot if the lobby is open.
async fn add_member(state: &Shared, g: &mut Games, l_id: &str, uid: &str, spectator: bool) -> CallResult {
    let (package, game, version) = {
        let l = g.lobbies.get(l_id).ok_or(err("not_found", "That lobby is gone"))?;
        (l.package.clone(), l.game.clone(), l.version.clone())
    };
    let m = super::manifest_of(state, &package, &version).await.unwrap_or(Value::Null);
    if spectator {
        let l = g.lobbies.get(l_id).unwrap();
        if !l.settings.get("spectators").and_then(|v| v.as_bool()).unwrap_or(true) {
            return Err(err("no_spectators", "This lobby doesn't allow spectators"));
        }
    }
    // nobody joins a tournament once it's on: they watch (holding a seat, sitting out)
    let in_tournament = g.lobbies.get(l_id).map(|l| l.tournament_on()).unwrap_or(false);
    let seat = if spectator { None } else { acquire(state, g, &package, &m, uid, Some(l_id)).await };
    let name = display_name(state, uid).await;
    let l = g.lobbies.get_mut(l_id).unwrap();
    let max = slots_max(&m, &game);
    let mut slot = if !spectator && seat.is_some() && (l.state != "playing" || l.late_join()) { l.free_slot(max) } else { None };
    // a match running with add-ons: someone not covered for one may watch, not play
    if slot.is_some() && l.state == "playing" && !l.addons_active.is_empty() {
        let (actives, lid_) = (l.addons_active.clone(), l.id.clone());
        let installed = super::installed_addons(state, &package).await;
        let mut pool = vec![];
        for a in actives {
            let Some((_, _, am)) = installed.iter().find(|(x, _, _)| *x == a) else { continue };
            if addon_cover(state, &package, &m, &a, am, uid).await.is_none() {
                let mine = ADDON_USED.lock().unwrap().get(&lid_).and_then(|x| x.get(&a).copied()).unwrap_or(0) as i64;
                if addon_free(state, &a, &lid_).await - mine <= 0 {
                    slot = None;
                }
                pool.push(a);
            }
        }
        // covered from the pool: they take a seat from it for this match
        if slot.is_some() {
            let mut used = ADDON_USED.lock().unwrap();
            let e = used.entry(lid_).or_default();
            for a in pool {
                *e.entry(a).or_insert(0) += 1;
            }
        }
    }
    let l = g.lobbies.get_mut(l_id).unwrap();
    let waiting = !spectator && seat.is_none();
    let slot = if in_tournament { None } else { slot };
    l.members.push(Member {
        user: uid.to_string(), name, slot, spectator, ready: false, bot: None, seat, waiting,
        offline_since: None, joined: now_ms(), watch: json!("public"), kick_votes: HashSet::new(), sit_out: in_tournament && !spectator, moved: false, stay_call: false, listen_team: None, channel: None, download: None,
    });
    g.by_user.insert(uid.to_string(), l_id.to_string());
    if waiting {
        enqueue(state, g, &package, uid, Some(l_id.to_string()));
    }
    let l = g.lobbies.get_mut(l_id).unwrap();
    push_lobby(state, l).await;
    if l.state == "playing" && !l.seated.contains(uid) {
        send_start(state, l, uid).await;
    }
    Ok(())
}

fn default_settings(m: &Value, game: &str) -> Map<String, Value> {
    let g = game_of(m, game).cloned().unwrap_or(Value::Null);
    let mut s = Map::new();
    s.insert("spectators".into(), json!(g["spectate"]["allowed"].as_bool().unwrap_or(true)));
    // every way the game can be watched, except free look (the host turns that on)
    let modes: Vec<String> = spectate_modes(&g).into_iter().filter(|x| x != "free").collect();
    s.insert("spectate_modes".into(), json!(if modes.is_empty() { spectate_modes(&g) } else { modes }));
    s.insert("free_look".into(), json!(false));
    s.insert("delay_s".into(), json!(0));
    s.insert("talk_to_players".into(), json!(false));
    // team voice: on when the game asks for it (the host can turn it off for a casual game).
    // It splits the lobby's own voice; people in a call stay in it unless the host turns on
    // "Team voice required" (always on for tournaments).
    let vc = voice::conf_of(m, game);
    if vc.in_game == "team" {
        s.insert("team_voice".into(), json!(true));
        s.insert("team_voice_required".into(), json!(false));
        s.insert("dead_voice".into(), json!(vc.dead));
    }
    s.insert("spectators_hear".into(), json!("spectators"));
    s
}

fn check_option(m: &Value, game: &str, key: &str, value: &Value) -> Result<(), (String, String)> {
    let g = game_of(m, game).ok_or(err("bad_game", "No such game"))?;
    let o = g["options"].as_array().and_then(|a| a.iter().find(|o| o["key"].as_str() == Some(key))).ok_or(err("bad_option", "No such option"))?;
    let ok = match o["type"].as_str().unwrap_or("") {
        "choice" => o["choices"].as_array().map(|c| c.iter().any(|c| &c["value"] == value)).unwrap_or(false),
        "bool" => value.is_boolean(),
        "number" => value.as_f64().map(|v| v >= o["min"].as_f64().unwrap_or(f64::MIN) && v <= o["max"].as_f64().unwrap_or(f64::MAX)).unwrap_or(false),
        "text" => value.as_str().map(|s| s.chars().count() <= 40).unwrap_or(false),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(err("bad_option", "That isn't one of the choices"))
    }
}

fn default_options(m: &Value, game: &str) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(opts) = game_of(m, game).and_then(|g| g["options"].as_array()) {
        for o in opts {
            let k = o["key"].as_str().unwrap_or("").to_string();
            let v = if o["type"] == "choice" {
                let i = o["default"].as_u64().unwrap_or(0) as usize;
                o["choices"][i]["value"].clone()
            } else {
                o["default"].clone()
            };
            out.insert(k, v);
        }
    }
    out
}

// ---------------------------------------------------------------- settings: presets and the summary

/// Where a game's options are set: "llamble" (preferred: Llamble's settings sheet) or "game"
/// (the game's own lobby).
fn options_in(m: &Value, game: &str) -> String {
    let g = game_of(m, game).cloned().unwrap_or(Value::Null);
    match g["options_in"].as_str().or(m["options_in"].as_str()) {
        Some("game") => "game".into(),
        _ => "llamble".into(),
    }
}

/// The game's presets (manifest `presets`, on the game or the package): `[{id, label, values}]`.
fn presets_of(m: &Value, game: &str) -> Vec<Value> {
    let g = game_of(m, game).cloned().unwrap_or(Value::Null);
    g["presets"].as_array().or(m["presets"].as_array()).cloned().unwrap_or_default().into_iter().filter(|p| p["id"].is_string()).collect()
}

/// A preset's values as option values: a choice's index becomes its value, like `default`.
/// Unknown options and values that aren't valid are left out.
fn preset_values(m: &Value, game: &str, id: &str) -> Option<Map<String, Value>> {
    let p = presets_of(m, game).into_iter().find(|p| p["id"].as_str() == Some(id))?;
    let opts = game_of(m, game)?["options"].as_array().cloned().unwrap_or_default();
    let mut out = Map::new();
    for (k, v) in p["values"].as_object().cloned().unwrap_or_default() {
        let Some(o) = opts.iter().find(|o| o["key"].as_str() == Some(&k)) else { continue };
        let v = if o["type"] == "choice" { v.as_u64().and_then(|i| o["choices"].get(i as usize)).map(|c| c["value"].clone()).unwrap_or(v) } else { v };
        if check_option(m, game, &k, &v).is_ok() {
            out.insert(k, v);
        }
    }
    Some(out)
}

/// An option's value in words: a choice's label, On / Off, a number, or the text.
fn value_words(o: &Value, v: &Value) -> String {
    match o["type"].as_str().unwrap_or("") {
        "choice" => o["choices"].as_array().and_then(|c| c.iter().find(|c| &c["value"] == v)).and_then(|c| c["label"].as_str()).unwrap_or("").to_string(),
        "bool" => if v.as_bool().unwrap_or(false) { "on".into() } else { "off".into() },
        "number" => v.as_f64().map(|n| if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") }).unwrap_or_default(),
        _ => v.as_str().unwrap_or("").to_string(),
    }
}

/// One option in the summary: "8 rounds" (a choice whose label says it all), "Doubling cube
/// on", "Rounds 8".
fn option_words(o: &Value, v: &Value) -> String {
    let label = o["label"].as_str().unwrap_or("").to_string();
    let w = value_words(o, v);
    if o["type"] == "choice" && w.chars().any(|c| c.is_alphabetic()) && !w.is_empty() {
        return w;
    }
    format!("{label} {w}").trim().to_string()
}

/// The lobby's settings in one line, for everyone (the host opens Settings to change them):
/// the preset and what's changed from it (or from the game's defaults), then Llamble's own
/// (spectators, the delay). "Classic · 8 rounds · Spectators on".
fn settings_summary(m: &Value, l: &Lobby) -> String {
    let mut parts: Vec<String> = vec![];
    if options_in(m, &l.game) == "game" {
        parts.push("Set up in the game's own lobby".into());
    } else {
        let opts = game_of(m, &l.game).and_then(|g| g["options"].as_array()).cloned().unwrap_or_default();
        let base = l.preset.as_deref().and_then(|p| preset_values(m, &l.game, p));
        if let Some(p) = &l.preset {
            if let Some(pr) = presets_of(m, &l.game).into_iter().find(|x| x["id"].as_str() == Some(p)) {
                parts.push(pr["label"].as_str().unwrap_or(p).to_string());
            }
        }
        let defaults = default_options(m, &l.game);
        for o in &opts {
            let k = o["key"].as_str().unwrap_or("");
            let Some(v) = l.options.get(k) else { continue };
            let was = base.as_ref().and_then(|b| b.get(k)).or(defaults.get(k));
            // shown only when it isn't what the preset (or the game) starts with, or the game
            // asks it each time (so it's worth seeing)
            if was != Some(v) || o["ask_each_time"].as_bool().unwrap_or(false) {
                if shown_now(o, &l.options) {
                    parts.push(option_words(o, v));
                }
            }
        }
    }
    if l.settings.get("spectators").and_then(|v| v.as_bool()).unwrap_or(true) {
        let d = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
        parts.push(if d > 0 { format!("Spectators on, {} delay", if d < 60 { format!("{d} s") } else { format!("{} min", d / 60) }) } else { "Spectators on".into() });
    } else {
        parts.push("No spectators".into());
    }
    if l.settings.get("team_voice").and_then(|v| v.as_bool()) == Some(false) {
        parts.push("Team voice off".into());
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

/// `shown_if: {key: value}`: an option only matters when another has that value.
fn shown_now(o: &Value, values: &Map<String, Value>) -> bool {
    match o["shown_if"].as_object() {
        Some(c) => c.iter().all(|(k, v)| values.get(k) == Some(v)),
        None => true,
    }
}

// ---------------------------------------------------------------- the game

fn referee_options(o: &Map<String, Value>) -> Value {
    Value::Object(o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// The view a member gets from a referee response with views.
fn view_for(l: &Lobby, mem: &Member, views: &Value, modes: &[String]) -> (Value, Value) {
    if let Some(s) = mem.slot {
        if !mem.spectator {
            return (views[s.to_string()].clone(), json!(s));
        }
    }
    let _ = l;
    let free_look_ok = modes.iter().any(|m| m == "free");
    let follow = modes.iter().any(|m| m == "follow");
    match &mem.watch {
        Value::Number(n) if follow => {
            let k = n.to_string();
            if views.get(&k).is_some() {
                return (views[&k].clone(), mem.watch.clone());
            }
            (views["spectator"].clone(), json!("public"))
        }
        // free look: the whole game (for these referees, the table view everyone may see)
        Value::String(s) if s == "all" && free_look_ok => (views["spectator"].clone(), json!("all")),
        _ => (views["spectator"].clone(), json!("public")),
    }
}

/// The ways of watching this lobby allows: the host's choice, within what the game has.
async fn watch_modes(state: &Shared, l: &Lobby) -> Vec<String> {
    let m = manifest(state, l).await;
    let game_has = game_of(&m, &l.game).map(spectate_modes).unwrap_or_default();
    let on: Vec<String> = l.settings.get("spectate_modes").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    game_has.into_iter().filter(|x| on.contains(x)).collect()
}

/// Keep the old free_look flag and the list of modes saying the same thing.
fn sync_free_look(s: &mut Map<String, Value>, game_modes: &[String], key: &str) {
    let mut modes: Vec<String> = s.get("spectate_modes").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    if key == "free_look" {
        let on = s.get("free_look").and_then(|v| v.as_bool()).unwrap_or(false);
        modes.retain(|x| x != "free");
        if on && game_modes.iter().any(|x| x == "free") {
            modes.push("free".into());
        }
    }
    if modes.is_empty() {
        modes = game_modes.iter().filter(|x| *x != "free").cloned().collect();
    }
    s.insert("free_look".into(), json!(modes.iter().any(|x| x == "free")));
    s.insert("spectate_modes".into(), json!(modes));
}

/// Send everyone their own view from a referee response; note the end of the game.
async fn distribute(state: &Shared, l: &mut Lobby, resp: &Value) {
    // player-hosted turn-based: keep the shared save here, so a new host can reload it
    if let (Some(r), Some(t)) = (l.hosted.as_ref().and_then(|h| h.referee.clone()), l.table.clone()) {
        let sv = r.call(json!({ "op": "save", "table": t })).await;
        if sv["ok"].as_bool() == Some(true) && !sv["save"].is_null() {
            l.save = Some(sv["save"].clone());
        }
    }
    if let Some(t) = resp["to_act"].as_array() {
        l.to_act = t.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect();
    }
    // the referee says who is out (or back in) for team voice
    if !resp["voice_state"].is_null() {
        let changes = voice_changes(&resp["voice_state"]);
        life_state(state, l, &changes);
    }
    let views = &resp["views"];
    let fl = watch_modes(state, l).await;
    let delay = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
    let now = now_ms();
    let members: Vec<Member> = l.members.iter().filter(|m| m.human()).cloned().collect();
    for mem in members {
        let (v, of) = view_for(l, &mem, views, &fl);
        if v.is_null() {
            continue;
        }
        let msg = json!({ "op": "view", "session": l.table, "view": v, "of": of });
        let watching = mem.spectator || mem.slot.is_none();
        if watching && delay > 0 {
            l.delayed.push((now + delay * 1000, mem.user.clone(), msg));
        } else {
            send(state, &mem.user, &l.package, msg);
        }
    }
    // the computer's turn: one move at a time, after a pause, so every move shows
    if l.state == "playing" && resp["outcome"].is_null() && l.to_act.iter().any(|s| l.at(*s).map(|m| m.bot.is_some()).unwrap_or(false)) {
        l.bot_due = Some(now_ms() + bot_pause_ms() as i64);
    }
    let outcome = &resp["outcome"];
    if !outcome.is_null() && l.state == "playing" {
        // a series' round: everyone stays in the game for the next round
        if series_round_end(state, l, outcome).await {
            return;
        }
        l.state = "ended".into();
        let series = l.series.as_ref().map(|s| s.json());
        for m in l.members.iter().filter(|m| m.human()) {
            send(state, &m.user, &l.package, json!({ "op": "ended", "session": l.table, "outcome": outcome, "series": series }));
        }
        round_over(state, l, outcome).await;
        push_lobby(state, l).await;
    }
}

/// A round ended cleanly: stats, then the bracket moves on or the rotation happens.
async fn round_over(state: &Shared, l: &mut Lobby, outcome: &Value) {
    let round = record_round(state, l, outcome).await;
    after_round(state, l, outcome, &round).await;
}

/// A match's results: stats, achievements (each round of a series counts as a match).
async fn record_round(state: &Shared, l: &mut Lobby, outcome: &Value) -> Vec<(usize, String)> {
    let m = manifest(state, l).await;
    let mode = outcome["mode"].as_str().or(l.status["fields"]["mode"].as_str()).unwrap_or("").to_string();
    let round = std::mem::take(&mut l.round);
    let by_player = l.by_player;
    for (uid, evs) in stats::record_match(state, &m, &l.package, &l.game, &mode, &l.id, outcome, &round, by_player).await {
        for e in evs {
            send(state, &uid, &l.package, e);
        }
    }
    round
}

/// After a match (or a whole series): the bracket moves on, or the rotation happens.
async fn after_round(state: &Shared, l: &mut Lobby, outcome: &Value, round: &[(usize, String)]) {
    let m = manifest(state, l).await;
    if l.tournament_on() {
        let winners: Vec<usize> = outcome["winners"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect()).unwrap_or_default();
        // one winner is a win; none (or everyone) is a draw
        let w = if winners.len() == 1 { round.iter().find(|(s, _)| *s == winners[0]).map(|(_, u)| u.clone()) } else { None };
        if let Some(t) = l.tournament.as_mut() {
            t.report(w.as_deref());
        }
        // knocked out: off to watching
        let out = l.tournament.as_ref().map(|t| t.out()).unwrap_or_default();
        for x in l.members.iter_mut().filter(|x| out.contains(&x.user)) {
            x.slot = None;
            x.sit_out = true;
        }
        l.match_due = Some(now_ms() + match_pause_ms());
        push_tournament(state, l);
    } else {
        l.rotate(outcome, slots_max(&m, &l.game));
    }
}

/// A round of a series ended. True when the series goes on: the round counts (stats), nobody
/// leaves the game, and the next round starts after a short pause with the same players.
/// Rotation, the next-up queue, idle stops and rematch wait for the end of the series.
async fn series_round_end(state: &Shared, l: &mut Lobby, outcome: &Value) -> bool {
    if l.tournament_on() || outcome.get("aborted").is_some() {
        return false;
    }
    let winners: Vec<usize> = outcome["winners"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect()).unwrap_or_default();
    let Some(sr) = l.series.as_mut() else { return false };
    if sr.record(&winners) {
        return false;
    }
    let sj = sr.json();
    if l.round.is_empty() {
        l.round = l.members.iter().filter(|x| x.human() && !x.spectator).filter_map(|x| x.slot.map(|s| (s, x.user.clone()))).collect();
    }
    let _ = record_round(state, l, outcome).await;
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, json!({ "op": "round_end", "session": l.table, "outcome": outcome, "series": sj }));
    }
    l.last_outcome = outcome.clone();
    l.round_due = Some(now_ms() + round_pause_ms());
    l.bot_due = None;
    push_lobby(state, l).await;
    true
}

/// The series ends between rounds (the host ended it, or the next round can't start: a
/// player left): everyone's back in the lobby, then the rotation.
async fn series_over(state: &Shared, l: &mut Lobby) {
    if l.state != "playing" {
        return;
    }
    l.state = "ended".into();
    let outcome = std::mem::take(&mut l.last_outcome);
    let series = l.series.as_ref().map(|s| s.json());
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, json!({ "op": "ended", "session": l.table, "outcome": outcome, "series": series }));
    }
    after_round(state, l, &outcome, &[]).await;
    l.seated.clear();
}

/// Someone holds a seat in the match being played (players can't join extra voice channels).
fn seated_in_match(l: &Lobby, uid: &str) -> bool {
    l.state == "playing" && l.member(uid).map(|x| !x.spectator && x.slot.is_some()).unwrap_or(false)
}

/// An open lobby has a reach (this Llamble when nothing else was said); others have none.
fn fix_reach(l: &mut Lobby) {
    if l.join == "open" {
        if l.reach.is_empty() {
            l.reach = vec!["here".into()];
        }
    } else {
        l.reach.clear();
    }
}

fn push_tournament(state: &Shared, l: &Lobby) {
    let t = l.tournament.as_ref().map(|t| t.json()).unwrap_or(Value::Null);
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, json!({ "op": "tournament", "tournament": t }));
    }
}

/// The tournament's next match: exactly its two players in slots 0 and 1, then start.
async fn start_match(state: &Shared, l: &mut Lobby) {
    if l.state == "playing" {
        return;
    }
    let present: HashSet<String> = l.members.iter().filter(|x| x.human() && !x.spectator && x.seat.is_some()).map(|x| x.user.clone()).collect();
    let next = l.tournament.as_mut().and_then(|t| t.next_match(|u| present.contains(u)));
    let Some(i) = next else {
        // over: everyone back in the lobby, the champion named
        let done = l.tournament.as_ref().map(|t| t.state == "done").unwrap_or(false);
        if done {
            for x in l.members.iter_mut() {
                x.sit_out = false;
            }
        }
        push_tournament(state, l);
        push_lobby(state, l).await;
        return;
    };
    let (a, b) = {
        let t = l.tournament.as_ref().unwrap();
        (t.matches[i].a.clone().unwrap_or_default(), t.matches[i].b.clone().unwrap_or_default())
    };
    l.members.retain(|x| x.human());
    for x in l.members.iter_mut() {
        x.slot = if x.user == a {
            Some(0)
        } else if x.user == b {
            Some(1)
        } else {
            None
        };
        if x.slot.is_some() {
            x.ready = true;
            x.sit_out = false;
        }
    }
    push_tournament(state, l);
    if let Err((_, msg)) = start_game(state, l).await {
        tracing::warn!("tournament match didn't start: {msg}");
    }
}

/// The start message for a member: their slot (none when watching), everyone's names, and
/// for a real-time game the rates the game paces itself by.
fn start_msg(l: &Lobby, mem: &Member, max: usize) -> Value {
    let names: Vec<String> = (0..max).map(|s| l.at(s).map(|x| x.name.clone()).unwrap_or_default()).collect();
    let slot = if mem.spectator { None } else { mem.slot };
    let mut msg = json!({
        "op": "start", "session": l.table, "slot": slot, "here": slot.map(|s| vec![s]).unwrap_or_default(),
        "slots": names, "options": l.options, "addons": l.addons_active,
    });
    // a game with no server: it runs on the player's device (also when sent again on hello)
    if l.local {
        msg["local"] = json!(true);
    }
    // a series: which round this is (the game keeps everyone in it between rounds)
    if let Some(sr) = &l.series {
        msg["series"] = sr.json();
    }
    if let Some(c) = &l.rt {
        // the rates the match runs at here (the admin's tick rate, or the game's recommended ones)
        let r = l.table.as_deref().and_then(rt::rates_of).unwrap_or_else(|| rt::rates(&l.package, &l.game, c).0);
        msg["rt"] = json!({ "input_hz": r.input_hz, "snap_hz": r.snap_hz, "tick_hz": r.tick_hz });
    }
    if l.teams.is_some() {
        let (team, role) = l.team_role(slot);
        msg["team"] = json!(team);
        msg["role"] = json!(role);
        let mates: Vec<Value> = match team {
            Some(t) => l
                .members
                .iter()
                .filter(|x| x.user != mem.user && !x.spectator && l.team_role(x.slot).0 == Some(t))
                .map(|x| {
                    let mut o = json!({ "slot": x.slot, "user": x.user, "name": x.name, "role": l.team_role(x.slot).1 });
                    if x.bot.is_some() {
                        o["bot"] = json!(true);
                    }
                    o
                })
                .collect(),
            None => vec![],
        };
        msg["teammates"] = json!(mates);
    }
    msg
}

/// Start opens the game for everyone playing: each seated person's app opens it right away
/// (as if they pressed Open game). An app-only message (`open_game`), never passed to a game;
/// spectators and people waiting for a seat aren't sent it. Only at a match's start: a `start`
/// sent again (a game that says hello, someone seated mid-match) never opens anything.
fn open_for_players(state: &Shared, l: &Lobby) {
    for x in l.members.iter().filter(|x| x.human() && !x.spectator && x.slot.is_some() && !x.waiting) {
        send(state, &x.user, &l.package, json!({ "op": "open_game", "session": l.table, "game": l.game, "lobby": l.id }));
    }
}

async fn send_start(state: &Shared, l: &Lobby, uid: &str) {
    send_start_as(state, l, uid, true).await;
}

/// `start` (unless the game already has this match: then only where things stand now).
async fn send_start_as(state: &Shared, l: &Lobby, uid: &str, start: bool) {
    let Some(mem) = l.member(uid) else { return };
    let m = manifest(state, l).await;
    let max = slots_max(&m, &l.game);
    let slot = if mem.spectator { None } else { mem.slot };
    if start {
        send(state, uid, &l.package, start_msg(l, mem, max));
    }
    // a real-time game's state comes from its server (snaps), never views
    if l.rt.is_some() {
        return;
    }
    // and where things stand now
    if let (Some(t), Ok(r)) = (&l.table, referee_for(state, l).await) {
        let fl = watch_modes(state, l).await;
        let mut views = Map::new();
        let want: Vec<Value> = match (slot, &mem.watch) {
            (Some(s), _) => vec![json!(s)],
            (None, Value::Number(n)) => vec![json!(n)],
            _ => vec![Value::Null],
        };
        for s in want {
            let resp = r.call(json!({ "op": "view", "table": t, "seat": s })).await;
            let k = if s.is_null() { "spectator".to_string() } else { s.to_string() };
            views.insert(k, resp["view"].clone());
        }
        let (v, of) = view_for(l, mem, &Value::Object(views), &fl);
        if !v.is_null() {
            send(state, uid, &l.package, json!({ "op": "view", "session": l.table, "view": v, "of": of }));
        }
    }
}

async fn start_game(state: &Shared, l: &mut Lobby) -> CallResult {
    let cont = std::mem::take(&mut l.series_cont);
    // a game updated since this lobby's last match: the next one plays the new version (never
    // between a series' rounds)
    if !cont {
        catch_up(state, l).await;
    }
    let m = manifest(state, l).await;
    let r = start_game_inner(state, l, &m, cont).await;
    if r.is_ok() {
        l.round_due = None;
        // players stay in their team's voice during a match: out of any extra voice channel
        let mut moved = false;
        for x in l.members.iter_mut().filter(|x| !x.spectator && x.slot.is_some() && x.channel.is_some()) {
            x.channel = None;
            moved = true;
        }
        if moved {
            push_lobby(state, l).await;
        }
        // someone pressed Start: a warm lobby keeps the game warm again from now
        l.warm_since = now_ms();
        if l.warm && !l.held && l.hosted.is_none() {
            rt::hold(state, &l.package, &l.version);
            l.held = true;
        }
    }
    r
}

async fn start_game_inner(state: &Shared, l: &mut Lobby, m: &Value, cont: bool) -> CallResult {
    let m = m.clone();
    // a new series (or none: one round), unless this is its next round
    if !cont {
        l.series = if l.tournament_on() { None } else { game_of(&m, &l.game).and_then(Series::from_manifest) };
    }

    // someone still downloading the game: the host may start without them (Bran, Dec 24); they
    // watch, and take a free seat once the game is on their device
    let fetching = l.members.iter().filter(|x| x.slot.is_some() && x.download.is_some() && x.user != l.host).count();
    if fetching > 0 && l.players().saturating_sub(fetching) < slots_min(&m, &l.game) {
        return Err(err("downloading", "Waiting for players to finish downloading the game"));
    }
    if fetching > 0 {
        for x in l.members.iter_mut().filter(|x| x.slot.is_some() && x.download.is_some() && x.user != l.host) {
            x.slot = None;
            x.spectator = true;
            x.ready = false;
        }
    }
    if l.solo {
        if l.players() > 1 {
            return Err(err("solo", "The solo mode is for one player. Host a lobby to play together"));
        }
    } else if l.players() < slots_min(&m, &l.game) {
        return Err(err("not_enough", "Fill every slot first"));
    }
    if l.members.iter().any(|x| x.slot.is_some() && x.human() && !x.ready && x.user != l.host) {
        return Err(err("not_ready", "Not everyone is ready"));
    }
    l.teams_ready()?;
    // add-ons: on only if everyone playing is covered (checked here, never by the game)
    let addons = addons_for_match(state, l, &m).await?;
    // where it runs: this Llamble, a player's PC, or (later) someone else's server
    let (plan, relay_only) = if l.solo { (hosting::Plan::Local, false) } else { plan_for(state, l, &m).await? };
    if plan.player() && l.tournament_on() {
        return Err(err("needs_llamble", "Tournaments need a Llamble-run server"));
    }
    match &plan {
        hosting::Plan::External(_) => return Err(err("needs_dedicated", hosting::NEEDS_DEDICATED)),
        hosting::Plan::Llamble | hosting::Plan::Local => end_hosted(l),
        hosting::Plan::Player => ensure_host(state, l, &m, "player_hosted", relay_only, &[]).await?,
        hosting::Plan::Coordinated => ensure_host(state, l, &m, "coordinated", relay_only, &[]).await?,
    }
    // nothing checks a local game's results: they count like a player-hosted match's
    l.local = plan == hosting::Plan::Local;
    l.by_player = plan.player() || l.local;
    take_addon_seats(l, addons);
    l.host_wait = None;
    l.forfeit_due = None;
    if plan == hosting::Plan::Coordinated {
        return start_coord(state, l, &m).await;
    }
    if l.local {
        return start_local(state, l, &m).await;
    }
    if let Some(c) = l.rt.clone() {
        return start_rt(state, l, &m, &c).await;
    }
    let r = referee_for(state, l).await.map_err(|e| err("referee", &e))?;
    if let Some(old) = l.table.take() {
        r.call(json!({ "op": "close", "table": old })).await;
        blobs::drop_session(state, &old).await;
        l.blobs.clear();
    }
    let mut bots = Map::new();
    for x in &l.members {
        if let (Some(s), Some(lv)) = (x.slot, x.bot) {
            bots.insert(s.to_string(), json!(lv));
        }
    }
    let table = new_id();
    let mut req = json!({ "op": "create", "table": table, "game": l.game, "options": referee_options(&l.options), "with_views": true });
    if let Some(sr) = &l.series {
        req["series"] = sr.json();
    }
    if !l.addons_active.is_empty() {
        req["addons"] = addons_payload(state, l).await;
    }
    // games with teams: which slots make a team, and each slot's role
    if let (Some(t), Some(r)) = (l.teams_used(), l.roles_map()) {
        req["teams"] = t;
        req["roles"] = r;
    }
    let _ = bots;
    let resp = r.call(req).await;
    if resp["ok"].as_bool() != Some(true) {
        return Err(err(resp["error"]["code"].as_str().unwrap_or("referee"), resp["error"]["message"].as_str().unwrap_or("The game couldn't start")));
    }
    l.save = None;
    l.table = Some(table);
    l.session_n += 1;
    l.state = "playing".into();
    l.dead.clear();
    l.round = l.members.iter().filter(|x| x.human() && !x.spectator).filter_map(|x| x.slot.map(|s| (s, x.user.clone()))).collect();
    l.match_due = None;
    l.delayed.clear();
    push_lobby(state, l).await;
    let max = slots_max(&m, &l.game);
    l.flagged.clear();
    l.standings = Value::Null;
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, start_msg(l, x, max));
    }
    open_for_players(state, l);
    distribute(state, l, &resp).await;
    Ok(())
}

/// Who plays in which slot, for the game server: `[{slot, name, bot?, level?}]`.
fn rt_slots(l: &Lobby, max: usize) -> Value {
    let v: Vec<Value> = (0..max)
        .filter_map(|s| l.at(s))
        .filter(|x| !x.spectator)
        .map(|x| {
            let mut o = json!({ "slot": x.slot, "name": x.name });
            if let Some(lv) = x.bot {
                o["bot"] = json!(true);
                o["level"] = json!(lv);
            }
            let (team, role) = l.team_role(x.slot);
            if let Some(t) = team {
                o["team"] = json!(t);
                o["role"] = json!(role);
            }
            o
        })
        .collect();
    json!(v)
}

/// What the game server needs to know about watching.
fn rt_settings(l: &Lobby) -> Value {
    let g = |k: &str| l.settings.get(k).cloned().unwrap_or(Value::Null);
    json!({ "spectators": g("spectators"), "free_look": g("free_look"), "delay_s": g("delay_s"), "spectate_modes": g("spectate_modes"), "addons": l.addons_active })
}

/// Start (or rematch) a real-time game: a new match on the game server (`create` with the
/// exact slots), or `begin` in the lobby's pre-game world.
async fn start_rt(state: &Shared, l: &mut Lobby, m: &Value, c: &rt::Conf) -> CallResult {
    let max = slots_max(m, &l.game);
    let slots = rt_slots(l, max);
    let world = c.lobby_world && l.table.as_deref().map(rt::exists).unwrap_or(false);
    let teams = l.teams_used();
    if world {
        rt::begin(l.table.as_deref().unwrap(), slots, teams).await?;
    } else {
        if let Some(old) = l.table.take() {
            rt::close(&old);
            blobs::drop_session(state, &old).await;
            l.blobs.clear();
        }
        let p = match l.hosted.as_ref().and_then(|h| h.proc) {
            // on the host's PC
            Some(n) => rt::proc_of(n).ok_or(err("host", "The host's game server stopped"))?,
            None => match l.speech_pre.as_deref().and_then(rt::pre_proc) {
                // the server that made the lobby's lines
                Some(p) => p,
                None => rt::proc_for(state, &l.package, &l.version, true).await?,
            },
        };
        // the lobby's speech id (lines made while it waited are there), else a new one
        let mid = l.speech_pre.take().unwrap_or_else(new_id);
        let phase = if c.lobby_world { Some("lobby") } else { None };
        rt::create(&p, &mid, c, &l.game, referee_options(&l.options), rt_settings(l), slots.clone(), phase, teams.clone()).await?;
        l.table = Some(mid.clone());
        if c.lobby_world {
            // (the world was gone) everyone joins it, then it begins
            rt_sync(l);
            rt::begin(&mid, slots, teams).await?;
        }
    }
    l.flagged.clear();
    l.standings = Value::Null;
    l.session_n += 1;
    l.state = "playing".into();
    l.dead.clear();
    l.round = l.members.iter().filter(|x| x.human() && !x.spectator).filter_map(|x| x.slot.map(|s| (s, x.user.clone()))).collect();
    l.seated = l.round.iter().map(|(_, u)| u.clone()).collect();
    l.match_due = None;
    l.delayed.clear();
    push_only(state, l).await;
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, start_msg(l, x, max));
    }
    open_for_players(state, l);
    // the conns join after everyone knows the game started (their first snap follows)
    rt_sync(l);
    links_sync(state, l);
    voice_sync(state, l);
    Ok(())
}

/// A game with nothing to run (hosting `none`, a single-player game): Llamble just opens it
/// for its players with a session id, no referee, no host. The game ends it itself
/// (`game_ended`), or the lobby's host stops it.
async fn start_local(state: &Shared, l: &mut Lobby, m: &Value) -> CallResult {
    let max = slots_max(m, &l.game);
    end_hosted(l);
    l.table = Some(new_id());
    l.save = None;
    l.flagged.clear();
    l.standings = Value::Null;
    l.session_n += 1;
    l.state = "playing".into();
    l.dead.clear();
    l.round = l.members.iter().filter(|x| x.human() && !x.spectator).filter_map(|x| x.slot.map(|s| (s, x.user.clone()))).collect();
    l.seated = l.round.iter().map(|(_, u)| u.clone()).collect();
    l.match_due = None;
    l.delayed.clear();
    push_only(state, l).await;
    for x in l.members.iter().filter(|x| x.human()) {
        let mut msg = start_msg(l, x, max);
        msg["local"] = json!(true);
        send(state, &x.user, &l.package, msg);
    }
    open_for_players(state, l);
    voice_sync(state, l);
    Ok(())
}

/// A coordinated game (its own netcode): the host's game client is the server. Llamble starts
/// everyone, tells them who hosts, and relays what can't go direct (hostlink.rs `coord`).
async fn start_coord(state: &Shared, l: &mut Lobby, m: &Value) -> CallResult {
    let max = slots_max(m, &l.game);
    let Some(h) = l.hosted.clone() else { return Err(err("no_host", hosting::NO_HOST)) };
    let sid = new_id();
    l.table = Some(sid.clone());
    l.flagged.clear();
    l.standings = Value::Null;
    l.session_n += 1;
    l.state = "playing".into();
    l.dead.clear();
    l.round = l.members.iter().filter(|x| x.human() && !x.spectator).filter_map(|x| x.slot.map(|s| (s, x.user.clone()))).collect();
    l.seated = l.round.iter().map(|(_, u)| u.clone()).collect();
    l.match_due = None;
    l.delayed.clear();
    hostlink::coord_open(&sid, &l.package, &h.host, l.members.iter().filter(|x| x.human()).map(|x| (x.user.clone(), if x.spectator { None } else { x.slot })).collect());
    push_only(state, l).await;
    let host_slot = l.member(&h.host).and_then(|x| x.slot);
    for x in l.members.iter().filter(|x| x.human()) {
        let mut msg = start_msg(l, x, max);
        msg["coord"] = json!({
            "role": if x.user == h.host { "host" } else { "client" }, "host_slot": host_slot,
            "ticket": hostlink::launch_ticket(&l.id, &x.user),
        });
        send(state, &x.user, &l.package, msg);
    }
    open_for_players(state, l);
    voice_sync(state, l);
    Ok(())
}

/// The players left in this match's slots (people and the computer), not counting `but`.
fn players_left(l: &Lobby, but: &str) -> usize {
    l.members.iter().filter(|x| !x.spectator && x.slot.is_some() && x.user != but).count()
}

/// How long someone may be gone before they're out (their seat kept meanwhile): the game's
/// `reconnect_s`, else Llamble's (60 s); tests shorten every one with LLAMBLE_GAME_GRACE_MS.
fn lobby_grace(l: &Lobby) -> i64 {
    if std::env::var("LLAMBLE_GAME_GRACE_MS").is_ok() {
        return grace_ms();
    }
    l.reconnect_ms.unwrap_or_else(grace_ms)
}

/// The match ends as a forfeit by `slot` (the game's own rule couldn't run: its server or
/// referee is gone with the player who hosted it). Everyone else in a slot wins; recorded like
/// any result (hosted by a player), the leaver with a loss.
async fn forfeit_end(state: &Shared, l: &mut Lobby, slot: Option<usize>) {
    if l.state != "playing" {
        return;
    }
    let winners: Vec<usize> = l.members.iter().filter(|x| !x.spectator).filter_map(|x| x.slot).filter(|s| Some(*s) != slot).collect();
    let outcome = json!({ "winners": winners, "reason": "forfeit", "forfeit": slot });
    if let Some(t) = l.table.clone() {
        if l.rt.is_some() {
            rt::close(&t);
        }
        hostlink::coord_close(&t);
    }
    l.host_wait = None;
    l.forfeit_due = None;
    end_hosted(l);
    l.state = "ended".into();
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, json!({ "op": "ended", "session": l.table, "outcome": outcome }));
    }
    // the players when it started (the leaver too: it's their loss)
    round_over(state, l, &outcome).await;
    l.seated.clear();
    if l.rt.is_some() {
        l.table = None;
    }
    push_lobby(state, l).await;
}

/// The player hosting a match left the lobby (they chose to). Leaving is about their seat, not
/// the hosting: the game's own rule for a player leaving has already run (a turn-based game's
/// referee got their resign; a real-time server got their leave), exactly as on a Llamble-run
/// match. Then:
/// - the match is over (a 2-player game: the other player won by forfeit): their server stops;
/// - the match goes on without their seat (3+ players, a bot took it, the team plays on): the
///   hosting moves to another player (the referee reloads the shared save there; a real-time
///   game hands its state over, or, if it can't, ends with what it has);
/// - a real-time game that has no one left to play against gets a moment to end itself by its
///   own rule; if it doesn't, Llamble ends it as the leaver's forfeit.
async fn host_left(state: &Shared, l: &mut Lobby, uid: &str, slot: Option<usize>) {
    let Some(h) = l.hosted.clone() else { return };
    if l.state != "playing" {
        // the match is over (their leave ended it), or between matches: the next Start picks a host
        end_hosted(l);
        return;
    }
    let m = manifest(state, l).await;
    if h.kind == "coordinated" {
        // the host's game was the server: nothing can play on; their forfeit
        forfeit_end(state, l, slot).await;
        return;
    }
    if h.referee.is_some() {
        // turn-based, still on after their resign: the shared save moves to a new host
        if let Some(x) = l.hosted.as_mut() {
            x.leaving = true;
        }
        end_hosted_keep(l);
        return;
    }
    let Some(mid) = l.table.clone() else { return };
    if let Some(x) = l.hosted.as_mut() {
        x.leaving = true;
    }
    if players_left(l, uid) < 2 {
        // nobody to play on with: the server heard the leave and ends the match by its rule
        // (their server stops after its ended); otherwise their forfeit, shortly
        l.forfeit_due = Some((slot, now_ms() + forfeit_ms()));
        return;
    }
    if supports_handoff(&m, &l.game) {
        // its state now (the server is still running on the old host's PC), then it stops
        // there and the match moves (HostLost with this state)
        let n = h.proc;
        tokio::spawn(async move {
            if let Some(st) = rt::handoff_state(&mid).await {
                rt::set_checkpoint(&mid, st);
            }
            if let Some(n) = n {
                rt::end_hosted(n);
            }
        });
    } else {
        // the match can't move: it ends now with what it has (the host's server is still running)
        rt::stop(&mid, None, "host_left");
    }
}

/// How long a real-time game has to end itself after its host (and only opponent) left.
fn forfeit_ms() -> i64 {
    std::env::var("LLAMBLE_GAME_FORFEIT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000)
}

/// Turn-based: stop the old host's referee; its host_lost event reloads the save elsewhere.
fn end_hosted_keep(l: &mut Lobby) {
    if let Some(r) = l.hosted.as_ref().and_then(|h| h.referee.clone()) {
        r.end();
        // the referee's lines stop: its reader ends and sends host_lost
        referee::host_gone(r.n);
    }
}

/// The host's app (or their server) went away without them leaving: a disconnect. Their seat
/// is kept for the reconnect window, like anyone's: the match waits (it can, for turn-based
/// games with their shared save and real-time games with handoff and a checkpoint) and goes on
/// on their PC when their app is back. If it isn't back in time, they're out of the match
/// like a player who left: their forfeit, or, when the others can play on, the hosting moves.
fn hold_for_host(state: &Shared, l: &mut Lobby, old: &str, checkpoint: Option<Value>) {
    let slot = l.member(old).filter(|x| !x.spectator).and_then(|x| x.slot);
    l.host_wait = Some(HostWait { user: old.to_string(), slot, until: now_ms() + lobby_grace(l), checkpoint });
    let name = l.member(old).map(|x| x.name.clone()).unwrap_or_default();
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, json!({ "op": "notice", "code": "host_waiting", "text": format!("Waiting for {name} to come back"), "until": l.host_wait.as_ref().map(|w| w.until) }));
    }
}

/// A player-hosted real-time match lost its server.
async fn rt_host_lost(state: &Shared, l: &mut Lobby, checkpoint: Option<Value>) {
    let m = manifest(state, l).await;
    let old = l.hosted.as_ref().map(|h| (h.host.clone(), h.leaving)).unwrap_or_default();
    let relay_only = l.hosted.as_ref().map(|h| h.relay_only).unwrap_or(false);
    if let Some(t) = &l.table {
        hostlink::forget(t);
    }
    l.hosted = None;
    if l.state != "playing" {
        return;
    }
    let resume = checkpoint.filter(|_| supports_handoff(&m, &l.game));
    if l.rt.is_none() || resume.is_none() {
        // no state to go on from: the match can't wait for them or move
        rt_ended(state, l, json!({ "aborted": "host_left" })).await;
        return;
    }
    if !old.1 {
        // a disconnect: wait for them
        hold_for_host(state, l, &old.0, resume);
        push_lobby(state, l).await;
        return;
    }
    // they left and the others play on: someone else hosts from the handed-over state
    rt_resume(state, l, &m, relay_only, &[old.0], None, resume.unwrap()).await;
}

/// The real-time match goes on on a host's PC from `resume` (the same session: everyone joins
/// again, a full snap each). `only`: that person hosts (back from a disconnect).
async fn rt_resume(state: &Shared, l: &mut Lobby, m: &Value, relay_only: bool, not: &[String], only: Option<&str>, resume: Value) -> bool {
    let (Some(c), Some(mid)) = (l.rt.clone(), l.table.clone()) else { return false };
    let ok = ensure_host_only(state, l, m, relay_only, not, only).await.is_ok();
    let p = l.hosted.as_ref().and_then(|h| h.proc).and_then(rt::proc_of);
    let Some(p) = p.filter(|_| ok) else {
        rt_ended(state, l, json!({ "aborted": "host_left" })).await;
        return false;
    };
    let max = slots_max(m, &l.game);
    if let Err((_, e)) = rt::create_from(&p, &mid, &c, &l.game, referee_options(&l.options), rt_settings(l), rt_slots(l, max), None, l.teams_used(), Some(resume)).await {
        tracing::warn!("handing the match over failed: {e}");
        end_hosted(l);
        rt_ended(state, l, json!({ "aborted": "host_left" })).await;
        return false;
    }
    host_changed(state, l);
    push_only(state, l).await;
    rt_sync(l);
    links_sync(state, l);
    true
}

fn host_changed(state: &Shared, l: &Lobby) {
    let name = l.hosted.as_ref().and_then(|h| l.member(&h.host)).map(|x| x.name.clone()).unwrap_or_default();
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, json!({ "op": "notice", "code": "host_changed", "text": format!("{name} is hosting the game now") }));
    }
}

/// ensure_host, limited to one person when `only` is set.
async fn ensure_host_only(state: &Shared, l: &mut Lobby, m: &Value, relay_only: bool, not: &[String], only: Option<&str>) -> CallResult {
    let mut not = not.to_vec();
    if let Some(u) = only {
        not.extend(l.members.iter().filter(|x| x.user != u).map(|x| x.user.clone()));
    }
    ensure_host(state, l, m, "player_hosted", relay_only, &not).await
}

/// A player-hosted turn-based game lost its host's referee. They left (and the game goes on
/// without their seat): a new host reloads the shared save now. Their app went away: wait for
/// them (the reconnect window).
async fn referee_host_lost(state: &Shared, l: &mut Lobby) {
    let m = manifest(state, l).await;
    let old = l.hosted.as_ref().map(|h| (h.host.clone(), h.leaving)).unwrap_or_default();
    let relay_only = l.hosted.as_ref().map(|h| h.relay_only).unwrap_or(false);
    l.hosted = None;
    if l.state != "playing" {
        return;
    }
    if l.table.is_none() || l.save.is_none() {
        rt_ended(state, l, json!({ "aborted": "host_left" })).await;
        return;
    }
    if !old.1 && l.member(&old.0).is_some() {
        hold_for_host(state, l, &old.0, None);
        push_lobby(state, l).await;
        return;
    }
    referee_reload(state, l, &m, relay_only, &[old.0], None, None).await;
}

/// The turn-based game goes on on a host's PC from the shared save. `forfeit`: that slot
/// resigns right after (its player didn't come back), so the referee applies the game's rule.
async fn referee_reload(state: &Shared, l: &mut Lobby, m: &Value, relay_only: bool, not: &[String], only: Option<&str>, forfeit: Option<usize>) -> bool {
    let (Some(table), Some(save)) = (l.table.clone(), l.save.clone()) else { return false };
    if ensure_host_only(state, l, m, relay_only, not, only).await.is_err() {
        rt_ended(state, l, json!({ "aborted": "host_left" })).await;
        return false;
    }
    let Ok(r) = referee_for(state, l).await else { return false };
    let mut bots = Map::new();
    for x in &l.members {
        if let (Some(s), Some(lv)) = (x.slot, x.bot) {
            bots.insert(s.to_string(), json!(lv));
        }
    }
    let mut resp = r.call(json!({ "op": "load", "table": table, "save": save, "bots": bots, "with_views": true })).await;
    if resp["ok"].as_bool() != Some(true) {
        end_hosted(l);
        rt_ended(state, l, json!({ "aborted": "host_left" })).await;
        return false;
    }
    if let Some(s) = forfeit {
        let rs = r.call(json!({ "op": "apply", "table": table, "seat": s, "action": { "type": "resign" }, "with_views": true })).await;
        if rs["ok"].as_bool() == Some(true) {
            resp = rs;
        }
    }
    host_changed(state, l);
    distribute(state, l, &resp).await;
    push_lobby(state, l).await;
    true
}

/// The tick: a host gone from a match (disconnected) is back, or their window ran out; a
/// real-time game whose host and only opponent left didn't end itself in time.
async fn hosting_tick(state: &Shared, l: &mut Lobby) {
    let now = now_ms();
    if let Some((slot, due)) = l.forfeit_due {
        if l.state != "playing" {
            l.forfeit_due = None;
        } else if now >= due {
            forfeit_end(state, l, slot).await;
        }
    }
    let Some(w) = l.host_wait.clone() else { return };
    if l.state != "playing" {
        l.host_wait = None;
        return;
    }
    let m = manifest(state, l).await;
    let here = l.member(&w.user).map(|x| x.offline_since.is_none()).unwrap_or(false);
    if here && hostlink::host_conn(&w.user).is_some() {
        // back in time: the match goes on on their PC
        l.host_wait = None;
        if l.rt.is_some() {
            if let Some(cp) = w.checkpoint {
                rt_resume(state, l, &m, false, &[], Some(&w.user), cp).await;
            }
        } else {
            referee_reload(state, l, &m, false, &[], Some(&w.user), None).await;
        }
        return;
    }
    if now < w.until {
        return;
    }
    // not back in time: they're out of the match, like a player who left
    l.host_wait = None;
    if players_left(l, &w.user) < 2 {
        // nobody to play on with (a 2-player game): their forfeit, no new host
        forfeit_end(state, l, w.slot).await;
        return;
    }
    // the others play on: the hosting moves, and their seat forfeits by the game's rule
    if let Some(x) = l.members.iter_mut().find(|x| x.user == w.user) {
        x.slot = None;
    }
    if l.rt.is_some() {
        if let Some(cp) = w.checkpoint {
            rt_resume(state, l, &m, false, &[w.user.clone()], None, cp).await;
        }
    } else {
        referee_reload(state, l, &m, false, &[w.user.clone()], None, w.slot).await;
    }
}

/// The lobby a match (or a lobby's speech before its match) belongs to, and its server
/// (guild), if any (speech: a server may turn game voices off; a lobby's clips carry on).
pub async fn match_lobby(mid: &str) -> Option<(String, Option<String>)> {
    let g = G.lock().await;
    g.lobbies.values().find(|l| l.table.as_deref() == Some(mid) || l.speech_pre.as_deref() == Some(mid)).map(|l| (l.id.clone(), l.origin.guild.clone()))
}

/// Something from a real-time game's server for its lobby.
pub async fn rt_event(state: &Shared, ev: rt::Ev) {
    let mid = match &ev {
        rt::Ev::Ended { m, .. }
        | rt::Ev::Status { m, .. }
        | rt::Ev::Highlight { m, .. }
        | rt::Ev::Aborted { m }
        | rt::Ev::Kick { m, .. }
        | rt::Ev::Standings { m, .. }
        | rt::Ev::ServerKick { m, .. }
        | rt::Ev::BlobShare { m, .. }
        | rt::Ev::VoiceState { m, .. }
        | rt::Ev::HostLost { m, .. }
        | rt::Ev::Stopped { m, .. } => m.clone(),
    };
    let mut g = G.lock().await;
    let Some(lid) = g.lobbies.values().find(|l| (l.rt.is_some() || l.hosted.is_some()) && l.table.as_deref() == Some(mid.as_str())).map(|l| l.id.clone()) else { return };
    match ev {
        rt::Ev::Kick { user, .. } => {
            remove_member(state, &mut g, &user, Some(("", "Removed for sending too much game data"))).await;
        }
        rt::Ev::Ended { outcome, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            rt_ended(state, l, outcome).await;
            // the host left and the game ended: their server stops; the next Start picks a host
            if l.hosted.as_ref().map(|h| h.leaving).unwrap_or(false) {
                end_hosted(l);
                push_lobby(state, l).await;
            }
        }
        rt::Ev::HostLost { checkpoint, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            rt_host_lost(state, l, checkpoint).await;
            push_lobby(state, l).await;
        }
        rt::Ev::Aborted { .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            rt_ended(state, l, json!({ "aborted": "server_stopped" })).await;
            // the next Start begins on a fresh server
            l.table = None;
        }
        rt::Ev::Stopped { why, .. } => {
            // the host's stop (or max_minutes) and no ended from the server in time: closed
            let l = g.lobbies.get_mut(&lid).unwrap();
            let aborted = match why.as_str() {
                "time" => "time_limit",
                "host_left" => "host_left",
                _ => "stopped",
            };
            rt_ended(state, l, json!({ "aborted": aborted })).await;
            l.table = None;
            if l.hosted.as_ref().map(|h| h.leaving).unwrap_or(false) {
                end_hosted(l);
            }
        }
        rt::Ev::Standings { rows, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            l.standings = rows.clone();
            let msg = json!({ "op": "standings", "session": mid, "rows": rows });
            let delay = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
            let now = now_ms();
            let people: Vec<(String, bool)> = l.members.iter().filter(|x| x.human()).map(|x| (x.user.clone(), x.spectator || x.slot.is_none())).collect();
            for (u, watching) in people {
                if watching && delay > 0 {
                    l.delayed.push((now + delay * 1000, u, msg.clone()));
                } else {
                    send(state, &u, &l.package, msg.clone());
                }
            }
        }
        rt::Ev::ServerKick { user, reason, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            if l.state != "playing" {
                return;
            }
            let n = {
                let c = l.flagged.entry(user.clone()).or_insert(0);
                *c += 1;
                *c
            };
            let name = l.member(&user).map(|x| x.name.clone()).unwrap_or_default();
            let why = if reason.is_empty() { "no reason given".to_string() } else { reason };
            if n == 1 {
                // the first time: the host hears about it
                let text = format!("The game's server flagged {name} ({why}). If it happens again they'll be removed.");
                send(state, &l.host.clone(), &l.package, json!({ "op": "notice", "code": "server_flag", "user": user, "text": text }));
            } else {
                remove_member(state, &mut g, &user, Some(("", &format!("Removed by the game's server ({why})")))).await;
            }
        }
        rt::Ev::BlobShare { id, share, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            blob_shared(state, l, &id, &share);
        }
        rt::Ev::VoiceState { changes, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            life_state(state, l, &changes);
        }
        rt::Ev::Status { status, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            if let Ok(st) = clean_status(&status) {
                if l.status != st {
                    l.status = st;
                    push_lobby(state, l).await;
                }
            }
        }
        rt::Ev::Highlight { slot, kind, weight, .. } => {
            let l = g.lobbies.get_mut(&lid).unwrap();
            let h = json!({ "op": "highlight", "session": mid, "slot": slot, "kind": kind, "weight": weight, "at": now_ms() });
            l.highlights.push(h.clone());
            if l.highlights.len() > 50 {
                l.highlights.remove(0);
            }
            // for the spectators (the feed follows these later), with their delay
            let delay = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
            let now = now_ms();
            let watchers: Vec<String> = l.members.iter().filter(|x| x.human() && (x.spectator || x.slot.is_none())).map(|x| x.user.clone()).collect();
            for u in watchers {
                if delay > 0 {
                    l.delayed.push((now + delay * 1000, u, h.clone()));
                } else {
                    send(state, &u, &l.package, h.clone());
                }
            }
        }
    }
}

/// A real-time match ended (or its server stopped): the lobby goes to ended. A clean outcome
/// counts (stats, the bracket, the rotation); an aborted one records nothing.
async fn rt_ended(state: &Shared, l: &mut Lobby, outcome: Value) {
    if l.state != "playing" || l.round_due.is_some() {
        return;
    }
    // a series' round: everyone stays in the game for the next round
    if outcome.get("aborted").is_none() {
        l.round = l.members.iter().filter(|x| x.human() && !x.spectator).filter_map(|x| x.slot.map(|s| (s, x.user.clone()))).collect();
        if series_round_end(state, l, &outcome).await {
            l.seated.clear();
            return;
        }
    }
    l.state = "ended".into();
    let series = l.series.as_ref().map(|s| s.json());
    for x in l.members.iter().filter(|x| x.human()) {
        send(state, &x.user, &l.package, json!({ "op": "ended", "session": l.table, "outcome": outcome, "series": series }));
    }
    if outcome.get("aborted").is_some() {
        l.round.clear();
        if l.tournament_on() {
            // the same match again after the pause
            l.match_due = Some(now_ms() + match_pause_ms());
        }
    } else {
        // the players are the ones in a slot now (late joiners count, people who left don't)
        l.round = l.members.iter().filter(|x| x.human() && !x.spectator).filter_map(|x| x.slot.map(|s| (s, x.user.clone()))).collect();
        round_over(state, l, &outcome).await;
    }
    l.seated.clear();
    push_lobby(state, l).await;
}

/// A lobby for a game with a pre-game world: its match starts as the lobby opens.
async fn open_world(state: Shared, lid: String) {
    let info = {
        let g = G.lock().await;
        g.lobbies.get(&lid).and_then(|l| l.rt.clone().map(|c| (l.package.clone(), l.version.clone(), l.game.clone(), referee_options(&l.options), rt_settings(l), c)))
    };
    let Some((package, version, game, options, settings, c)) = info else { return };
    let p = match rt::proc_for(&state, &package, &version, true).await {
        Ok(p) => p,
        Err((_, e)) => {
            tracing::warn!("pre-game world for {package} didn't open: {e}");
            return;
        }
    };
    let mid = new_id();
    let slots = {
        let g = G.lock().await;
        let Some(l) = g.lobbies.get(&lid) else { return };
        let m = manifest(&state, l).await;
        rt_slots(l, slots_max(&m, &l.game))
    };
    if let Err((_, e)) = rt::create(&p, &mid, &c, &game, options, settings, slots, Some("lobby"), None).await {
        tracing::warn!("pre-game world for {package} didn't open: {e}");
        return;
    }
    let mut g = G.lock().await;
    match g.lobbies.get_mut(&lid) {
        Some(l) if l.table.is_none() => {
            l.table = Some(mid);
            push_lobby(&state, l).await;
        }
        _ => rt::close(&mid),
    }
}

fn bot_pause_ms() -> u64 {
    std::env::var("LLAMBLE_GAME_BOT_PAUSE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1100)
}

/// The computer plays its slot's move (the referee says what; we apply it like a player).
async fn bot_move(state: &Shared, l: &mut Lobby) {
    let Some(table) = l.table.clone() else { return };
    let table = table.as_str();
    if l.state != "playing" {
        return;
    }
    let Some((slot, level)) = l.to_act.iter().find_map(|s| l.at(*s).and_then(|m| m.bot.map(|lv| (*s, lv)))) else { return };
    let Ok(r) = referee_for(state, l).await else { return };
    let hint = r.call(json!({ "op": "hint", "table": table, "seat": slot, "level": level })).await;
    if hint["ok"].as_bool() != Some(true) {
        return;
    }
    let resp = r.call(json!({ "op": "apply", "table": table, "seat": slot, "action": hint["action"], "with_views": true })).await;
    if resp["ok"].as_bool() == Some(true) {
        distribute(state, l, &resp).await;
    }
}

/// A clock ran out (or another referee event).
pub async fn referee_event(state: &Shared, package: &str, version: &str, ev: Value) {
    if ev["event"].as_str() == Some("host_lost") {
        // a player-hosted referee is gone: its lobby reloads the save on a new host
        let n = ev["proc"].as_u64().unwrap_or(0);
        let mut g = G.lock().await;
        let Some(l) = g.lobbies.values_mut().find(|l| l.hosted.as_ref().and_then(|h| h.referee.as_ref()).map(|r| r.n == n).unwrap_or(false)) else { return };
        referee_host_lost(state, l).await;
        return;
    }
    let Some(table) = ev["table"].as_str() else { return };
    let mut g = G.lock().await;
    let Some(l) = g.lobbies.values_mut().find(|l| l.package == package && l.version == version && l.table.as_deref() == Some(table)) else { return };
    // team voice: a player is out (or everyone is back for a new round); nothing else changes
    if ev["event"].as_str() == Some("voice_state") {
        let changes = voice_changes(&ev);
        life_state(state, l, &changes);
        return;
    }
    let Ok(r) = referee_for(state, l).await else { return };
    // fresh views for everyone
    let m = manifest(state, l).await;
    let mut views = Map::new();
    for s in 0..slots_max(&m, &l.game) {
        views.insert(s.to_string(), r.call(json!({ "op": "view", "table": table, "seat": s })).await["view"].clone());
    }
    views.insert("spectator".into(), r.call(json!({ "op": "view", "table": table, "seat": Value::Null })).await["view"].clone());
    let outcome = ev["outcome"].clone();
    distribute(state, l, &json!({ "views": views, "outcome": outcome })).await;
}

// ---------------------------------------------------------------- calls

/// What a restricted member may ask a lobby to do. Joining is checked in `join_refusal`.
async fn limits_ok(state: &Shared, uid: &str, op: &str, msg: &Value) -> CallResult {
    let Some(r) = crate::restrict::of(uid) else { return Ok(()) };
    let l = &r.limits;
    let no = |m: &str| Err(err("restricted", m));
    if !l.games {
        return no("Games are turned off for your account");
    }
    if op == "quick_match" {
        return no("Join a lobby in one of your servers instead");
    }
    // (a single-player game on their own device isn't a lobby anyone can join)
    let hosts = matches!(op, "tournament_create" | "keep" | "set_access" | "set_join" | "set_privacy") || (op == "host" && msg["solo"].as_bool() != Some(true));
    if hosts && !l.host_lobbies {
        return no("Starting game lobbies is turned off for your account");
    }
    if matches!(op, "set_access" | "set_join" | "set_privacy") && [&msg["access"], &msg["join"], &msg["privacy"]].iter().any(|v| v.as_str() == Some("open")) {
        return no("Your account can't open a lobby to the whole instance");
    }
    if op == "blob_put" && !crate::restrict::save_ok(&state.db, uid, msg["data"].as_str().map(|d| d.len() as i64 * 3 / 4).unwrap_or(0)).await {
        return no("Saving files here is turned off for your account, or its storage is full");
    }
    if op != "blob_put" {
        let names: Vec<&str> = ["name", "title", "text"].iter().filter_map(|k| msg[*k].as_str()).collect();
        crate::restrict::links_ok(uid, &names).map_err(|e| err("restricted", &e.1))?;
    }
    Ok(())
}

pub async fn call(state: &Shared, auth: &AuthUser, package: &str, msg: Value) -> CallResult {
    let uid = auth.id.as_str();
    let mut msg = msg;
    let mut op = msg["op"].as_str().unwrap_or("").to_string();
    limits_ok(state, uid, &op, &msg).await?;
    let (version, m) = super::active_for(state, package, uid).await.ok_or(err("not_installed", "That game isn't installed here"))?;
    let mut g = G.lock().await;
    let mine: Option<String> = g.by_user.get(uid).cloned().filter(|id| g.lobbies.get(id).map(|l| l.package == package).unwrap_or(false));
    if op == "enter" {
        // into a game space (the same place every time): its lobby, made when the first
        // person comes in. Who may come in is the space's member access and the staff lock.
        let cid = msg["channel"].as_str().unwrap_or("").to_string();
        let ch = crate::models::load_channel(&state.db, &cid).await.map_err(|_| err("not_found", "That space is gone"))?;
        if ch.kind != "game" || ch.app_id.as_deref() != Some(package) {
            return Err(err("not_found", "That isn't a space for this game"));
        }
        let existing = g.lobbies.values().find(|l| l.origin.kind == "space" && l.origin.channel.as_deref() == Some(cid.as_str())).map(|l| l.id.clone());
        if existing.is_some() && existing == mine {
            return Ok(());
        }
        let o = Origin { kind: "space".into(), channel: Some(cid.clone()), guild: ch.guild_id.clone(), name: Some(ch.name.clone()) };
        if let Some(e) = space_refusal(state, &o, uid).await {
            return Err(e);
        }
        visited(state, &cid, uid).await;
        msg = match existing {
            Some(id) => json!({ "op": "join", "id": id, "spectate": msg["spectate"] }),
            None => json!({ "op": "host", "game": ch.game.clone().unwrap_or_default(), "origin": { "space": cid }, "preset": msg["preset"], "options": msg["options"] }),
        };
        op = msg["op"].as_str().unwrap_or("").to_string();
        limits_ok(state, uid, &op, &msg).await?;
    }

    match op.as_str() {
        "hello" => {
            // `resync`: the app's own hello after its connection came back (anything sent while
            // it was down is gone). `session`: the match its open game already has (no second
            // start for it, just where things stand).
            let resync = msg["resync"].as_bool() == Some(true);
            if let Some(id) = &mine {
                let l = g.lobbies.get_mut(id).unwrap();
                let max = slots_max(&m, &l.game);
                send(state, uid, package, json!({ "op": "lobby", "lobby": l.json(uid, max) }));
                if l.state == "playing" {
                    let has = resync && l.table.is_some() && msg["session"].as_str() == l.table.as_deref();
                    send_start_as(state, l, uid, !has).await;
                }
                // a (re)loaded real-time game starts from a full snap: join again
                if let (Some(_), Some(t)) = (&l.rt, &l.table) {
                    rt::rejoin(t, uid);
                }
                // the standings so far (watchers wait for their delayed ones)
                let watching = l.member(uid).map(|x| x.spectator || x.slot.is_none()).unwrap_or(true);
                let delay = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
                if !l.standings.is_null() && (!watching || delay == 0) {
                    send(state, uid, package, json!({ "op": "standings", "session": l.table, "rows": l.standings }));
                }
                voice::resend(state, &l.id, uid);
                let chat = chat_for(l, uid);
                send(state, uid, package, json!({ "op": "chat_log", "lines": chat }));
            } else if resync && msg["lobby"].is_string() {
                // the app still shows a lobby it's no longer in (its grace period ran out while
                // the connection was down, so it never heard): an empty lobby means you're out
                send(state, uid, package, json!({ "op": "lobby", "lobby": {} }));
            }
            return Ok(());
        }
        "list_lobbies" => {
            // every lobby on this Llamble, so people know what's going and can try to play
            // (joining still goes by its rule: "Ask to join" when they may not). Not listed:
            // hidden ones (on the host's own copy), games above their rating limit, a server
            // that banned them, and Adults only games unless they turned those on.
            let game = msg["filters"]["game"].as_str();
            let adult = msg["filters"]["adult"].as_bool().unwrap_or(false);
            let mut out = vec![];
            for l in g.lobbies.values().filter(|l| l.package == package && game.map(|x| x == l.game).unwrap_or(true)) {
                if let Some(v) = visible(state, l, uid, auth.is_kid, &m, adult).await {
                    out.push(v);
                }
            }
            send(state, uid, package, json!({ "op": "lobby_list", "lobbies": out }));
            return Ok(());
        }
        "ask_join" => {
            // "Ask to join" a lobby you may not join yourself: its host gets Let in / No
            let lid = msg["id"].as_str().unwrap_or("").to_string();
            let name = display_name(state, uid).await;
            let l = g.lobbies.get_mut(&lid).filter(|l| l.package == package && (!l.hidden || l.invited.contains(uid))).ok_or(err("not_found", "That lobby is gone"))?;
            let no = join_refusal(state, l, uid, auth.is_kid).await;
            if let Some(e) = no.as_ref().filter(|e| e.0 == "restricted") {
                return Err(e.clone());
            }
            if no.is_none() {
                return Err(err("may_join", "You can join this lobby"));
            }
            if l.origin.guild.is_some() && banned(state, l.origin.guild.as_deref().unwrap_or(""), uid).await {
                return Err(err("banned", "You can't join games from that server"));
            }
            if !super::rating_allowed(state, uid, game_of(&m, &l.game).unwrap_or(&Value::Null)).await {
                return Err(err("rating", "This game is above your rating limit"));
            }
            let now = now_ms();
            if l.join_asks.get(uid).map(|t| now - *t < 60_000).unwrap_or(false) {
                return Err(err("asked", "You asked already. The host will see it."));
            }
            l.join_asks.insert(uid.to_string(), now);
            let game_name = game_of(&m, &l.game).and_then(|x| x["name"].as_str()).unwrap_or(&l.game).to_string();
            let host = l.host.clone();
            ask(state, &[host], "join_request", &l.id, &l.package, &l.game, &game_name, uid, &name, None);
            return Ok(());
        }
        "host" | "quick_match" => {
            let game = msg["game"].as_str().unwrap_or("").to_string();
            let gi = game_of(&m, &game).ok_or(err("bad_game", "No such game"))?;
            if !super::rating_allowed(state, uid, gi).await {
                return Err(err("rating", "This game is above your rating limit"));
            }
            if op == "quick_match" {
                let max = slots_max(&m, &game);
                let found = g
                    .lobbies
                    .values()
                    // an open lobby with a free seat, or a match already running that lets people join in
                    .filter(|l| l.package == package && l.game == game && (l.state != "playing" || l.late_join()) && l.join == "open" && l.reach.iter().any(|r| r == "here") && !l.hidden && l.free_slot(max).is_some())
                    .min_by_key(|l| l.members.first().map(|x| x.joined).unwrap_or(0))
                    .map(|l| l.id.clone());
                if let Some(id) = found {
                    if mine.as_deref() != Some(id.as_str()) {
                        remove_member(state, &mut g, uid, None).await;
                        return add_member(state, &mut g, &id, uid, false).await;
                    }
                    return Ok(());
                }
                // Quick match only joins what's there (Bran, Dec 21): Host a lobby makes one
                return Err(err("none_open", "No open lobbies or games to join right now. Host a lobby, or try again."));
            }
            remove_member(state, &mut g, uid, None).await;
            let Some(seat) = acquire(state, &mut g, package, &m, uid, None).await else {
                enqueue(state, &mut g, package, uid, None);
                return Err(err("no_seat", "All seats are in use. You're in line for the next one."));
            };
            let mut options = default_options(&m, &game);
            // a preset first (most people never open Settings), then any options given
            let preset = match msg["preset"].as_str() {
                Some(p) => {
                    let vals = preset_values(&m, &game, p).ok_or(err("bad_preset", "No such preset"))?;
                    options.extend(vals);
                    Some(p.to_string())
                }
                None => None,
            };
            if let Some(o) = msg["options"].as_object() {
                for (k, v) in o {
                    if check_option(&m, &game, k, v).is_ok() {
                        options.insert(k.clone(), v.clone());
                    }
                }
            }
            let mut settings = default_settings(&m, &game);
            let gmodes = spectate_modes(gi);
            if let Some(s) = msg["settings"].as_object() {
                for (k, v) in s {
                    if let Ok(v) = check_setting(&m, &game, k, v) {
                        settings.insert(k.clone(), v);
                        sync_free_look(&mut settings, &gmodes, k);
                    }
                }
            }
            // where it starts decides who may join (the host can change it) and its voice:
            // - a DM or party call: locked to the call; with "Bring everyone from this call"
            //   each person in it is asked to join (nobody is pulled in without saying yes)
            // - a server's voice room: its people get a Join button; nobody is pulled in
            // - Home → Play or a hub: open, the server's members (inside a server) or invites
            let origin = origin_from(state, uid, &msg["origin"]).await?;
            // a restricted member's lobbies live in their own places, never open to the whole instance
            if crate::restrict::is(uid) && msg["solo"].as_bool() != Some(true) && ((origin.guild.is_none() && origin.channel.is_none()) || !in_places(state, &origin, uid).await || msg["access"].as_str() == Some("open")) {
                return Err(err("restricted", "Start it from one of your servers, parties or DMs"));
            }
            let opts = origin.join_options();
            let privacy = msg["privacy"].as_str().filter(|p| ["open", "invite", "hidden"].contains(p)).unwrap_or("open");
            let join = match msg["join"].as_str().filter(|j| opts.contains(j)) {
                Some(j) => j.to_string(),
                None if origin.kind == "games" && privacy != "open" => "invite".into(),
                None => opts[0].to_string(),
            };
            let mut hidden = origin.kind == "games" && privacy == "hidden";
            // Llamble's own lobby page says who can get in: invited people (its default), or
            // open with a reach (only the reaches the admin offers; kids never on the network)
            let mut join = join;
            let mut reach: Vec<String> = vec![];
            if let Some(a) = msg["access"].as_str() {
                if origin.kind != "games" {
                    return Err(err("bad_access", "Who can get in comes from where this lobby lives"));
                }
                match a {
                    "invited" => join = "invite".into(),
                    "open" => {
                        reach = pick_reach(state, auth, &msg["reach"])?;
                        join = "open".into();
                    }
                    _ => return Err(err("bad_access", "Invited people, or open")),
                }
                hidden = false;
            } else if join == "open" {
                // a game's own lobby screen opening it to everyone: this Llamble
                reach = vec!["here".into()];
            }
            // in its call: the people in the call; from its chat: its members
            let bring: Vec<String> = if matches!(origin.kind.as_str(), "dm" | "party") && msg["bring"].as_bool().unwrap_or(true) {
                let c = origin.channel.clone().unwrap_or_default();
                if state.hub.voice.get(uid).map(|v| v.channel_id == c).unwrap_or(false) {
                    state.hub.voice.iter().filter(|v| v.channel_id == c && v.user_id != uid).map(|v| v.user_id.clone()).collect()
                } else {
                    sqlx::query_scalar::<_, String>("SELECT user_id FROM dm_members WHERE channel_id = ? AND user_id != ?").bind(&c).bind(uid).fetch_all(&state.db).await.unwrap_or_default()
                }
            } else {
                vec![]
            };
            // "Move to the lobby voice" (a call's own lobby): the host moves now; the people
            // brought are asked to join and move in the same question
            let move_voice = origin.call().is_some() && msg["voice"].as_str() == Some("move");
            let id = new_id();
            let name = display_name(state, uid).await;
            // the game's solo mode: it runs on the person's device, nothing of it runs here
            let solo = msg["solo"].as_bool() == Some(true) && gi["solo"].as_str() == Some("device");
            let rtc = if solo { None } else { rt::conf_for(&m, &game) };
            // game hosting here (the server it starts in may narrow it): a game that can't run
            // here, on a player's PC or on someone else's server can't start a lobby
            let (hmode, _) = hosting::for_guild(state, origin.guild.as_deref()).await;
            let hl = hosting::hosting_of(&m, &game);
            let exception = hosting::exception(state, package, &game);
            let local_ok = hl.iter().any(|h| h == "dedicated") && (hmode != "players" || exception);
            let elsewhere = hl.iter().any(|h| h != "dedicated") || hosting::external_server(state, package, &game).await.is_some();
            if !local_ok && !elsewhere && !solo {
                return Err(err("needs_dedicated", hosting::NEEDS_DEDICATED));
            }
            if local_ok && rtc.is_some() && rt::disabled(package) && !elsewhere {
                return Err(err("server_off", "This game's server is stopped. An admin can turn it back on in Settings → Games."));
            }
            // nothing warms up here when games are hosted by players
            let world = local_ok && rtc.as_ref().map(|c| c.lobby_world).unwrap_or(false);
            // speech while the lobby waits (a pre-game world is a match already)
            let speech_lobby = local_ok && rtc.is_some() && !world && m["speech"]["lobby"].as_bool() == Some(true);
            let held = local_ok && rtc.as_ref().map(|c| c.warm_on_lobby).unwrap_or(false) || speech_lobby;
            // hidden (not listed) only on the host's own copy: a lobby on this Llamble's seats
            // shows in lists so others know it's there
            let hidden = hidden && seat.starts_with("personal");
            let l = Lobby {
                id: id.clone(), package: package.to_string(), version: version.clone(), game: game.clone(), host: uid.to_string(), join, hidden, settings, options,
                members: vec![Member { user: uid.to_string(), name: name.clone(), slot: Some(0), spectator: false, ready: true, bot: None, seat: Some(seat), waiting: false, offline_since: None, joined: now_ms(), watch: json!("public"), kick_votes: HashSet::new(), sit_out: false, moved: move_voice, stay_call: false, listen_team: None, channel: None, download: None }],
                invited: HashSet::new(), state: "open".into(), table: None, session_n: 0, v: 0, origin, room_sig: String::new(), delayed: vec![], to_act: vec![], bot_due: None,
                status: Value::Null, queue: vec![], rotation: "hold".into(), tournament: None, round: vec![], match_due: None,
                rt: rtc, held, speech_lobby, speech_pre: None, highlights: vec![], seated: HashSet::new(),
                teams: team_conf(&m, &game), team_names: HashMap::new(), blobs: vec![], standings: Value::Null, flagged: HashMap::new(),
                voice: voice::conf_of(&m, &game),
                dead: HashSet::new(),
                listeners: HashSet::new(),
                followers: HashSet::new(),
                competitive: gi["competitive"].as_bool().unwrap_or(false),
                last_active: now_ms(),
                idle_asked: None,
                join_asks: HashMap::new(),
                hosted: None,
                save: None,
                host_wait: None,
                forfeit_due: None,
                reconnect_ms: gi["reconnect_s"].as_i64().map(|x| x.clamp(10, 600) * 1000),
                by_player: false,
                solo,
                local: false,
                addons: {
                    // a game an add-on brings: that add-on is on
                    let mut a = default_addons(state, package, &m).await;
                    if let Some(x) = gi["addon"].as_str() {
                        if !a.iter().any(|y| y == x) {
                            a.push(x.to_string());
                        }
                    }
                    a
                },
                addon_view: json!([]),
                addons_active: vec![],
                reach,
                preset,
                chat_log: vec![],
                series: None,
                round_due: None,
                series_cont: false,
                last_outcome: Value::Null,
                warm: held,
                warm_since: now_ms(),
                channels: vec![],
                summary: String::new(),
                options_in: options_in(&m, &game),
            };
            if held {
                rt::hold(state, package, &version);
            }
            if world {
                tokio::spawn(open_world(state.clone(), id.clone()));
            }
            g.lobbies.insert(id.clone(), l);
            g.by_user.insert(uid.to_string(), id.clone());
            let l = g.lobbies.get_mut(&id).unwrap();
            push_lobby(state, l).await;
            // "Bring everyone from this call": each person in it is asked (and invited, so they
            // may join). Nobody blocked either way, nor anyone above their rating limit.
            let game_name = gi["name"].as_str().unwrap_or(&game).to_string();
            let mut asked = vec![];
            for u in bring {
                if crate::api::safety::blocked_either(state, uid, &u).await {
                    continue;
                }
                if !super::rating_allowed(state, &u, gi).await {
                    continue;
                }
                asked.push(u);
            }
            if let Some(l) = g.lobbies.get_mut(&id) {
                for u in &asked {
                    l.invited.insert(u.clone());
                }
            }
            let kind = if move_voice { "bring_move" } else { "bring" };
            ask(state, &asked, kind, &id, package, &game, &game_name, uid, &name, origin_channel(&g, &id));
            return Ok(());
        }
        "voice_follow" => {
            // on the lobby's DM or party call, not in the lobby: hear it too (or stop)
            let on = msg["on"].as_bool().unwrap_or(true);
            let id = msg["id"].as_str().unwrap_or("").to_string();
            let host = g.lobbies.get(&id).filter(|l| l.package == package).ok_or(err("not_found", "That lobby is gone"))?.host.clone();
            if on && crate::api::safety::blocked_either(state, uid, &host).await {
                return Err(err("not_found", "That lobby is gone"));
            }
            let l = g.lobbies.get_mut(&id).unwrap();
            let here = state.hub.voice.get(uid).map(|v| Some(&v.channel_id) == l.origin.call()).unwrap_or(false);
            if on && !here {
                return Err(err("not_in_call", "You're not on that call"));
            }
            if on {
                l.followers.insert(uid.to_string());
            } else {
                l.followers.remove(uid);
            }
            voice_sync(state, l);
            return Ok(());
        }
        "join" => {
            let id = msg["id"].as_str().unwrap_or("").to_string();
            let spectate = msg["spectate"].as_bool().unwrap_or(false);
            let l = g.lobbies.get(&id).filter(|l| l.package == package).ok_or(err("not_found", "That lobby is gone"))?;
            if mine.as_deref() == Some(id.as_str()) {
                return Ok(());
            }
            if !super::rating_allowed(state, uid, game_of(&m, &l.game).unwrap_or(&Value::Null)).await {
                return Err(err("rating", "This game is above your rating limit"));
            }
            if let Some(e) = join_refusal(state, l, uid, auth.is_kid).await {
                return Err(e);
            }
            remove_member(state, &mut g, uid, None).await;
            add_member(state, &mut g, &id, uid, spectate).await?;
            // the lobby's chat so far (a space's lobby keeps its chat while people come and go)
            if let Some(l) = g.lobbies.get(&id) {
                if !l.chat_log.is_empty() {
                    send(state, uid, package, json!({ "op": "chat_log", "lines": chat_for(l, uid) }));
                }
            }
            return Ok(());
        }
        _ => {}
    }

    if op == "leave" {
        // out of the lobby, and out of the line for a seat
        remove_member(state, &mut g, uid, None).await;
        return Ok(());
    }
    // everything else happens in your lobby
    let id = mine.ok_or(err("no_lobby", "You're not in a lobby"))?;
    let is_host = g.lobbies.get(&id).map(|l| l.host == uid).unwrap_or(false);
    let host_only = [
        "set_option", "set_privacy", "set_join", "set_setting", "kick", "add_bot", "start", "rematch", "set_rotation", "tournament_create", "tournament_start", "tournament_cancel",
        "move_member", "balance_teams", "stop", "set_listener", "let_in", "set_access", "set_preset", "end_series", "keep",
    ];
    if host_only.contains(&op.as_str()) && !is_host {
        return Err(err("not_host", "Only the host can do that"));
    }
    // anything anyone does keeps the lobby open
    if let Some(l) = g.lobbies.get_mut(&id) {
        l.last_active = now_ms();
        if l.idle_asked.take().is_some() {
            for x in l.members.iter().filter(|x| x.human()) {
                send(state, &x.user, &l.package, json!({ "op": "notice", "code": "still_here_ok", "text": "" }));
            }
        }
    }
    match op.as_str() {
        "ready" => {
            let waiting = g.lobbies.get(&id).and_then(|l| l.member(uid)).map(|x| x.waiting).unwrap_or(false);
            if waiting {
                // taking a seat they were offered
                let Some(seat) = acquire(state, &mut g, package, &m, uid, Some(&id)).await else { return Err(err("no_seat", "No seat is free yet")) };
                seat_waiter(state, &mut g, package, uid, &seat).await;
                return Ok(());
            }
            let l = g.lobbies.get_mut(&id).unwrap();
            let on = msg["on"].as_bool().unwrap_or(true);
            if on && l.member(uid).is_some_and(|x| x.download.is_some()) {
                return Err(err("downloading", "You can be ready once the game has downloaded"));
            }
            if let Some(x) = l.member_mut(uid) {
                x.ready = on;
            }
            push_lobby(state, l).await;
        }
        "download" => {
            // their device is fetching the game from the store: {done, total}; no done = finished
            let l = g.lobbies.get_mut(&id).unwrap();
            let now = match (msg["done"].as_u64(), msg["total"].as_u64()) {
                (Some(d), Some(t)) if t > 0 => Some((d.min(t), t)),
                _ => None,
            };
            let playing = l.state == "playing";
            let mut freed = false;
            let mut wants_seat = false;
            if let Some(x) = l.member_mut(uid) {
                if x.download == now {
                    return Ok(());
                }
                let was = x.download.is_some();
                if now.is_some() {
                    x.ready = false;
                    // a seat is taken only once the game is on their device (Bran, Dec 24): a
                    // shared seat they hold goes back for others meanwhile (their own copy, a
                    // free game, or one they play in now keeps it)
                    let shared = x.seat.as_deref().is_some_and(|s| s != "free" && !s.starts_with("own:") && !s.starts_with("personal:"));
                    if shared && !(playing && x.slot.is_some()) {
                        x.seat = None;
                        freed = true;
                    }
                } else if was && x.seat.is_none() && !x.spectator {
                    wants_seat = true;
                }
                x.download = now;
            }
            push_lobby(state, l).await;
            if freed {
                offer_seats(state, &mut g, package).await;
            }
            if wants_seat {
                // done downloading: now a seat, or the line for one
                match acquire(state, &mut g, package, &m, uid, Some(&id)).await {
                    Some(seat) => seat_waiter(state, &mut g, package, uid, &seat).await,
                    None => {
                        if let Some(x) = g.lobbies.get_mut(&id).and_then(|l| l.member_mut(uid)) {
                            x.waiting = true;
                            x.slot = None;
                        }
                        if let Some(l) = g.lobbies.get_mut(&id) {
                            push_lobby(state, l).await;
                        }
                        enqueue(state, &mut g, package, uid, Some(id.clone()));
                    }
                }
            }
        }
        "pick_slot" => {
            let max = slots_max(&m, &g.lobbies[&id].game);
            let s = msg["slot"].as_u64().map(|s| s as usize).filter(|s| *s < max).ok_or(err("bad_slot", "No such slot"))?;
            if g.lobbies[&id].teams.as_ref().map(|t| !t.valid(s)).unwrap_or(false) {
                return Err(err("bad_slot", "No such slot"));
            }
            let (taken, playing, spectating, has_seat) = {
                let l = &g.lobbies[&id];
                let me = l.member(uid).unwrap();
                // join_in_progress: someone without a slot may take a free one mid-match
                let late_ok = l.late_join() && (me.slot.is_none() || me.spectator);
                (l.at(s).is_some(), l.state == "playing" && !late_ok, me.spectator, me.seat.is_some())
            };
            if g.lobbies[&id].tournament_on() {
                return Err(err("tournament_on", "The tournament decides who plays"));
            }
            if taken {
                return Err(err("taken", "That slot is taken"));
            }
            if playing {
                return Err(err("playing", "Wait for this game to end"));
            }
            if spectating || !has_seat {
                let Some(seat) = acquire(state, &mut g, package, &m, uid, Some(&id)).await else {
                    enqueue(state, &mut g, package, uid, Some(id.clone()));
                    return Err(err("no_seat", "All seats are in use. You're in line for the next one."));
                };
                let l = g.lobbies.get_mut(&id).unwrap();
                let x = l.member_mut(uid).unwrap();
                x.seat = Some(seat);
                x.spectator = false;
                x.waiting = false;
            }
            let l = g.lobbies.get_mut(&id).unwrap();
            l.member_mut(uid).unwrap().slot = Some(s);
            push_lobby(state, l).await;
        }
        "spectate" => {
            let on = msg["on"].as_bool().unwrap_or(true);
            if on {
                let freed;
                {
                    let l = g.lobbies.get_mut(&id).unwrap();
                    if !l.settings.get("spectators").and_then(|v| v.as_bool()).unwrap_or(true) {
                        return Err(err("no_spectators", "This lobby doesn't allow spectators"));
                    }
                    if l.state == "playing" && l.member(uid).and_then(|x| x.slot).is_some() {
                        return Err(err("playing", "You're playing this game"));
                    }
                    let x = l.member_mut(uid).unwrap();
                    freed = x.seat.take().is_some();
                    x.spectator = true;
                    x.slot = None;
                    x.waiting = false;
                    push_lobby(state, l).await;
                }
                dequeue(&mut g, uid);
                if freed {
                    offer_seats(state, &mut g, package).await;
                }
            } else {
                let seat = acquire(state, &mut g, package, &m, uid, Some(&id)).await;
                let waiting = seat.is_none();
                let l = g.lobbies.get_mut(&id).unwrap();
                let max = slots_max(&m, &l.game);
                let free = if l.state != "playing" && !waiting { l.free_slot(max) } else { None };
                let x = l.member_mut(uid).unwrap();
                x.spectator = false;
                x.seat = seat;
                x.waiting = waiting;
                x.slot = free;
                push_lobby(state, l).await;
                if waiting {
                    enqueue(state, &mut g, package, uid, Some(id.clone()));
                }
            }
        }
        "watch" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let of = msg["of"].clone();
            let max = slots_max(&m, &l.game);
            let ok = match &of {
                Value::Number(n) => n.as_u64().map(|s| (s as usize) < max).unwrap_or(false),
                Value::String(s) => s == "public" || s == "all",
                _ => false,
            };
            if !ok {
                return Err(err("bad_watch", "Nothing to watch there"));
            }
            let modes = watch_modes(state, l).await;
            let need = match &of {
                Value::Number(_) => "follow",
                Value::String(s) if s == "all" => "free",
                _ => "feed",
            };
            if !modes.iter().any(|x| x == need) {
                return Err(match need {
                    "free" => err("no_free_look", "Free look is off in this lobby"),
                    "follow" => err("no_follow", "Following a player is off in this lobby"),
                    _ => err("no_feed", "The table view is off in this lobby"),
                });
            }
            if let Some(x) = l.member_mut(uid) {
                x.watch = of;
            }
            send_start(state, l, uid).await;
        }
        "action" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.state != "playing" {
                return Err(err("not_playing", "The game hasn't started"));
            }
            if l.rt.is_some() {
                return Err(err("realtime", "This game sends rt_input and rt_send"));
            }
            let me = l.member(uid).cloned().unwrap();
            let slot = me.slot.filter(|_| !me.spectator).ok_or(err("watching", "You're watching this game"))?;
            if let Some(s) = msg["slot"].as_u64() {
                if s as usize != slot {
                    return Err(err("bad_slot", "That isn't your slot"));
                }
            }
            let r = referee_for(state, l).await.map_err(|e| err("referee", &e))?;
            let resp = r.call(json!({ "op": "apply", "table": l.table, "seat": slot, "action": msg["action"], "with_views": true })).await;
            if resp["ok"].as_bool() != Some(true) {
                return Err(err(resp["error"]["code"].as_str().unwrap_or("illegal"), resp["error"]["message"].as_str().unwrap_or("Not allowed")));
            }
            distribute(state, l, &resp).await;
        }
        "chat" => {
            // Llamble Play: voice only, no text between players
            if crate::play::on() && !auth.is_admin {
                return Err(err("play_only", crate::play::CLOSED));
            }
            let text: String = msg["text"].as_str().unwrap_or("").trim().chars().take(500).collect();
            if text.is_empty() {
                return Ok(());
            }
            crate::restrict::message_ok(uid, &text, false, 0).map_err(|e| err("restricted", &e.1))?;
            let l = &g.lobbies[&id];
            let me = l.member(uid).cloned().unwrap();
            let watching = me.spectator || (l.state == "playing" && me.slot.is_none());
            for x in l.humans().filter(|x| l.can_talk(&me, x) && !crate::restrict::no_text(&x.user)) {
                send(state, &x.user, package, json!({ "op": "chat", "from": uid, "name": me.name, "text": text, "spectator": watching }));
            }
            // kept with the lobby (it moves into the space if the lobby is kept)
            let l = g.lobbies.get_mut(&id).unwrap();
            l.chat_log.push(json!({ "from": uid, "name": me.name, "text": text, "at": now_ms(), "spectator": watching }));
            if l.chat_log.len() > CHAT_KEEP {
                l.chat_log.remove(0);
            }
        }
        "vote_kick" => {
            let target = msg["user"].as_str().unwrap_or("").to_string();
            let l = g.lobbies.get_mut(&id).unwrap();
            let voters = l.humans().filter(|x| x.user != target && !x.spectator).count();
            let t = l.member_mut(&target).ok_or(err("not_found", "They're not in this lobby"))?;
            if t.offline_since.is_none() {
                return Err(err("not_away", "You can only vote to kick someone who's away"));
            }
            t.kick_votes.insert(uid.to_string());
            if t.kick_votes.len() * 2 > voters {
                remove_member(state, &mut g, &target, Some((uid, "Voted out while away"))).await;
            } else {
                push_lobby(state, l).await;
            }
        }
        "set_option" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let key = msg["key"].as_str().unwrap_or("").to_string();
            check_option(&m, &l.game, &key, &msg["value"])?;
            l.options.insert(key, msg["value"].clone());
            // a changed option means everyone confirms again
            let host = l.host.clone();
            for x in l.members.iter_mut().filter(|x| x.human() && x.user != host) {
                x.ready = false;
            }
            push_lobby(state, l).await;
        }
        "set_privacy" => {
            let p = msg["privacy"].as_str().filter(|p| ["open", "invite", "hidden"].contains(p)).ok_or(err("bad_privacy", "Open, invite or hidden"))?;
            let l = g.lobbies.get_mut(&id).unwrap();
            if p == "hidden" && !l.member(uid).and_then(|x| x.seat.as_deref()).map(|s| s.starts_with("personal")).unwrap_or(false) {
                return Err(err("hide_own_copy", "Only a lobby on your own copy of the game can be hidden. This one uses this Llamble's seats, so it shows in lists."));
            }
            // open: the origin's own rule unless one that isn't invite-only is already on
            if p == "open" {
                if l.join == "invite" {
                    l.join = l.origin.join_options().into_iter().find(|j| *j != "invite").unwrap_or("open").to_string();
                }
            } else {
                l.join = "invite".into();
            }
            l.hidden = p == "hidden";
            fix_reach(l);
            push_lobby(state, l).await;
        }
        "set_join" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let j = msg["join"].as_str().filter(|j| l.origin.join_options().contains(j)).ok_or(err("bad_join", "Not a way to join this lobby"))?;
            l.join = j.to_string();
            l.hidden = false;
            fix_reach(l);
            push_lobby(state, l).await;
        }
        "set_access" => {
            // who can get in (Llamble's "Who can join" sheet): invited people, or open with a
            // reach. A DM's or party's lobby is its people's, always; a space's follows the space.
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.origin.kind != "games" {
                return Err(match l.origin.kind.as_str() {
                    "space" => err("bad_access", "Who can come in is the space's setting"),
                    "dm" | "party" => err("bad_access", "This is its party's lobby: its people, always"),
                    _ => err("bad_access", "Who can join comes from the voice room it started in"),
                });
            }
            match msg["access"].as_str() {
                Some("invited") => {
                    l.join = "invite".into();
                    l.reach.clear();
                }
                Some("open") => {
                    l.reach = pick_reach(state, auth, &msg["reach"])?;
                    l.join = "open".into();
                }
                _ => return Err(err("bad_access", "Invited people, or open")),
            }
            l.hidden = false;
            push_lobby(state, l).await;
        }
        "set_preset" => {
            // a preset's values (Settings: most people never open it); options changed after
            // it show as changes in the summary
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.state == "playing" {
                return Err(err("playing", "Wait for this game to end"));
            }
            let p = msg["preset"].as_str().unwrap_or("").to_string();
            let vals = preset_values(&m, &l.game, &p).ok_or(err("bad_preset", "No such preset"))?;
            l.options.extend(vals);
            l.preset = Some(p);
            let host = l.host.clone();
            for x in l.members.iter_mut().filter(|x| x.human() && x.user != host) {
                x.ready = false;
            }
            push_lobby(state, l).await;
        }
        "end_series" => {
            // a series the host ends (`series.ends: "host"`): after the round being played, or
            // now when it's between rounds
            let l = g.lobbies.get_mut(&id).unwrap();
            let Some(sr) = l.series.as_mut() else { return Err(err("no_series", "No series is being played")) };
            if sr.ends != "host" {
                return Err(err("not_host_series", "This series ends by itself"));
            }
            sr.end_now = true;
            if l.round_due.is_some() {
                l.round_due = None;
                series_over(state, l).await;
            }
            push_lobby(state, l).await;
        }
        "voice_channel_new" => {
            // "+ New voice channel" (game lobbies): anyone in the lobby; they're in it now. Not
            // for someone holding a seat in a match (players stay in their team's voice).
            let l = g.lobbies.get_mut(&id).unwrap();
            if seated_in_match(l, uid) {
                return Err(err("playing", "Players stay in their team's voice during a match"));
            }
            if l.channels.len() >= MAX_CHANNELS {
                return Err(err("too_many", "This lobby has enough voice channels"));
            }
            let name: String = msg["name"].as_str().unwrap_or("").trim().chars().take(40).collect();
            let me = l.member(uid).map(|x| x.name.clone()).unwrap_or_default();
            let name = if name.is_empty() { format!("{me}'s channel") } else { name };
            let cid = new_id();
            l.channels.push(VoiceChannel { id: cid.clone(), name, by: uid.to_string(), private: msg["private"].as_bool().unwrap_or(false), invited: HashSet::from([uid.to_string()]) });
            if let Some(x) = l.member_mut(uid) {
                x.channel = Some(cid.clone());
            }
            push_lobby(state, l).await;
            send(state, uid, package, json!({ "op": "voice_channel", "id": cid }));
        }
        "voice_channel_join" => {
            // switch voice channels, like switching voice rooms: an extra channel, or back to
            // the lobby's (null)
            let l = g.lobbies.get_mut(&id).unwrap();
            let want = msg["id"].as_str().map(String::from);
            if let Some(c) = &want {
                let ch = l.channels.iter().find(|x| &x.id == c).ok_or(err("not_found", "That voice channel is gone"))?;
                if ch.private && !ch.invited.contains(uid) {
                    return Err(err("private", "That voice channel is private"));
                }
                if seated_in_match(l, uid) {
                    return Err(err("playing", "Players stay in their team's voice during a match"));
                }
            }
            if let Some(x) = l.member_mut(uid) {
                x.channel = want;
            }
            push_lobby(state, l).await;
        }
        "voice_channel_invite" => {
            // invite people from the lobby into a private voice channel (anyone in it may)
            let l = g.lobbies.get_mut(&id).unwrap();
            let c = msg["id"].as_str().unwrap_or("").to_string();
            let users: Vec<String> = msg["users"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).take(50).collect()).unwrap_or_default();
            let mine = l.member(uid).and_then(|x| x.channel.clone()) == Some(c.clone());
            let inlobby: HashSet<String> = l.humans().map(|x| x.user.clone()).collect();
            let ch = l.channels.iter_mut().find(|x| x.id == c).ok_or(err("not_found", "That voice channel is gone"))?;
            if !mine && ch.by != uid {
                return Err(err("not_in_channel", "Join the channel first"));
            }
            for u in users.into_iter().filter(|u| inlobby.contains(u)) {
                ch.invited.insert(u);
            }
            push_lobby(state, l).await;
        }
        "voice_channel_private" => {
            // its maker makes it private (only people invited from the lobby) or not
            let l = g.lobbies.get_mut(&id).unwrap();
            let c = msg["id"].as_str().unwrap_or("").to_string();
            let inside: Vec<String> = l.members.iter().filter(|x| x.channel.as_deref() == Some(c.as_str())).map(|x| x.user.clone()).collect();
            let ch = l.channels.iter_mut().find(|x| x.id == c).ok_or(err("not_found", "That voice channel is gone"))?;
            if ch.by != uid {
                return Err(err("not_yours", "Only whoever made it can change that"));
            }
            ch.private = msg["on"].as_bool().unwrap_or(true);
            // people already in it are in it
            ch.invited.extend(inside);
            push_lobby(state, l).await;
        }
        "keep" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let r = keep_lobby(state, auth, l, &m, &msg).await?;
            push_lobby(state, l).await;
            send(state, uid, package, json!({ "op": "kept", "kept": r }));
        }
        "voice_back" => {
            // back to the call the lobby started from (on), or into the lobby's own voice (off):
            // each person decides for themselves
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.origin.call().is_none() {
                return Err(err("no_call", "This lobby didn't start from a call"));
            }
            let on = msg["on"].as_bool().unwrap_or(true);
            if let Some(x) = l.member_mut(uid) {
                // back into the lobby's voice after tapping back to the call: the others joining
                // moves them again, so it ends by itself when those leave
                let rejoin = !on && x.stay_call;
                x.moved = !on && !rejoin;
                x.stay_call = on;
            }
            push_lobby(state, l).await;
        }
        "move_call" => {
            // "Move this call to the lobby": you move now; everyone else in your call is asked
            // (OK / Stay). Nobody is moved without saying OK.
            let Some(here) = state.hub.voice.get(uid).map(|v| v.channel_id.clone()) else {
                return Err(err("not_in_call", "You're not in a call"));
            };
            let l = g.lobbies.get_mut(&id).unwrap();
            let others: Vec<String> = state.hub.voice.iter().filter(|v| v.channel_id == here && v.user_id != uid).map(|v| v.user_id.clone()).collect();
            let from_name = l.member(uid).map(|x| x.name.clone()).unwrap_or_default();
            let game_name = game_of(&m, &l.game).and_then(|x| x["name"].as_str()).unwrap_or(&l.game).to_string();
            let gi = game_of(&m, &l.game).cloned().unwrap_or(Value::Null);
            let from_call = l.origin.call() == Some(&here);
            let mut members = vec![];
            let mut outside = vec![];
            for u in others {
                if crate::api::safety::blocked_either(state, uid, &u).await {
                    continue;
                }
                if let Some(gid) = &l.origin.guild {
                    if banned(state, gid, &u).await {
                        continue;
                    }
                }
                if l.member(&u).map(|x| x.moved).unwrap_or(false) {
                    continue;
                }
                if l.member(&u).is_some() {
                    members.push(u);
                } else if super::rating_allowed(state, &u, &gi).await {
                    l.invited.insert(u.clone());
                    outside.push(u);
                }
            }
            if from_call {
                // the lobby's own call: into the lobby's voice (the call is off for movers)
                if let Some(x) = l.member_mut(uid) {
                    x.moved = true;
                }
                push_lobby(state, l).await;
                let (lid, pkg, gm) = (l.id.clone(), l.package.clone(), l.game.clone());
                ask(state, &members, "move", &lid, &pkg, &gm, &game_name, uid, &from_name, Some(here.clone()));
                ask(state, &outside, "bring_move", &lid, &pkg, &gm, &game_name, uid, &from_name, Some(here));
            } else {
                // another call: they join the lobby and its voice (their app leaves the call)
                let (lid, pkg, gm) = (l.id.clone(), l.package.clone(), l.game.clone());
                let all: Vec<String> = members.into_iter().chain(outside).collect();
                ask(state, &all, "call_move", &lid, &pkg, &gm, &game_name, uid, &from_name, Some(here));
            }
        }
        "still_here" => {
            // the answer to "Still here?" (any call does it; this one does nothing else)
        }
        "let_in" => {
            // the host lets in someone who asked: they're invited, and their app joins
            let l = g.lobbies.get_mut(&id).unwrap();
            let who = msg["user"].as_str().unwrap_or("").to_string();
            if l.join_asks.remove(&who).is_none() {
                return Err(err("not_asked", "They didn't ask to join"));
            }
            l.invited.insert(who.clone());
            let game_name = game_of(&m, &l.game).and_then(|x| x["name"].as_str()).unwrap_or(&l.game).to_string();
            let host_name = l.member(uid).map(|x| x.name.clone()).unwrap_or_default();
            let (lid, pkg, gm) = (l.id.clone(), l.package.clone(), l.game.clone());
            ask(state, &[who], "let_in", &lid, &pkg, &gm, &game_name, uid, &host_name, None);
        }
        "listen_team" => {
            // a spectator picks the team to listen to ("Spectators hear: the teams"), or none
            let l = g.lobbies.get_mut(&id).unwrap();
            let count = l.teams.as_ref().map(|t| t.count_max).unwrap_or(0);
            let t = match &msg["team"] {
                Value::Null => None,
                v => Some(v.as_u64().map(|t| t as usize).filter(|t| *t < count).ok_or(err("bad_team", "No such team"))?),
            };
            let me = l.member(uid).ok_or(err("no_lobby", "You're not in a lobby"))?;
            if t.is_some() && !(me.spectator || me.slot.is_none()) {
                return Err(err("not_spectator", "Only spectators listen to a team"));
            }
            if let Some(x) = l.member_mut(uid) {
                x.listen_team = t;
            }
            push_lobby(state, l).await;
        }
        "set_listener" => {
            // a competitive game: the host trusts a spectator to listen to the teams
            let l = g.lobbies.get_mut(&id).unwrap();
            let who = msg["user"].as_str().unwrap_or("").to_string();
            if l.member(&who).is_none() {
                return Err(err("not_member", "They're not in this lobby"));
            }
            if msg["on"].as_bool().unwrap_or(true) {
                l.listeners.insert(who);
            } else {
                l.listeners.remove(&who);
            }
            push_lobby(state, l).await;
        }
        "set_setting" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let key = msg["key"].as_str().unwrap_or("").to_string();
            let v = check_setting(&m, &l.game, &key, &msg["value"])?;
            if l.rotation == "tournament" && (key == "team_voice" || key == "team_voice_required") && v == json!(false) {
                return Err(err("tournament_voice", "Tournaments always use team voice"));
            }
            l.settings.insert(key.clone(), v.clone());
            let gmodes = game_of(&m, &l.game).map(spectate_modes).unwrap_or_default();
            if key == "talk_to_players" && v == json!(true) {
                // talking to players turns free look off (the host can turn it back on)
                l.settings.insert("free_look".into(), json!(false));
                sync_free_look(&mut l.settings, &gmodes, "free_look");
            } else {
                sync_free_look(&mut l.settings, &gmodes, &key);
            }
            if key == "spectators" && v == json!(false) {
                // spectators out: back to the lobby as members without a slot
                for x in l.members.iter_mut().filter(|x| x.spectator) {
                    x.spectator = false;
                    x.waiting = true;
                }
            }
            push_lobby(state, l).await;
            if key == "spectators" && v == json!(false) {
                let waiters: Vec<String> = l.members.iter().filter(|x| x.waiting && x.seat.is_none()).map(|x| x.user.clone()).collect();
                for w in waiters {
                    if let Some(seat) = acquire(state, &mut g, package, &m, &w, Some(&id)).await {
                        seat_waiter(state, &mut g, package, &w, &seat).await;
                    } else {
                        enqueue(state, &mut g, package, &w, Some(id.clone()));
                    }
                }
            }
        }
        "kick" => {
            let target = msg["user"].as_str().unwrap_or("").to_string();
            if target == uid {
                return Err(err("bad_request", "Use Leave instead"));
            }
            let is_bot = g.lobbies[&id].member(&target).map(|x| !x.human()).ok_or(err("not_found", "They're not in this lobby"))?;
            if is_bot {
                let l = g.lobbies.get_mut(&id).unwrap();
                l.members.retain(|x| x.user != target);
                push_lobby(state, l).await;
            } else {
                remove_member(state, &mut g, &target, Some((uid, "Removed by the host"))).await;
            }
        }
        "add_bot" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let gi = game_of(&m, &l.game).cloned().unwrap_or(Value::Null);
            if !gi["bots"]["fill"].as_bool().unwrap_or(false) {
                return Err(err("no_bots", "This game has no computer players"));
            }
            if l.state == "playing" {
                return Err(err("playing", "Wait for this game to end"));
            }
            if l.tournament_on() {
                return Err(err("tournament_on", "Not during a tournament"));
            }
            let max = slots_max(&m, &l.game);
            let s = match (&l.teams, msg["team"].as_u64()) {
                // {team, role, level}: that team's role (only roles the computer can play)
                (Some(t), Some(team)) => {
                    let team = team as usize;
                    if team >= t.count_max {
                        return Err(err("bad_team", "No such team"));
                    }
                    let ri = msg["role"].as_str().and_then(|r| t.role_index(r)).ok_or(err("bad_role", "No such role"))?;
                    if !t.roles[ri].bot {
                        return Err(err("no_bots", "The computer can't play that role"));
                    }
                    t.slot(team, ri)
                }
                _ => {
                    let s = msg["slot"].as_u64().map(|s| s as usize).filter(|s| *s < max).ok_or(err("bad_slot", "No such slot"))?;
                    if let Some(t) = &l.teams {
                        if !t.valid(s) || !t.role_of(s).map(|r| r.bot).unwrap_or(false) {
                            return Err(err("bad_slot", "The computer can't play that slot"));
                        }
                    }
                    s
                }
            };
            let levels: Vec<i64> = gi["bots"]["levels"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or(vec![1]);
            let lv = msg["level"].as_i64().filter(|l| levels.contains(l)).ok_or(err("bad_level", "No such level"))?;
            if let Some(x) = l.at(s) {
                if x.human() {
                    return Err(err(if l.teams.is_some() { "role_taken" } else { "taken" }, "Someone is in that slot"));
                }
            }
            l.members.retain(|x| !(x.bot.is_some() && x.slot == Some(s)));
            let names = gi["bots"]["level_names"].as_array().cloned().unwrap_or_default();
            let lname = names.get((lv - 1).max(0) as usize).and_then(|n| n.as_str()).unwrap_or("Computer").to_string();
            l.members.push(Member {
                user: format!("bot{s}"), name: format!("Computer · {lname}"), slot: Some(s), spectator: false, ready: true, bot: Some(lv), seat: None,
                waiting: false, offline_since: None, joined: now_ms(), watch: Value::Null, kick_votes: HashSet::new(), sit_out: false, moved: false, stay_call: false, listen_team: None, channel: None, download: None,
            });
            push_lobby(state, l).await;
        }
        "start" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.state == "playing" {
                return Err(err("playing", "The game is already on"));
            }
            if l.tournament_on() {
                return Err(err("tournament_on", "The tournament starts each match"));
            }
            start_game(state, l).await?;
        }
        "rematch" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.state != "ended" {
                return Err(err("not_ended", "The game isn't over"));
            }
            if l.tournament_on() {
                return Err(err("tournament_on", "The tournament starts each match"));
            }
            // the queue fills any free slots first
            let max = slots_max(&m, &l.game);
            l.normalize_queue();
            l.fill_from_queue(max);
            start_game(state, l).await?;
        }
        "set_status" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let me = l.member(uid).cloned().unwrap();
            if l.host != uid && (me.slot.is_none() || me.spectator) {
                return Err(err("not_player", "Only the host or a player can set the status"));
            }
            let st = clean_status(&msg)?;
            if l.status != st {
                l.status = st;
                push_lobby(state, l).await;
            }
        }
        "queue_join" => {
            let (spectating, has_slot, on) = {
                let l = &g.lobbies[&id];
                let me = l.member(uid).unwrap();
                (me.spectator, me.slot.is_some(), l.tournament_on())
            };
            if on {
                return Err(err("tournament_on", "Wait for the tournament to finish"));
            }
            if has_slot {
                return Ok(());
            }
            if spectating {
                // watching holds no seat: get one (or wait in line for one)
                let seat = acquire(state, &mut g, package, &m, uid, Some(&id)).await;
                let waiting = seat.is_none();
                let l = g.lobbies.get_mut(&id).unwrap();
                let x = l.member_mut(uid).unwrap();
                x.spectator = false;
                x.seat = seat;
                x.waiting = waiting;
                if waiting {
                    enqueue(state, &mut g, package, uid, Some(id.clone()));
                }
            }
            let l = g.lobbies.get_mut(&id).unwrap();
            l.member_mut(uid).unwrap().sit_out = false;
            push_lobby(state, l).await;
        }
        "queue_leave" => {
            // "Just watch": out of the queue (and out of a slot between rounds), seat kept
            let l = g.lobbies.get_mut(&id).unwrap();
            let playing = l.state == "playing";
            let x = l.member_mut(uid).unwrap();
            if x.slot.is_some() && playing {
                return Err(err("playing", "You're playing this game"));
            }
            x.slot = None;
            x.sit_out = true;
            x.ready = false;
            push_lobby(state, l).await;
        }
        "set_addon" => {
            // the host turns an add-on on or off for the next match (everyone playing must be
            // covered when it starts; the game never decides that)
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.host != uid {
                return Err(err("not_host", "Only the host does that"));
            }
            if l.state == "playing" {
                return Err(err("playing", "Wait for this game to end"));
            }
            let a = msg["id"].as_str().unwrap_or("").to_string();
            let on = msg["on"].as_bool().unwrap_or(true);
            let installed = super::installed_addons(state, package).await;
            let Some((_, _, am)) = installed.iter().find(|(x, _, _)| *x == a) else {
                return Err(err("no_addon", "That add-on isn't on this Llamble"));
            };
            if !super::licenses::accepts(&m, am) {
                return Err(err("no_addon", "This game doesn't take that add-on"));
            }
            if !on && game_of(&m, &l.game).and_then(|x| x["addon"].as_str()) == Some(a.as_str()) {
                return Err(err("addon_game", "This lobby's game comes with that add-on"));
            }
            l.addons.retain(|x| *x != a);
            if on {
                l.addons.push(a);
            }
            let host = l.host.clone();
            for x in l.members.iter_mut().filter(|x| x.human() && x.user != host) {
                x.ready = false;
            }
            push_lobby(state, l).await;
        }
        "set_rotation" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let r = msg["rotation"].as_str().unwrap_or("").to_string();
            let gi = game_of(&m, &l.game).cloned().unwrap_or(Value::Null);
            if !rotations(&gi).contains(&r) {
                return Err(err("bad_rotation", "This game doesn't rotate that way"));
            }
            if l.tournament_on() {
                return Err(err("tournament_on", "End the tournament first"));
            }
            if r == "tournament" {
                tournament_check(&m, &l.game, l.state == "playing")?;
                if l.tournament.is_none() {
                    l.tournament = Some(Tournament::new("single", "join", 1));
                }
            } else {
                l.tournament = None;
            }
            l.rotation = r;
            push_lobby(state, l).await;
            push_tournament(state, l);
        }
        "tournament_create" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            tournament_check(&m, &l.game, l.state == "playing")?;
            // tournaments (like ranked play) need a Llamble-run server
            let (mode, _) = hosting::for_guild(state, l.origin.guild.as_deref()).await;
            let hl = hosting::hosting_of(&m, &l.game);
            let p = hosting::plan(&hosting::Inputs { mode: &mode, exception: hosting::exception(state, &l.package, &l.game), hosting: &hl, room: true, can_host: true, external: None });
            if !matches!(p, Ok(hosting::Plan::Llamble)) {
                return Err(err("needs_llamble", "Tournaments need a Llamble-run server"));
            }
            if l.tournament_on() {
                return Err(err("tournament_on", "A tournament is already on"));
            }
            let format = msg["format"].as_str().unwrap_or("single");
            let seeding = msg["seeding"].as_str().unwrap_or("join");
            let best_of = msg["best_of"].as_u64().unwrap_or(1) as u32;
            if !tournament::FORMATS.contains(&format) || !tournament::SEEDINGS.contains(&seeding) || !tournament::BEST_OF.contains(&best_of) {
                return Err(err("bad_tournament", "Single elimination or round robin; join order or random; best of 1, 3, 5 or 7"));
            }
            l.tournament = Some(Tournament::new(format, seeding, best_of));
            l.rotation = "tournament".into();
            push_lobby(state, l).await;
            push_tournament(state, l);
        }
        "tournament_start" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            tournament_check(&m, &l.game, l.state == "playing")?;
            match &l.tournament {
                None => return Err(err("no_tournament", "Set up a tournament first")),
                Some(t) if t.running() => return Err(err("tournament_on", "The tournament is already on")),
                _ => {}
            }
            // everyone here who isn't watching, in the order they joined
            let mut es: Vec<&Member> = l.members.iter().filter(|x| x.human() && !x.spectator && !x.sit_out && x.seat.is_some()).collect();
            es.sort_by_key(|x| x.joined);
            let entrants: Vec<(String, String)> = es.into_iter().map(|x| (x.user.clone(), x.name.clone())).collect();
            if entrants.len() < 2 {
                return Err(err("not_enough", "A tournament needs at least two players"));
            }
            l.tournament.as_mut().unwrap().start(entrants);
            l.queue.clear();
            start_match(state, l).await;
        }
        "tournament_cancel" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            l.tournament = None;
            l.rotation = "hold".into();
            l.match_due = None;
            for x in l.members.iter_mut() {
                x.sit_out = false;
            }
            push_lobby(state, l).await;
            push_tournament(state, l);
        }
        "pick_team" => {
            let (t, slot) = {
                let l = &g.lobbies[&id];
                let t = l.teams.clone().ok_or(err("no_teams", "This game has no teams"))?;
                let team = msg["team"].as_u64().map(|x| x as usize).filter(|x| *x < t.count_max).ok_or(err("bad_team", "No such team"))?;
                if l.tournament_on() {
                    return Err(err("tournament_on", "The tournament decides who plays"));
                }
                let me = l.member(uid).unwrap();
                let late_ok = l.late_join() && (me.slot.is_none() || me.spectator);
                if l.state == "playing" && !late_ok {
                    return Err(err("playing", "Wait for this game to end"));
                }
                let free = |r: usize| l.at(t.slot(team, r)).map(|x| x.user == uid).unwrap_or(true);
                let ri = match msg["role"].as_str() {
                    Some(r) => t.role_index(r).ok_or(err("bad_role", "No such role"))?,
                    None => (0..t.roles.len()).find(|r| free(*r)).ok_or(err("team_full", "That team is full"))?,
                };
                if !free(ri) {
                    if !(0..t.roles.len()).any(free) {
                        return Err(err("team_full", "That team is full"));
                    }
                    return Err(err("role_taken", "Someone has that role"));
                }
                let slot = t.slot(team, ri);
                (t, slot)
            };
            let _ = t;
            let (spectating, has_seat) = {
                let me = g.lobbies[&id].member(uid).unwrap();
                (me.spectator, me.seat.is_some())
            };
            if spectating || !has_seat {
                let Some(seat) = acquire(state, &mut g, package, &m, uid, Some(&id)).await else {
                    enqueue(state, &mut g, package, uid, Some(id.clone()));
                    return Err(err("no_seat", "All seats are in use. You're in line for the next one."));
                };
                let x = g.lobbies.get_mut(&id).unwrap().member_mut(uid).unwrap();
                x.seat = Some(seat);
                x.spectator = false;
                x.waiting = false;
            }
            let l = g.lobbies.get_mut(&id).unwrap();
            let x = l.member_mut(uid).unwrap();
            x.slot = Some(slot);
            x.sit_out = false;
            push_lobby(state, l).await;
        }
        "move_member" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let t = l.teams.clone().ok_or(err("no_teams", "This game has no teams"))?;
            if l.state == "playing" {
                return Err(err("playing", "Wait for this game to end"));
            }
            if l.tournament_on() {
                return Err(err("tournament_on", "The tournament decides who plays"));
            }
            let target = msg["user"].as_str().unwrap_or("").to_string();
            let who = l.member(&target).cloned().ok_or(err("not_found", "They're not in this lobby"))?;
            if who.spectator || (who.human() && who.seat.is_none()) {
                return Err(err("watching", "They're watching (or waiting for a seat)"));
            }
            let team = msg["team"].as_u64().map(|x| x as usize).filter(|x| *x < t.count_max).ok_or(err("bad_team", "No such team"))?;
            let free = |r: usize| l.at(t.slot(team, r)).map(|x| x.user == target).unwrap_or(true);
            let ri = match msg["role"].as_str() {
                Some(r) => t.role_index(r).ok_or(err("bad_role", "No such role"))?,
                None => (0..t.roles.len()).find(|r| free(*r)).ok_or(err("team_full", "That team is full"))?,
            };
            if !free(ri) {
                return Err(err("role_taken", "Someone has that role"));
            }
            if who.bot.is_some() && !t.roles[ri].bot {
                return Err(err("no_bots", "The computer can't play that role"));
            }
            let slot = t.slot(team, ri);
            let x = l.member_mut(&target).unwrap();
            x.slot = Some(slot);
            x.sit_out = false;
            if x.bot.is_some() {
                x.user = format!("bot{slot}");
            }
            push_lobby(state, l).await;
        }
        "set_team_name" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let t = l.teams.clone().ok_or(err("no_teams", "This game has no teams"))?;
            let team = msg["team"].as_u64().map(|x| x as usize).filter(|x| *x < t.count_max).ok_or(err("bad_team", "No such team"))?;
            let custom = t.names.as_str() == Some("custom");
            let captain = l.teams_json()[team]["captain"].as_str() == Some(uid);
            if !is_host && !(custom && captain) {
                return Err(err("not_host", "Only the host (or the team's captain) can name a team"));
            }
            let name: String = msg["name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(24).collect();
            if name.is_empty() {
                l.team_names.remove(&team);
            } else {
                l.team_names.insert(team, name);
            }
            push_lobby(state, l).await;
        }
        "balance_teams" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let t = l.teams.clone().ok_or(err("no_teams", "This game has no teams"))?;
            if l.state == "playing" {
                return Err(err("playing", "Wait for this game to end"));
            }
            if l.tournament_on() {
                return Err(err("tournament_on", "The tournament decides who plays"));
            }
            // everyone playing, in the order they joined, spread over as few teams as fit them
            // (the computer players make room)
            let mut ps: Vec<(i64, String)> = l.members.iter().filter(|x| x.human() && !x.spectator && x.slot.is_some()).map(|x| (x.joined, x.user.clone())).collect();
            ps.sort();
            let per = t.roles.len().max(1);
            let k = ps.len().div_ceil(per).clamp(t.count_min, t.count_max);
            l.members.retain(|x| x.human());
            for (i, (_, u)) in ps.iter().enumerate() {
                let (team, ri) = (i % k, i / k);
                let x = l.member_mut(u).unwrap();
                x.slot = if ri < per { Some(t.slot(team, ri)) } else { None };
            }
            push_lobby(state, l).await;
        }
        "coord_ended" => {
            // a coordinated game's host reports the result (its own netcode ran the match);
            // it counts as a match hosted by a player
            let l = g.lobbies.get_mut(&id).unwrap();
            let is_host = l.hosted.as_ref().map(|h| h.kind == "coordinated" && h.host == uid).unwrap_or(false);
            if !is_host {
                return Err(err("not_host", "Only the player hosting the game reports its result"));
            }
            if l.state != "playing" || msg["session"].as_str() != l.table.as_deref() {
                return Err(err("not_playing", "The game hasn't started"));
            }
            let outcome = msg["outcome"].clone();
            if !outcome.is_object() || outcome.to_string().len() > 32 * 1024 {
                return Err(err("bad_outcome", "The outcome is an object, up to 32 KB"));
            }
            if let Some(t) = l.table.clone() {
                hostlink::coord_close(&t);
            }
            rt_ended(state, l, outcome).await;
        }
        "game_ended" => {
            // a local game (nothing runs for it here) reports its own end: any of its players
            let l = g.lobbies.get_mut(&id).unwrap();
            if !l.local || l.state != "playing" || msg["session"].as_str().map(|s| Some(s) != l.table.as_deref()).unwrap_or(false) {
                return Err(err("not_playing", "The game hasn't started"));
            }
            if !l.round.iter().any(|(_, u)| u == uid) {
                return Err(err("not_playing", "Only its players end the game"));
            }
            let outcome = if msg["outcome"].is_object() { msg["outcome"].clone() } else { json!({}) };
            if outcome.to_string().len() > 32 * 1024 {
                return Err(err("bad_outcome", "The outcome is an object, up to 32 KB"));
            }
            rt_ended(state, l, outcome).await;
        }
        "stop" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.state != "playing" {
                return Err(err("not_playing", "The game hasn't started"));
            }
            if l.local {
                // nothing runs to ask: the match just ends (no result)
                rt_ended(state, l, json!({ "aborted": "stopped" })).await;
                return Ok(());
            }
            let Some(t) = l.table.clone().filter(|_| l.rt.is_some()) else {
                return Err(err("not_available", "Only real-time games can be stopped"));
            };
            if !rt::stop(&t, Some(uid), "host") {
                return Err(err("server_stopped", "The game's server stopped"));
            }
            let host = l.host.clone();
            for x in l.members.iter().filter(|x| x.human()) {
                send(state, &x.user, &l.package, json!({ "op": "notice", "code": "stopping", "text": "The host stopped the game", "by": host }));
            }
        }
        "blob_put" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            blob_put(state, l, uid, &msg).await?;
        }
        "blob_get" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let bid = msg["id"].as_str().unwrap_or("");
            let b = l.blobs.iter().find(|b| b.id == bid).cloned().ok_or(err("not_found", "No such blob"))?;
            let me = l.member(uid).cloned().unwrap();
            if !blob_readable(l, &b, &me) {
                return Err(err("not_allowed", "That blob isn't shared with you"));
            }
            let data = blobs::read(state, &b).await.ok_or(err("not_found", "No such blob"))?;
            send(state, uid, package, json!({ "op": "blob_data", "id": b.id, "data": data }));
        }
        _ => return Err(err("bad_request", &format!("Unknown call {op}"))),
    }
    Ok(())
}

// ---------------------------------------------------------------- keeping a lobby, game spaces

/// "Keep it…": the lobby becomes a space in a server (private: its people plus anyone chosen;
/// public: the whole server), or the first space of a new server (everyone in the lobby a
/// member). Both start like the lobby was: an invited-people lobby makes a private space, or an
/// invite-only server; an open lobby makes a public space, or an open server. Its people and
/// chat move in. A kept lobby is a place to meet with a fixed link: it never keeps the game
/// running.
async fn keep_lobby(state: &Shared, auth: &AuthUser, l: &mut Lobby, m: &Value, msg: &Value) -> Result<Value, (String, String)> {
    if l.origin.kind == "space" {
        return Err(err("kept", "This lobby already lives in a space"));
    }
    let game_name = game_of(m, &l.game).and_then(|g| g["name"].as_str()).unwrap_or(&l.game).to_string();
    let host_name = l.member(&auth.id).map(|x| x.name.clone()).unwrap_or_default();
    let name: String = msg["name"].as_str().map(|n| n.trim().chars().take(100).collect()).filter(|n: &String| !n.is_empty()).unwrap_or_else(|| game_name.clone());
    // the lobby's people: everyone in it, and the people invited (they stay until they leave)
    let mut people: Vec<String> = l.humans().map(|x| x.user.clone()).collect();
    for u in &l.invited {
        if !people.contains(u) {
            people.push(u.clone());
        }
    }
    let open = l.join == "open";
    let now = now_ms();
    let (gid, cid, left_out) = match msg["as"].as_str() {
        Some("space") => {
            let gid = msg["guild"].as_str().ok_or(err("bad_keep", "Pick a server"))?.to_string();
            let p = crate::perms::guild_perms(&state.db, &gid, &auth.id).await.unwrap_or(0);
            if p & crate::perms::VIEW == 0 {
                return Err(err("not_member", "You're not in that server"));
            }
            if p & crate::perms::MANAGE_CHANNELS == 0 {
                return Err(err("not_allowed", "You can't add spaces in that server"));
            }
            // starts like the lobby was: invited people make a private space
            let access = msg["access"].as_str().unwrap_or(if open { "public" } else { "private" }).to_string();
            if access != "public" && access != "private" {
                return Err(err("bad_keep", "A private space or a public one"));
            }
            let cid = new_id();
            let pos: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(position)+1, 0) FROM channels WHERE guild_id = ? AND parent_id IS NULL").bind(&gid).fetch_one(&state.db).await.unwrap_or(0);
            sqlx::query("INSERT INTO channels (id, guild_id, kind, name, topic, parent_id, position, created_at, app_id, game) VALUES (?,?, 'game', ?, '', NULL, ?, ?, ?, ?)")
                .bind(&cid).bind(&gid).bind(&name).bind(pos).bind(now).bind(&l.package).bind(&l.game)
                .execute(&state.db).await.map_err(|_| err("keep", "The space couldn't be made"))?;
            let mut left_out = vec![];
            let mut in_server = vec![];
            for u in &people {
                let member: Option<i64> = sqlx::query_scalar("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?").bind(&gid).bind(u).fetch_optional(&state.db).await.ok().flatten();
                if member.is_some() {
                    in_server.push(u.clone());
                } else {
                    left_out.push(u.clone());
                }
            }
            if access == "private" {
                // the lobby's people (in the server), plus anyone chosen
                let mut chosen = in_server.clone();
                for u in msg["members"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>()).unwrap_or_default() {
                    if !chosen.contains(&u) {
                        chosen.push(u);
                    }
                }
                crate::api::guilds::set_space_access(state, &gid, &cid, "private", &chosen, &[]).await.map_err(|_| err("keep", "The space couldn't be made"))?;
            }
            (gid, cid, left_out)
        }
        Some("server") => {
            if state.s().guild_create != "all" && !auth.is_admin {
                return Err(err("not_allowed", "Only admins make servers on this Llamble"));
            }
            let gname: String = msg["server_name"].as_str().map(|n| n.trim().chars().take(100).collect()).filter(|n: &String| !n.is_empty()).unwrap_or_else(|| format!("{host_name}'s {game_name}"));
            let gid = new_id();
            // an open lobby makes an open server; invited people make an invite-only one
            let mode = if open { "open" } else { "invite" };
            let mut tx = state.db.begin().await.map_err(|_| err("keep", "The server couldn't be made"))?;
            let r: Result<(), sqlx::Error> = async {
                sqlx::query("INSERT INTO guilds (id, name, owner_id, created_at, highlights_auto_pictures) VALUES (?,?,?,?,0)").bind(&gid).bind(&gname).bind(&auth.id).bind(now).execute(&mut *tx).await?;
                sqlx::query("INSERT INTO roles (id, guild_id, name, permissions, position) VALUES (?,?,?,?,0)").bind(&gid).bind(&gid).bind("@everyone").bind(crate::perms::DEFAULT_EVERYONE).execute(&mut *tx).await?;
                sqlx::query("INSERT INTO members (guild_id, user_id, joined_at) VALUES (?,?,?)").bind(&gid).bind(&auth.id).bind(now).execute(&mut *tx).await?;
                sqlx::query("UPDATE guilds SET join_mode = ?, listed_at = CASE WHEN ? <> 'invite' THEN ? ELSE NULL END WHERE id = ?").bind(mode).bind(mode).bind(now).bind(&gid).execute(&mut *tx).await?;
                Ok(())
            }
            .await;
            r.map_err(|_| err("keep", "The server couldn't be made"))?;
            let cid = new_id();
            // the lobby is its first space (public: everyone in the server was in the lobby)
            sqlx::query("INSERT INTO channels (id, guild_id, kind, name, topic, parent_id, position, created_at, app_id, game) VALUES (?,?, 'game', ?, '', NULL, 0, ?, ?, ?)")
                .bind(&cid).bind(&gid).bind(&name).bind(now).bind(&l.package).bind(&l.game)
                .execute(&mut *tx).await.map_err(|_| err("keep", "The server couldn't be made"))?;
            tx.commit().await.map_err(|_| err("keep", "The server couldn't be made"))?;
            let _ = crate::api::guilds::add_preset_roles(state, &gid).await;
            if let Ok(p) = crate::api::guilds::guild_payload_for(state, &gid, &auth.id).await {
                state.hub.send_user(&auth.id, "GUILD_CREATE", &p);
            }
            // everyone in the lobby becomes a member (a server's own rules still apply)
            let mut left_out = vec![];
            for u in l.humans().map(|x| x.user.clone()).collect::<Vec<_>>() {
                if u != auth.id && crate::api::guilds::add_member(state, &gid, &u).await.is_err() {
                    left_out.push(u);
                }
            }
            (gid, cid, left_out)
        }
        _ => return Err(err("bad_keep", "As a space in a server, or as a new server")),
    };
    // the lobby's chat moves in, in order, as its people's messages
    for (i, c) in l.chat_log.iter().enumerate() {
        let at = c["at"].as_i64().unwrap_or(now);
        let mid = ulid::Ulid::from_parts(at.max(0) as u64, ((rand::random::<u64>() as u128) << 32) | i as u128).to_string().to_lowercase();
        let _ = sqlx::query("INSERT INTO messages (id, channel_id, author_id, content, created_at) VALUES (?,?,?,?,?)")
            .bind(&mid).bind(&cid).bind(c["from"].as_str().unwrap_or("")).bind(c["text"].as_str().unwrap_or("")).bind(at)
            .execute(&state.db).await;
    }
    if let Ok(ch) = crate::models::load_channel(&state.db, &cid).await {
        state.emit_space(&ch, "CHANNEL_CREATE", &ch).await;
    }
    let gname: Option<String> = sqlx::query_scalar("SELECT name FROM guilds WHERE id = ?").bind(&gid).fetch_optional(&state.db).await.ok().flatten();
    // the lobby lives in the space now: whoever may come into the space may come in
    l.origin = Origin { kind: "space".into(), channel: Some(cid.clone()), guild: Some(gid.clone()), name: Some(name.clone()) };
    l.join = "space".into();
    l.reach.clear();
    l.hidden = false;
    let mut names = vec![];
    for u in &left_out {
        names.push(display_name(state, u).await);
    }
    Ok(json!({ "channel": cid, "guild": gid, "guild_name": gname, "name": name, "left_out": names }))
}

/// Someone comes into a game space: a visit counted (for "usually comes").
async fn visited(state: &Shared, channel: &str, uid: &str) {
    let _ = sqlx::query("INSERT INTO game_space_visits (channel_id, user_id, visits, last_at) VALUES (?,?,1,?) ON CONFLICT(channel_id, user_id) DO UPDATE SET visits = visits + 1, last_at = excluded.last_at")
        .bind(channel).bind(uid).bind(now_ms()).execute(&state.db).await;
}

/// Opening a game or app from the library: the places to pick from. Open lobbies (this
/// Llamble, sister Llambles, the network), your lobbies and invites, the spaces for this game
/// in your servers (the same place every time: who usually comes, who's here now), and what
/// you may offer a new lobby (the reaches the admin allows).
pub async fn places(state: &Shared, auth: &AuthUser, package: &str, adult: bool) -> Value {
    let Some((_, m)) = super::active_for(state, package, &auth.id).await else { return Value::Null };
    let g = G.lock().await;
    let mut here = vec![];
    let mut mine = vec![];
    let mut ls: Vec<&Lobby> = g.lobbies.values().filter(|l| l.package == package).collect();
    ls.sort_by_key(|l| l.members.first().map(|m| m.joined).unwrap_or(0));
    for l in ls {
        let me = l.member(&auth.id).is_some();
        let invited = l.invited.contains(&auth.id);
        let party = l.join == "members" && dm_member(state, l.origin.channel.as_deref().unwrap_or(""), &auth.id).await;
        let Some(mut v) = visible(state, l, &auth.id, auth.is_kid, &m, adult).await else { continue };
        v["mine"] = json!(me);
        v["invited"] = json!(invited);
        v["game_name"] = game_of(&m, &l.game).and_then(|x| x["name"].as_str()).map(|x| json!(x)).unwrap_or(Value::Null);
        if l.origin.kind == "space" {
            continue;
        }
        if me || invited || party {
            v["origin_name"] = json!(l.origin.name);
            mine.push(v);
        } else if l.join == "open" && l.reach.iter().any(|r| r == "here") {
            here.push(v);
        }
    }
    // spaces for this game in your servers
    let rows: Vec<(String, String, Option<String>, String, String)> = sqlx::query_as(
        "SELECT c.id, c.guild_id, c.game, c.name, g.name FROM channels c JOIN guilds g ON g.id = c.guild_id JOIN members mb ON mb.guild_id = c.guild_id AND mb.user_id = ?
         WHERE c.kind = 'game' AND c.app_id = ? ORDER BY g.name, c.position",
    )
    .bind(&auth.id)
    .bind(package)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut spaces = vec![];
    for (cid, gid, game, name, gname) in rows {
        let Ok(ch) = crate::models::load_channel(&state.db, &cid).await else { continue };
        if !crate::perms::sees_space(&state.db, &ch, &auth.id).await {
            continue;
        }
        let lobby = g.lobbies.values().find(|l| l.origin.kind == "space" && l.origin.channel.as_deref() == Some(cid.as_str()));
        let here_now: Vec<String> = lobby.map(|l| l.humans().map(|x| x.name.clone()).collect()).unwrap_or_default();
        let usually: Vec<String> = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(u.display_name, ''), u.username) FROM game_space_visits v JOIN users u ON u.id = v.user_id WHERE v.channel_id = ? ORDER BY v.visits DESC, v.last_at DESC LIMIT 4",
        )
        .bind(&cid)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        spaces.push(json!({
            "channel": cid, "guild": gid, "guild_name": gname, "name": name, "game": game, "access": ch.access, "locked": ch.locked,
            "here": here_now, "usually": usually, "lobby": lobby.map(|l| l.id.clone()), "state": lobby.map(|l| l.state.clone()),
        }));
    }
    json!({
        "package": package,
        // sister Llambles and the network aren't connected to this Llamble yet: their lists are
        // empty until they are
        "open": { "here": here, "sisters": [], "network": [] },
        "mine": mine,
        "spaces": spaces,
        "reach_allowed": reach_allowed(state, auth),
    })
}

/// A lobby's chat so far (the people in it see it when they open the lobby page).
fn chat_for(l: &Lobby, uid: &str) -> Vec<Value> {
    if crate::restrict::no_text(uid) {
        return vec![];
    }
    let Some(me) = l.member(uid) else { return vec![] };
    let me = me.clone();
    l.chat_log
        .iter()
        .filter(|c| {
            // spectators' lines during a match stay with the spectators (like when they were sent)
            let sp = c["spectator"].as_bool().unwrap_or(false);
            let i_watch = me.spectator || me.slot.is_none();
            !sp || i_watch || l.settings.get("talk_to_players").and_then(|v| v.as_bool()).unwrap_or(false) || l.state != "playing"
        })
        .rev()
        .take(100)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

/// They hung up (or joined another call): out of any extra voice channel. They stay in the
/// lobby (here, in the chat, playing).
pub async fn hung_up(state: &Shared, uid: &str) {
    let mut g = G.lock().await;
    let Some(id) = g.by_user.get(uid).cloned() else { return };
    let Some(l) = g.lobbies.get_mut(&id) else { return };
    let was = l.member_mut(uid).and_then(|x| x.channel.take()).is_some();
    if was {
        push_lobby(state, l).await;
    }
}

/// Their call ended for them (hung up, or went to another one): if they had moved out of this
/// lobby's call into its voice, that is over too. Otherwise calling back would turn the new call
/// off again for as long as the lobby stays open.
pub async fn left_call(state: &Shared, uid: &str, channel: &str) {
    let mut g = G.lock().await;
    // following another lobby's voice from this call is over too
    for l in g.lobbies.values_mut() {
        if l.origin.call().map(|c| c == channel).unwrap_or(false) && l.followers.remove(uid) {
            voice_sync(state, l);
        }
    }
    let Some(id) = g.by_user.get(uid).cloned() else { return };
    let Some(l) = g.lobbies.get_mut(&id) else { return };
    if l.origin.call().map(|c| c != channel).unwrap_or(true) {
        return;
    }
    let was = l.member_mut(uid).map(|x| std::mem::replace(&mut x.moved, false) | std::mem::replace(&mut x.stay_call, false)).unwrap_or(false);
    if was {
        push_lobby(state, l).await;
    }
}

// ---------------------------------------------------------------- blobs

/// A member stores a blob with the session: limits, then the referee or the game's server says
/// who else may read it.
async fn blob_put(state: &Shared, l: &mut Lobby, uid: &str, msg: &Value) -> CallResult {
    let session = l.table.clone().ok_or(err("not_playing", "The game hasn't started"))?;
    if let Some(s) = msg["session"].as_str() {
        if s != session {
            return Err(err("bad_session", "That game is over"));
        }
    }
    let me = l.member(uid).cloned().unwrap();
    let slot = me.slot.filter(|_| !me.spectator).ok_or(err("watching", "You're watching this game"))?;
    let kind = msg["kind"].as_str().unwrap_or("");
    if !blobs::kind_ok(kind) {
        return Err(err("bad_kind", "A blob's kind is a short word (letters, digits, - and _)"));
    }
    let bytes = blobs::decode(msg["data"].as_str().unwrap_or("")).ok_or(err("bad_data", "data is base64"))?;
    if bytes.len() > blobs::MAX_BLOB {
        return Err(err("too_big", "A blob can be 2 MB at most"));
    }
    if l.blobs.iter().filter(|b| b.owner == uid).count() >= blobs::MAX_PER_MEMBER {
        return Err(err("blob_limit", "You've stored 32 blobs in this game"));
    }
    if l.blobs.iter().map(|b| b.size).sum::<usize>() + bytes.len() > blobs::MAX_SESSION {
        return Err(err("blob_limit", "This game has 16 MB of blobs already"));
    }
    let id = blobs::new_id();
    if !blobs::store(state, &session, &id, &bytes).await {
        return Err(err("blob_store", "The blob couldn't be stored"));
    }
    let meta = blobs::Meta {
        id: id.clone(), session: session.clone(), owner: uid.to_string(), slot: Some(slot), team: l.team_of_member(&me), kind: kind.to_string(),
        size: bytes.len(), sha256: blobs::sha_hex(&bytes), share: "pending".into(),
    };
    l.blobs.push(meta.clone());
    send(state, uid, &l.package, blob_msg(&meta));
    if l.rt.is_some() {
        // the game's server answers with blob_share
        rt::blob_notice(&session, uid, &id, kind, meta.size, &meta.sha256, Some(&bytes));
        return Ok(());
    }
    let m = manifest(state, l).await;
    let mut req = json!({ "op": "blob", "table": session, "seat": slot, "id": id, "kind": kind, "size": meta.size, "sha256": meta.sha256 });
    if m["server"]["want_data"].as_bool().unwrap_or(false) {
        req["data"] = json!(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes));
    }
    let share = match referee_for(state, l).await {
        Ok(r) => {
            let resp = r.call(req).await;
            // a referee that doesn't know blobs: nobody else reads it
            resp["share"].as_str().filter(|s| resp["ok"].as_bool() == Some(true) && ["all", "team", "none"].contains(s)).unwrap_or("none").to_string()
        }
        Err(_) => "none".to_string(),
    };
    blob_shared(state, l, &id, &share);
    Ok(())
}

fn blob_msg(b: &blobs::Meta) -> Value {
    json!({ "op": "blob", "id": b.id, "session": b.session, "kind": b.kind, "slot": b.slot, "team": b.team, "size": b.size, "sha256": b.sha256, "share": b.share })
}

/// May this member read the blob.
fn blob_readable(l: &Lobby, b: &blobs::Meta, me: &Member) -> bool {
    b.owner == me.user || b.share == "all" || (b.share == "team" && b.team.is_some() && l.team_of_member(me) == b.team)
}

/// The referee or the game's server decided who may read a blob: they're told it's there.
fn blob_shared(state: &Shared, l: &mut Lobby, id: &str, share: &str) {
    let Some(i) = l.blobs.iter().position(|b| b.id == id) else { return };
    if l.blobs[i].share != "pending" && l.blobs[i].share == share {
        return;
    }
    l.blobs[i].share = share.to_string();
    let b = l.blobs[i].clone();
    let msg = blob_msg(&b);
    let delay = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
    let now = now_ms();
    let to: Vec<(String, bool)> = l.members.iter().filter(|x| x.human() && x.user != b.owner && blob_readable(l, &b, x)).map(|x| (x.user.clone(), x.spectator || x.slot.is_none())).collect();
    for (u, watching) in to {
        if watching && delay > 0 {
            l.delayed.push((now + delay * 1000, u, msg.clone()));
        } else {
            send(state, &u, &l.package, msg.clone());
        }
    }
}

/// Tournaments: competitive games with two-player matches, between games.
fn tournament_check(m: &Value, game: &str, playing: bool) -> CallResult {
    let gi = game_of(m, game).ok_or(err("bad_game", "No such game"))?;
    if !gi["competitive"].as_bool().unwrap_or(false) {
        return Err(err("not_competitive", "This game doesn't have tournaments"));
    }
    if team_conf(m, game).is_some() {
        return Err(err("not_available", "Tournaments aren't available for games with teams yet"));
    }
    if slots_min(m, game) > 2 || slots_max(m, game) < 2 {
        return Err(err("not_available", "Tournaments are for two-player games"));
    }
    if playing {
        return Err(err("playing", "Wait for this game to end"));
    }
    Ok(())
}

fn check_setting(m: &Value, game: &str, key: &str, v: &Value) -> Result<Value, (String, String)> {
    match key {
        "spectate_modes" => {
            let has = game_of(m, game).map(spectate_modes).unwrap_or_default();
            let want: Vec<String> = v.as_array().ok_or(err("bad_setting", "A list of modes"))?.iter().filter_map(|x| x.as_str().map(String::from)).collect();
            if want.is_empty() || want.iter().any(|x| !has.contains(x)) {
                return Err(err("bad_setting", "Pick at least one way to watch that this game has"));
            }
            Ok(json!(has.into_iter().filter(|x| want.contains(x)).collect::<Vec<_>>()))
        }
        "spectators" | "talk_to_players" => v.as_bool().map(|b| json!(b)).ok_or(err("bad_setting", "On or off")),
        "spectators_hear" => {
            let team = voice::conf_of(m, game).in_game == "team";
            match v.as_str() {
                Some("spectators") | Some("lobby") => Ok(v.clone()),
                Some("teams") if team => Ok(v.clone()),
                Some("teams") => Err(err("bad_setting", "This game has no team voice")),
                _ => Err(err("bad_setting", "Nobody, the lobby voice or the teams")),
            }
        }
        "team_voice" | "team_voice_required" => {
            if voice::conf_of(m, game).in_game != "team" {
                return Err(err("bad_setting", "This game has no team voice"));
            }
            v.as_bool().map(|b| json!(b)).ok_or(err("bad_setting", "On or off"))
        }
        "dead_voice" => {
            let c = voice::conf_of(m, game);
            if c.in_game != "team" {
                return Err(err("bad_setting", "This game has no team voice"));
            }
            v.as_str().filter(|d| c.dead_options.iter().any(|x| x == d)).map(|d| json!(d)).ok_or(err("bad_setting", "Pick one of the game's voice setups for players who are out"))
        }
        "free_look" => {
            let has = game_of(m, game).map(|g| spectate_modes(g).iter().any(|x| x == "free")).unwrap_or(false);
            match v.as_bool() {
                Some(true) if !has => Err(err("no_free_look", "This game has no free look")),
                Some(b) => Ok(json!(b)),
                None => Err(err("bad_setting", "On or off")),
            }
        }
        "delay_s" => v.as_i64().filter(|d| DELAYS.contains(d)).map(|d| json!(d)).ok_or(err("bad_setting", "No delay, 30 s or 2 min")),
        _ => Err(err("bad_setting", "No such setting")),
    }
}

/// Invite people (any member of a lobby open to everyone or its server; the host otherwise).
/// Invites always work, but not for someone banned from the lobby's server.
pub async fn invite(state: &Shared, uid: &str, lobby: &str, users: &[String]) -> CallResult {
    let mut g = G.lock().await;
    let l = g.lobbies.get_mut(lobby).ok_or(err("not_found", "That lobby is gone"))?;
    if l.member(uid).is_none() {
        return Err(err("not_member", "You're not in that lobby"));
    }
    if !matches!(l.join.as_str(), "open" | "server") && l.host != uid {
        return Err(err("not_host", "Only the host can invite to this lobby"));
    }
    let from_name = l.member(uid).map(|m| m.name.clone()).unwrap_or_default();
    for u in users.iter().take(50) {
        if crate::api::safety::blocked_either(state, uid, u).await || crate::restrict::sees_person(state, uid, u).await.is_err() {
            continue;
        }
        if crate::restrict::is(u) && join_refusal(state, l, u, false).await.is_some() {
            continue;
        }
        if let Some(gid) = &l.origin.guild {
            if banned(state, gid, u).await {
                continue;
            }
        }
        l.invited.insert(u.clone());
        state.hub.send_user(u, "GAME_INVITE", &json!({ "lobby": l.id, "package": l.package, "game": l.game, "from": uid, "from_name": from_name }));
    }
    Ok(())
}

pub async fn close_package(state: &Shared, package: &str) {
    close_lobbies(state, package, "The game was removed from this instance").await;
}

/// Games were turned off on this instance: every lobby closes.
pub async fn close_all(state: &Shared) {
    let mut packages: Vec<String> = {
        let g = G.lock().await;
        g.lobbies.values().map(|l| l.package.clone()).chain(g.waiting.keys().cloned()).collect()
    };
    packages.sort();
    packages.dedup();
    for p in packages {
        close_lobbies(state, &p, crate::features::GAMES).await;
    }
}

/// People in a lobby right now, playing or not.
pub async fn people_in_lobbies() -> usize {
    G.lock().await.lobbies.values().map(|l| l.humans().count()).sum()
}

/// What calls are turned on changed: every lobby's voice is worked out again.
pub async fn resync_voice(state: &Shared) {
    let mut g = G.lock().await;
    for l in g.lobbies.values_mut() {
        voice_sync(state, l);
        push_lobby(state, l).await;
    }
}

async fn close_lobbies(state: &Shared, package: &str, why: &str) {
    let mut g = G.lock().await;
    let ids: Vec<String> = g.lobbies.values().filter(|l| l.package == package).map(|l| l.id.clone()).collect();
    for id in ids {
        if let Some(l) = g.lobbies.remove(&id) {
            if let (Some(t), true) = (&l.table, l.rt.is_some()) {
                rt::close(t);
            }
            if l.held {
                rt::unhold(&l.package, &l.version);
            }
            if let Some(m) = &l.speech_pre {
                rt::pre_close(m);
            }
            crate::tts::games::lobby_closed(&l.id);
            if let Some(t) = &l.table {
                blobs::drop_session(state, t).await;
            }
            voice::closed(state, &l.id);
            if let Some(c) = l.origin.call() {
                room_hint(state, c, &l.package);
            }
            for m in l.members.iter().filter(|m| m.human()) {
                g.by_user.remove(&m.user);
                send(state, &m.user, package, json!({ "op": "kicked", "by": "", "reason": why }));
            }
        }
    }
    g.waiting.remove(package);
}

// ---------------------------------------------------------------- connections

/// Their last connection closed: the grace period starts.
pub async fn on_offline(state: &Shared, uid: &str) {
    let mut g = G.lock().await;
    let Some(id) = g.by_user.get(uid).cloned() else { return };
    if let Some(l) = g.lobbies.get_mut(&id) {
        if let Some(x) = l.member_mut(uid) {
            x.offline_since.get_or_insert(now_ms());
        }
        push_lobby(state, l).await;
    }
}

/// Out of every lobby and queue at once, no grace period (a banned Llamble Play account).
pub async fn leave_everything(state: &Shared, uid: &str) {
    let mut g = G.lock().await;
    remove_member(state, &mut g, uid, Some(("", "Removed by Llamble Play staff"))).await;
}

pub async fn on_online(state: &Shared, uid: &str) {
    let mut g = G.lock().await;
    let Some(id) = g.by_user.get(uid).cloned() else { return };
    if let Some(l) = g.lobbies.get_mut(&id) {
        let mut changed = false;
        if let Some(x) = l.member_mut(uid) {
            changed = x.offline_since.take().is_some();
            x.kick_votes.clear();
        }
        if changed {
            push_lobby(state, l).await;
        }
    }
}

pub fn start_ticker(state: Shared) {
    if let Some(mut rx) = rt::EVENTS.1.lock().unwrap().take() {
        let st = state.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                rt_event(&st, ev).await;
            }
        });
    }
    if let Some(mut rx) = referee::EVENTS.1.lock().unwrap().take() {
        let st = state.clone();
        tokio::spawn(async move {
            while let Some((p, v, ev)) = rx.recv().await {
                referee_event(&st, &p, &v, ev).await;
            }
        });
    }
    tokio::spawn(async move {
        let mut t = tokio::time::interval(Duration::from_millis(200));
        loop {
            t.tick().await;
            tick(&state).await;
        }
    });
}

/// ticks since start (player-hosted links are checked again every couple of seconds)
static TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

async fn tick(state: &Shared) {
    let now = now_ms();
    let mut g = G.lock().await;
    // player-hosted matches: settings that change who's relayed (Always use the relay, relay
    // only, the stranger network) reach links already made
    // player-hosted matches waiting for their host, or for a forfeit
    let waiting: Vec<String> = g.lobbies.values().filter(|l| l.host_wait.is_some() || l.forfeit_due.is_some()).map(|l| l.id.clone()).collect();
    for id in waiting {
        if let Some(l) = g.lobbies.get_mut(&id) {
            hosting_tick(state, l).await;
        }
    }
    if TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 10 == 0 {
        for l in g.lobbies.values().filter(|l| l.hosted.is_some() && l.state == "playing") {
            links_sync(state, l);
        }
    }
    // the grace period ran out
    let gone: Vec<String> = g.lobbies.values().flat_map(|l| l.members.iter().map(move |m| (l, m))).filter(|(l, m)| m.offline_since.map(|t| now - t > lobby_grace(l)).unwrap_or(false)).map(|(_, m)| m.user.clone()).collect();
    for u in gone {
        remove_member(state, &mut g, &u, None).await;
    }
    // idle lobbies: no game going and nobody doing anything for a while: "Still here?", then
    // closed if nobody answers
    let idle = idle_ms(state);
    let mut closing = vec![];
    for l in g.lobbies.values_mut() {
        // a game going, or someone on the lobby's voice (its own, or the call it started in):
        // people are here, nothing to ask
        let call = l.origin.call().cloned();
        let talking = l.members.iter().filter(|x| x.human()).any(|x| super::voice::in_lobby_voice(&x.user, &l.id) || call.as_ref().map(|c| state.hub.voice.get(&x.user).map(|v| &v.channel_id == c).unwrap_or(false)).unwrap_or(false));
        if l.state == "playing" || talking {
            l.last_active = now;
            if l.idle_asked.take().is_some() {
                for x in l.members.iter().filter(|x| x.human()) {
                    send(state, &x.user, &l.package, json!({ "op": "notice", "code": "still_here_ok", "text": "" }));
                }
            }
            continue;
        }
        let Some(idle) = idle else {
            l.idle_asked = None;
            continue;
        };
        match l.idle_asked {
            None if now - l.last_active > idle => {
                l.idle_asked = Some(now);
                for x in l.members.iter().filter(|x| x.human()) {
                    send(state, &x.user, &l.package, json!({ "op": "notice", "code": "still_here", "text": "Still here? This lobby closes in 2 minutes unless someone answers.", "seconds": still_here_ms() / 1000 }));
                }
            }
            Some(t) if now - t > still_here_ms() => closing.push(l.id.clone()),
            _ => {}
        }
    }
    for lid in closing {
        let (users, pkg): (Vec<String>, String) = g.lobbies.get(&lid).map(|l| (l.members.iter().filter(|x| x.human()).map(|x| x.user.clone()).collect(), l.package.clone())).unwrap_or_default();
        let _ = pkg;
        for u in users {
            remove_member(state, &mut g, &u, Some(("idle", "The lobby closed: nobody answered \"Still here?\""))).await;
        }
    }
    // a series' next round (the same players); if it can't start (a player left), the
    // series ends here
    for l in g.lobbies.values_mut() {
        if l.round_due.map(|t| t <= now).unwrap_or(false) {
            l.round_due = None;
            if let Some(sr) = l.series.as_mut() {
                sr.round += 1;
            }
            l.series_cont = true;
            if let Err((_, msg)) = start_game(state, l).await {
                tracing::info!("series round didn't start: {msg}");
                l.series_cont = false;
                series_over(state, l).await;
                push_lobby(state, l).await;
            }
        }
    }
    // a warm lobby stops keeping the game running after a while with nobody pressing Start
    // (the next Start starts it again)
    let warm = warm_ms(state);
    for l in g.lobbies.values_mut() {
        if l.held && l.state != "playing" && now - l.warm_since > warm {
            rt::unhold(&l.package, &l.version);
            l.held = false;
            push_only(state, l).await;
        }
    }
    // the tournament's next match
    for l in g.lobbies.values_mut() {
        if l.match_due.map(|t| t <= now).unwrap_or(false) {
            l.match_due = None;
            start_match(state, l).await;
        }
    }
    // the computer's moves
    for l in g.lobbies.values_mut() {
        if l.bot_due.map(|t| t <= now).unwrap_or(false) {
            l.bot_due = None;
            bot_move(state, l).await;
        }
    }
    // delayed spectator views
    for l in g.lobbies.values_mut() {
        if l.delayed.is_empty() {
            continue;
        }
        let (due, later): (Vec<_>, Vec<_>) = l.delayed.drain(..).partition(|(t, _, _)| *t <= now);
        l.delayed = later;
        for (_, u, msg) in due {
            send(state, &u, &l.package, msg);
        }
    }
    // seats that ended (revoked, taken back, a reserved seat's person back) leave at the end
    // of each match; revoked licenses nobody plays on are reported free
    if TICKS.load(std::sync::atomic::Ordering::Relaxed) % 5 == 0 {
        let mut pkgs: HashSet<String> = g.lobbies.values().map(|l| l.package.clone()).collect();
        for p in super::licenses::packages_giving_back(state).await {
            pkgs.insert(p);
        }
        for p in pkgs {
            settle(state, &mut g, &p).await;
        }
    }
    // add-on pool seats go back when a match ends; a match ended: ask the store for this
    // Llamble's lends again (seats asked back may be released now)
    {
        let playing: HashSet<String> = g.lobbies.values().filter(|l| l.state == "playing").map(|l| l.id.clone()).collect();
        ADDON_USED.lock().unwrap().retain(|id, _| playing.contains(id));
        let mut last = PLAYING.lock().unwrap();
        if last.iter().any(|id| !playing.contains(id)) {
            let st = state.clone();
            tokio::spawn(async move { super::account::sync_lends(&st).await });
        }
        *last = playing;
    }
    // offers nobody took in time go to the back of the line
    let packages: Vec<String> = g.waiting.keys().cloned().collect();
    for p in packages {
        let mut expired = false;
        if let Some(q) = g.waiting.get_mut(&p) {
            let mut back = vec![];
            q.retain(|w| {
                if w.offered_until.map(|t| t <= now).unwrap_or(false) {
                    back.push(Wait { user: w.user.clone(), lobby: w.lobby.clone(), offered_until: None, offer_kind: None });
                    false
                } else {
                    true
                }
            });
            expired = !back.is_empty();
            q.extend(back);
        }
        if expired {
            offer_seats(state, &mut g, &p).await;
        }
    }
}

// ---------------------------------------------------------------- game updates

/// A lobby that must stay on its version: a match is on, or a tournament is running.
fn busy(l: &Lobby) -> bool {
    l.state == "playing" || l.tournament_on()
}

/// Versions of a package that busy lobbies (a match on, a tournament running) are using: an
/// update to one of them waits (its files would change under the match).
pub async fn busy_versions(package: &str) -> HashSet<String> {
    let g = G.lock().await;
    g.lobbies.values().filter(|l| l.package == package && busy(l)).map(|l| l.version.clone()).collect()
}

/// Versions of a package any lobby is using.
pub async fn versions_in_use(package: &str) -> HashSet<String> {
    let g = G.lock().await;
    g.lobbies.values().filter(|l| l.package == package).map(|l| l.version.clone()).collect()
}

/// Moves a lobby that isn't playing to `version`: its game server restarts on the new build
/// (the old table or pre-game world closes, a warm server is held on the new version, and a
/// player-hosted match's host starts the new build at the next start).
async fn move_lobby(state: &Shared, l: &mut Lobby, version: &str, old_running: bool) {
    if let Some(t) = l.table.take() {
        if l.rt.is_some() {
            rt::close(&t);
        } else if old_running {
            if let Ok(r) = referee_for(state, l).await {
                r.call(json!({ "op": "close", "table": t })).await;
            }
        }
        blobs::drop_session(state, &t).await;
        l.blobs.clear();
    }
    end_hosted(l);
    if let Some(m) = l.speech_pre.take() {
        rt::pre_close(&m);
    }
    if l.held {
        rt::unhold(&l.package, &l.version);
        rt::hold(state, &l.package, version);
    }
    l.version = version.to_string();
    push_lobby(state, l).await;
}

/// After an update installed `new` (replacing `old`): lobbies that aren't playing move to it
/// now; busy ones finish on the version they have and move between matches (start_game).
/// Servers for versions nobody uses any more stop. A same-version update (new files, a new
/// release) stops that version's servers first, so the next match starts the new build.
pub async fn after_update(state: &Shared, package: &str, old: Option<&str>, new: &str) {
    let same = old == Some(new);
    if same {
        rt::stop_version(package, new);
        referee::stop(package, new);
    }
    {
        let mut g = G.lock().await;
        let ids: Vec<String> = g.lobbies.values().filter(|l| l.package == package && !busy(l) && (same || l.version != new)).map(|l| l.id.clone()).collect();
        for id in ids {
            if let Some(l) = g.lobbies.get_mut(&id) {
                move_lobby(state, l, new, !same).await;
            }
        }
    }
    stop_unused_versions(state, package).await;
}

/// Stops the referees and game servers of a package's versions that are neither the active
/// one nor used by any lobby (a busy lobby moved on after its match).
pub async fn stop_unused_versions(state: &Shared, package: &str) {
    let active = super::active(state, package).await.map(|(v, _)| v);
    let used = versions_in_use(package).await;
    let keep = |v: &str| Some(v) == active.as_deref() || used.contains(v);
    for v in rt::versions_running(package) {
        if !keep(&v) {
            rt::stop_version(package, &v);
        }
    }
    for (id, v, ..) in referee::running() {
        if id == package && !keep(&v) {
            referee::stop(package, &v);
        }
    }
}

/// Before a match starts: a lobby still on an older version moves to the installed one.
async fn catch_up(state: &Shared, l: &mut Lobby) {
    if l.tournament_on() {
        return;
    }
    if let Some((v, _)) = super::active(state, &l.package).await {
        if v != l.version {
            move_lobby(state, l, &v, true).await;
        }
    }
}
