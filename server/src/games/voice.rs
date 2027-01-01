//! Game voice. Your voice stays where you are: Llamble never moves anyone who didn't say OK.
//! Every lobby has its own voice room (`game-<lobby>`; a lobby started from a call uses the
//! call instead), joined with "Join lobby voice" or the game's `voice_join`. With team voice
//! (manifest `voice.in_game: "team"`) each player in the lobby's own voice hears only their own
//! team during a game (people in the call stay in it, unless the host turned on "Team voice
//! required", always on for tournaments: then they're told before joining and move too), spectators have their own room (or share the lobby's, per the host's setup), and
//! players who are out of the match (the game says so: `voice_state`) go where the host's
//! `dead_voice` setup says. People in the call who aren't in the lobby hear none of the players.
//! When the game ends everyone hears everyone again.
//!
//! This is decided here, on the server, through the voice server (it can't be undone in an
//! app):
//! - Game voice rooms are voice server rooms of their own: `game-<lobby>` (the lobby),
//!   `game-<lobby>-t<team>` (a team), `game-<lobby>-s` (spectators), `game-<lobby>-t<team>-d`
//!   (a team's players who are out) and `game-<lobby>-d` (everyone who is out). A token for one
//!   is only given to who belongs there right now, and it's short-lived. Someone may be in two
//!   rooms at once (talk in one, only listen to the other): the token for a listen-only room
//!   can't send anything, and the voice server is told so too when someone's talk turns into
//!   listening. Every couple of seconds each room is checked: anyone who no longer belongs is
//!   removed, and anyone who could send into a room they may only listen to is made
//!   listen-only again.
//! - A lobby started from a call: during a team game its members' permissions in the call are
//!   changed so they receive nothing and send nothing there (their app connects their team
//!   room instead). Rejoining the call with an old token gives the full permissions back, so
//!   the call is checked every couple of seconds too and they're turned off again. After the
//!   game they get what they had when they joined the call.
//! - Kids: a kid is only put in a game room where everyone (talking or listening) may talk with
//!   them (the same rule as messages); otherwise they talk in a room of their own, aren't given
//!   rooms they'd only listen to, and the host is told.
//! - Nobody is put in game voice who didn't ask: people who aren't in the lobby's call get a
//!   "Join lobby voice" button; people in the call move only when the teams are required.
//! - "Move this call to the lobby": whoever said OK is moved out of the call into the lobby's
//!   own room (the call is turned off for them, like a split) until they go back.
//! - Spectators hear (the host's): each other, the lobby's voice, or the team they pick
//!   (listen-only; in a competitive game only spectators the host trusts).
//! - A kid's voice stays with the group their guardian approved: in their call they stay in
//!   it, even when team voice is required.
//! - One voice at a time: someone is in a voice room (a call) or in a lobby's own voice, never
//!   both. Joining a voice room ends their lobby voice (their apps are told: `lobby_voice`),
//!   and joining lobby voice takes them out of the voice room they were in. The lobby's own
//!   call is the exception: it's that lobby's voice (people in it follow the game's rooms).
//!   Who is in voice right now (`in` in `voice_rooms`) changes the moment they join or leave.

use crate::state::Shared;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub struct Conf {
    /// "team" | "all" | "none" (players can't talk during a match) | "unchanged"
    pub in_game: String,
    /// "separate" | "with_players"
    pub spectators: String,
    pub lobby: String,
    /// where players who are out of a match talk (team voice): one of `DEAD`
    pub dead: String,
    /// the setups the host may pick from (`dead` is always one of them)
    pub dead_options: Vec<String>,
}

/// Voice setups for players who are out (dead) during a match with team voice:
/// - `with_spectators`: they join the spectators' room (talk and listen there)
/// - `team_dead`: a room per team for its dead players, who also listen (only) to their team
/// - `silent`: they only listen to their own team's room until the next round
/// - `spectators_in_lobby`: spectators share the lobby room (or stay in the lobby's call);
///   dead players from every team share one dead room
pub const DEAD: &[&str] = &["with_spectators", "team_dead", "silent", "spectators_in_lobby"];

/// A game's voice rules; `unchanged` (today's behavior) when the manifest has none.
pub fn conf_of(m: &Value, game: &str) -> Conf {
    let v = super::game_of(m, game).map(|g| g["voice"].clone()).unwrap_or(Value::Null);
    let pick = |k: &str, ok: &[&str], d: &str| v[k].as_str().filter(|x| ok.contains(x)).unwrap_or(d).to_string();
    let dead = pick("dead", DEAD, "with_spectators");
    let mut dead_options: Vec<String> = vec![];
    for d in v["dead_options"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>()).unwrap_or_default() {
        if DEAD.contains(&d) && !dead_options.iter().any(|x| x == d) {
            dead_options.push(d.to_string());
        }
    }
    if !dead_options.contains(&dead) {
        dead_options.insert(0, dead.clone());
    }
    Conf {
        in_game: pick("in_game", &["team", "all", "none", "unchanged"], "unchanged"),
        spectators: pick("spectators", &["separate", "with_players"], "separate"),
        lobby: pick("lobby", &["all"], "all"),
        dead,
        dead_options,
    }
}

#[derive(Clone, Debug)]
pub struct Who {
    pub user: String,
    pub name: String,
    pub team: Option<usize>,
    pub player: bool,
    /// out of the match right now (the game said so)
    pub dead: bool,
    /// moved out of the call the lobby started in, into the lobby's own voice (they said OK)
    pub moved: bool,
    /// tapped back to their call after others joined
    pub stay: bool,
    /// not in the lobby: on its call, and followed the others to hear the lobby
    pub guest: bool,
    /// connected to Llamble right now
    pub here: bool,
    /// a spectator listening (only) to this team's room
    pub listen: Option<usize>,
    /// in an extra voice channel of the lobby (`game-<lobby>-x<id>`); never set for a player
    /// holding a seat while a match runs
    pub channel: Option<String>,
}

/// The lobby as voice sees it.
#[derive(Clone, Debug)]
pub struct View {
    pub lobby: String,
    pub package: String,
    pub host: String,
    pub origin: Option<String>,
    /// the call it started from is a DM or party call (not a server's voice room)
    pub private_call: bool,
    pub playing: bool,
    pub team_voice: bool,
    /// "Team voice required" (tournaments, or the host): people in the call move to their
    /// team rooms too. Otherwise the call stays their voice; only people in the lobby's own
    /// voice split into teams.
    pub required: bool,
    /// "spectators" | "lobby" | "teams" (listen-only to the team each spectator picks)
    pub spectators_hear: String,
    /// the host's pick from `conf.dead_options`
    pub dead_voice: String,
    pub talk_to_players: bool,
    pub conf: Conf,
    pub members: Vec<Who>,
}

/// One game voice room someone may be in, and whether they may talk there (otherwise they
/// only listen: the token can't publish, and the voice server is told so too).
#[derive(Clone, Debug, PartialEq)]
struct Grant {
    /// "lobby" | "team" | "spectators" | "dead"
    label: String,
    /// the voice server room
    room: String,
    talk: bool,
}

/// Where someone's voice goes.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    /// the room they talk in (or only listen to): "lobby" | "team" | "spectators" | "dead" |
    /// "main" (their call)
    label: String,
    /// their game voice rooms, the one they talk in first (none: their call)
    grants: Vec<Grant>,
    team: Option<usize>,
    dead: bool,
    /// a kid on their own (not everyone in the room may talk with them)
    alone: bool,
    hear: Vec<String>,
    /// in the lobby's call, but moved to the lobby's voice (their voice is off in the call)
    moved: bool,
    /// moved because someone outside the call is in the lobby
    merged: bool,
}

impl Place {
    fn main(team: Option<usize>, dead: bool) -> Place {
        Place { label: "main".into(), grants: vec![], team, dead, alone: false, hear: vec![], moved: false, merged: false }
    }
    fn new(grants: Vec<Grant>, team: Option<usize>, dead: bool) -> Place {
        let label = grants.first().map(|g| g.label.clone()).unwrap_or_else(|| "main".into());
        Place { label, grants, team, dead, alone: false, hear: vec![], moved: false, merged: false }
    }
    fn grant(&self, room: &str) -> Option<&Grant> {
        self.grants.iter().find(|g| g.room == room)
    }
    fn rooms_json(&self) -> Value {
        json!(self.grants.iter().map(|g| json!({ "room": g.label, "talk": g.talk })).collect::<Vec<_>>())
    }
    fn state(&self) -> &'static str {
        if self.dead {
            "dead"
        } else {
            "alive"
        }
    }
}

fn g(label: &str, room: String, talk: bool) -> Grant {
    Grant { label: label.into(), room, talk }
}

#[derive(Default)]
struct Plan {
    view: Option<View>,
    places: HashMap<String, Place>,
    /// call members whose call is turned off for this game
    off: HashSet<String>,
    /// call members in the lobby's voice instead: only their voice is off in the call (video stays)
    quiet: HashSet<String>,
    /// call members not in the lobby who were already asked to follow
    asked: HashSet<String>,
    /// game rooms someone got a token for
    rooms: HashSet<String>,
    /// kids already noted to the host
    noted: HashSet<String>,
    /// the last `voice_rooms` everyone got
    summary: Value,
}

static PLANS: Lazy<DashMap<String, Plan>> = Lazy::new(Default::default);

/// Who is in a lobby's own voice ("Join lobby voice", or the game's `voice_join`): user ->
/// lobby. Never at the same time as a voice room (other than the lobby's own call).
static IN_LOBBY_VOICE: Lazy<DashMap<String, String>> = Lazy::new(Default::default);

enum Cmd {
    Update(View),
    Closed(String),
    Resend(String, String),
    /// someone joined or left a call: their place may change (the lobby's call), and who's in
    /// voice did
    Resync(String),
}

static TX: Lazy<(mpsc::UnboundedSender<Cmd>, std::sync::Mutex<Option<mpsc::UnboundedReceiver<Cmd>>>)> = Lazy::new(|| {
    let (tx, rx) = mpsc::unbounded_channel();
    (tx, std::sync::Mutex::new(Some(rx)))
});

/// how often game rooms and calls are checked (tests shorten it with LLAMBLE_GAME_VOICE_MS)
fn sweep_ms() -> u64 {
    std::env::var("LLAMBLE_GAME_VOICE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2000)
}

pub fn init(state: &Shared) {
    let Some(mut rx) = TX.1.lock().unwrap().take() else { return };
    let st = state.clone();
    tokio::spawn(async move {
        let mut t = tokio::time::interval(Duration::from_millis(sweep_ms()));
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                c = rx.recv() => match c {
                    Some(Cmd::Update(v)) => apply(&st, v).await,
                    Some(Cmd::Closed(l)) => closed_now(&st, &l).await,
                    Some(Cmd::Resend(l, u)) => {
                        if let Some(p) = PLANS.get(&l) {
                            if let (Some(v), Some(pl)) = (&p.view, p.places.get(&u)) {
                                tell(&st, v, &u, Some(pl));
                                if !p.summary.is_null() {
                                    super::lobby::send(&st, &u, &v.package, p.summary.clone());
                                }
                            }
                        }
                    }
                    Some(Cmd::Resync(l)) => {
                        let v = PLANS.get(&l).and_then(|p| p.view.clone());
                        if let Some(v) = v {
                            apply(&st, v).await;
                        }
                    }
                    None => return,
                },
                _ = t.tick() => sweep(&st).await,
            }
        }
    });
}

pub fn update(_state: &Shared, v: View) {
    let _ = TX.0.send(Cmd::Update(v));
}

pub fn closed(_state: &Shared, lobby: &str) {
    let _ = TX.0.send(Cmd::Closed(lobby.to_string()));
}

pub fn resend(_state: &Shared, lobby: &str, user: &str) {
    let _ = TX.0.send(Cmd::Resend(lobby.to_string(), user.to_string()));
}

/// The lobbies whose voice someone has a place in (a person is in one lobby at a time).
fn lobbies_of(user: &str) -> Vec<String> {
    PLANS.iter().filter(|p| p.places.contains_key(user)).map(|p| p.key().clone()).collect()
}

/// Someone joined or left a voice room (a call): everything about their game voice is worked
/// out again (their place, and who's in voice for everyone in the lobby).
pub fn resync_user(_state: &Shared, user: &str) {
    for l in lobbies_of(user) {
        let _ = TX.0.send(Cmd::Resync(l));
    }
}

/// Someone joined a voice room (`channel`): one voice at a time, so their lobby voice ends.
/// Their apps are told (`lobby_voice` off), so another device of theirs in the lobby's voice
/// leaves it too.
pub fn joined_call(state: &Shared, user: &str, channel: &str) {
    if let Some((_, lobby)) = IN_LOBBY_VOICE.remove(user) {
        // out of any extra voice channel too (they stay in the lobby)
        let (st, u) = (state.clone(), user.to_string());
        tokio::spawn(async move { super::lobby::hung_up(&st, &u).await });
        let package = PLANS.get(&lobby).and_then(|p| p.view.as_ref().map(|v| v.package.clone()));
        if let Some(package) = package {
            super::lobby::send(state, user, &package, json!({ "op": "lobby_voice", "lobby": lobby, "on": false, "channel": channel }));
        }
    }
    resync_user(state, user);
}

/// "Join lobby voice" (POST /api/games/voice/join): they're in the lobby's own voice now, and
/// out of the voice room they were in (unless it's the lobby's own call: that's its voice).
pub async fn join(state: &Shared, user: &str, lobby: &str) -> Result<Value, (u16, String)> {
    if !crate::features::now().f.lobby_voice {
        return Err((403, crate::features::LOBBY_VOICE.into()));
    }
    let origin = {
        let p = PLANS.get(lobby).ok_or((404, "No game voice in that lobby".to_string()))?;
        if !p.places.contains_key(user) {
            return Err((403, "You're not in that lobby".into()));
        }
        p.view.as_ref().and_then(|v| v.origin.clone())
    };
    IN_LOBBY_VOICE.insert(user.to_string(), lobby.to_string());
    let call = state.hub.voice.get(user).map(|v| v.channel_id.clone());
    let left_call = match call {
        Some(c) if Some(&c) != origin.as_ref() => {
            crate::api::voice::leave_voice(state, user).await;
            true
        }
        _ => false,
    };
    let _ = TX.0.send(Cmd::Resync(lobby.to_string()));
    Ok(json!({ "ok": true, "left_call": left_call }))
}

/// Out of the lobby's own voice (POST /api/games/voice/leave; no lobby: whichever).
pub fn leave(_state: &Shared, user: &str, lobby: Option<&str>) {
    let gone = IN_LOBBY_VOICE.remove_if(user, |_, l| lobby.map(|x| x == l).unwrap_or(true));
    if let Some((_, l)) = gone {
        let _ = TX.0.send(Cmd::Resync(l));
    }
}

/// People in some lobby's own voice right now.
pub fn people() -> usize {
    IN_LOBBY_VOICE.len()
}

/// Lobby voice was turned off on this instance: everyone is out of it (they stay in their
/// lobbies), and their apps are told.
pub fn all_out(state: &Shared) {
    let who: Vec<(String, String)> = IN_LOBBY_VOICE.iter().map(|e| (e.key().clone(), e.value().clone())).collect();
    for (user, lobby) in who {
        IN_LOBBY_VOICE.remove(&user);
        let package = PLANS.get(&lobby).and_then(|p| p.view.as_ref().map(|v| v.package.clone()));
        if let Some(package) = package {
            super::lobby::send(state, &user, &package, json!({ "op": "lobby_voice", "lobby": lobby, "on": false }));
        }
    }
}

/// On this lobby's own voice (the idle check: a lobby people are talking in isn't idle).
pub fn in_lobby_voice(user: &str, lobby: &str) -> bool {
    IN_LOBBY_VOICE.get(user).map(|l| *l == lobby).unwrap_or(false)
}

/// In this lobby's voice right now: in its own voice, or in the call it started from.
fn in_voice(state: &Shared, user: &str, v: &View) -> bool {
    IN_LOBBY_VOICE.get(user).map(|l| *l == v.lobby).unwrap_or(false) || in_call(state, user, &v.origin)
}

fn in_call(state: &Shared, user: &str, origin: &Option<String>) -> bool {
    origin.as_ref().map(|o| state.hub.voice.get(user).map(|v| &v.channel_id == o).unwrap_or(false)).unwrap_or(false)
}

/// Is the team split on right now.
fn split(v: &View) -> bool {
    v.playing && v.conf.in_game == "team" && v.team_voice
}

/// Someone who isn't on the DM or party call is in the lobby, so the call and the lobby's voice
/// become one: people in the call who are in the lobby talk in the lobby's room.
fn merged(state: &Shared, v: &View) -> bool {
    v.private_call && v.members.iter().any(|w| !w.guest && w.here && !in_call(state, &w.user, &v.origin))
}

/// Everyone's place, before the kids' rule.
fn places(state: &Shared, v: &View) -> HashMap<String, Place> {
    let base = format!("game-{}", v.lobby);
    let mut out = HashMap::new();
    let merged = merged(state, v);
    for w in &v.members {
        // moved to the lobby's voice: treated like someone who isn't in the call
        let in_the_call = in_call(state, &w.user, &v.origin);
        // a follower only counts while on the call, and never hears a team match
        if w.guest && (!in_the_call || split(v)) {
            continue;
        }
        if !crate::features::now().f.lobby_voice {
            // lobby voice is off on this instance: a call it started from stays as it is, and
            // the lobby itself has only its text chat
            let p = if in_the_call { Place::main(if w.player { w.team } else { None }, w.dead) } else { Place { label: "none".into(), grants: vec![], team: w.team, dead: w.dead, alone: false, hear: vec![], moved: false, merged: false } };
            out.insert(w.user.clone(), p);
            continue;
        }
        let joined_others = merged && in_the_call && !w.stay && !w.guest;
        let moved = w.moved || joined_others;
        let call = in_the_call && !moved;
        let spec_lobby = v.dead_voice == "spectators_in_lobby" || v.spectators_hear == "lobby";
        let mut p = if let Some(c) = &w.channel {
            // an extra voice channel (people waiting or watching, or anyone between matches)
            Place::new(vec![g("extra", format!("{base}-x{c}"), true)], None, false)
        } else if v.playing && w.player && v.conf.in_game == "none" && !call {
            // no talking during the match: the lobby's own voice gives players no room
            Place { label: "none".into(), grants: vec![], team: w.team, dead: w.dead, alone: false, hear: vec![], moved: false, merged: false }
        } else if split(v) && call && !v.required {
            // your voice stays where you are: the call isn't split unless team voice is required
            Place::main(if w.player { w.team } else { None }, w.dead)
        } else if split(v) {
            match (w.player, w.team) {
                (true, Some(t)) if !w.dead => Place::new(vec![g("team", format!("{base}-t{t}"), true)], Some(t), false),
                (true, Some(t)) => {
                    let grants = match v.dead_voice.as_str() {
                        "team_dead" => vec![g("dead", format!("{base}-t{t}-d"), true), g("team", format!("{base}-t{t}"), false)],
                        "silent" => vec![g("team", format!("{base}-t{t}"), false)],
                        "spectators_in_lobby" => vec![g("dead", format!("{base}-d"), true)],
                        _ => vec![g("spectators", format!("{base}-s"), true)],
                    };
                    Place::new(grants, Some(t), true)
                }
                // spectators: their own room, or the lobby (the lobby's call for people in it);
                // with "Spectators hear: the teams", plus the team they picked (listen-only)
                _ => {
                    let mut p = if spec_lobby && call {
                        Place::main(None, false)
                    } else if spec_lobby {
                        Place::new(vec![g("lobby", base.clone(), true)], None, false)
                    } else {
                        Place::new(vec![g("spectators", format!("{base}-s"), true)], None, false)
                    };
                    if let (Some(t), false) = (w.listen, spec_lobby) {
                        p.grants.push(g("team", format!("{base}-t{t}"), false));
                    }
                    p
                }
            }
        } else if call {
            // people in the lobby's call stay in their call unless the teams split
            Place::main(None, false)
        } else if v.playing && !w.player && v.spectators_hear == "lobby" && !v.talk_to_players {
            // spectators hear the lobby's voice but don't talk into it
            Place::new(vec![g("spectators", format!("{base}-s"), true), g("lobby", base.clone(), false)], None, false)
        } else if v.playing && !w.player && (v.conf.spectators == "separate" || !v.talk_to_players) {
            Place::new(vec![g("spectators", format!("{base}-s"), true)], None, false)
        } else {
            Place::new(vec![g("lobby", base.clone(), true)], None, false)
        };
        p.moved = in_the_call && moved && !p.grants.is_empty();
        p.merged = p.moved && joined_others;
        out.insert(w.user.clone(), p);
    }
    out
}

/// Who is in a room (talking or listening), but `but`.
fn in_room(places: &HashMap<String, Place>, room: &str, but: &str) -> Vec<String> {
    places.iter().filter(|(o, p)| *o != but && p.grant(room).is_some()).map(|(o, _)| o.clone()).collect()
}

/// What everyone in the lobby sees of each other's game voice (Llamble's lobby page): where
/// each person's voice goes, and whether they're in voice right now (`in`).
fn summary(state: &Shared, v: &View, places: &HashMap<String, Place>) -> Value {
    let mut people = serde_json::Map::new();
    for (u, p) in places {
        people.insert(u.clone(), json!({ "room": p.label, "rooms": p.rooms_json(), "team": p.team, "state": p.state(), "alone": p.alone, "in": in_voice(state, u, v) }));
    }
    json!({ "op": "voice_rooms", "lobby": v.lobby, "split": split(v), "dead_voice": v.dead_voice, "people": people })
}

async fn apply(state: &Shared, v: View) {
    let mut places = places(state, &v);
    // a kid's voice stays with the group their guardian approved: in their call, they stay in
    // it even when team voice is required
    for w in &v.members {
        if in_call(state, &w.user, &v.origin) && !w.moved && places.get(&w.user).map(|p| p.label != "main").unwrap_or(false) && crate::kids::is_kid(state, &w.user).await {
            places.insert(w.user.clone(), Place::main(w.team, w.dead));
        }
    }
    // kids: only in a room where everyone (talking or listening) may talk with them. The room
    // they talk in becomes a room of their own; a room they'd only listen to is left out.
    let mut notes = vec![];
    let mut users: Vec<String> = places.keys().cloned().collect();
    users.sort();
    for u in &users {
        if places[u].grants.is_empty() || !crate::kids::is_kid(state, u).await {
            continue;
        }
        let grants = places[u].grants.clone();
        let mut keep = vec![];
        let mut moved = false;
        for gr in grants {
            let mut ok = true;
            for o in in_room(&places, &gr.room, u) {
                if crate::kids::dm_allowed(state, u, &o).await.is_err() {
                    ok = false;
                    break;
                }
            }
            if ok {
                keep.push(gr);
            } else if gr.talk {
                keep.push(Grant { room: format!("game-{}-k{}", v.lobby, u), ..gr });
                moved = true;
            } else {
                moved = true;
            }
        }
        if moved {
            let p = places.get_mut(u).unwrap();
            p.grants = keep;
            p.alone = true;
            if let Some(f) = p.grants.first() {
                p.label = f.label.clone();
            }
            notes.push(u.clone());
        }
    }
    // who each person hears: the others who talk in a room they're in
    let snapshot: Vec<(String, Vec<Grant>)> = places.iter().map(|(u, p)| (u.clone(), p.grants.clone())).collect();
    for (u, p) in places.iter_mut() {
        let mut h: Vec<String> = snapshot
            .iter()
            .filter(|(o, gs)| o != u && gs.iter().any(|x| x.talk && p.grant(&x.room).is_some()))
            .map(|(o, _)| o.clone())
            .collect();
        h.sort();
        p.hear = h;
    }
    let sum = summary(state, &v, &places);
    let (before, was_off, rooms, sum_changed) = {
        let mut e = PLANS.entry(v.lobby.clone()).or_default();
        let before = std::mem::take(&mut e.places);
        e.places = places.clone();
        e.view = Some(v.clone());
        let changed = e.summary != sum;
        e.summary = sum.clone();
        (before, e.off.clone(), e.rooms.clone(), changed)
    };
    for (u, p) in &places {
        if before.get(u) != Some(p) {
            tell(state, &v, u, Some(p));
        }
    }
    for u in before.keys().filter(|u| !places.contains_key(*u)) {
        // out of the lobby: out of its voice
        tell(state, &v, u, None);
        IN_LOBBY_VOICE.remove_if(u, |_, l| *l == v.lobby);
    }
    ask_to_follow(state, &v, &places);
    if sum_changed {
        for u in places.keys() {
            super::lobby::send(state, u, &v.package, sum.clone());
        }
    }
    for k in notes {
        let first = PLANS.get_mut(&v.lobby).map(|mut p| p.noted.insert(k.clone())).unwrap_or(false);
        if first {
            let name = v.members.iter().find(|w| w.user == k).map(|w| w.name.clone()).unwrap_or_default();
            super::lobby::send(state, &v.host, &v.package, json!({ "op": "notice", "code": "voice_kid", "user": k, "text": format!("{name} is in voice on their own: not everyone in their room may talk with them.") }));
        }
    }
    if !crate::voice_server::enabled(state) {
        return;
    }
    for (u, p) in &before {
        for old in &p.grants {
            if !rooms.contains(&old.room) {
                continue;
            }
            match places.get(u).and_then(|x| x.grant(&old.room)) {
                // out of a game room: they leave it now (not at the next check)
                None => {
                    crate::api::voice::remove_participant(state, &old.room, u).await;
                }
                // still there, but now only listening (out of the match): nothing more goes in
                Some(n) if old.talk && !n.talk => {
                    listen_only(state, &old.room, u).await;
                }
                // back in the match: they may talk again
                Some(n) if !old.talk && n.talk => {
                    crate::api::voice::set_sources(state, &old.room, u, &["microphone"]).await;
                }
                _ => {}
            }
        }
    }
    // the call: off for everyone in the lobby who has game rooms while required team voice is
    // on. Someone who only moved to the lobby's voice keeps the call's video; their voice is off
    // there (their app stops playing the call).
    let in_rooms = |w: &&Who| (split(&v) || places.get(&w.user).map(|p| p.moved).unwrap_or(false)) && in_call(state, &w.user, &v.origin) && places.get(&w.user).map(|p| p.label != "main").unwrap_or(false);
    let hard = split(&v) && v.required;
    let (want_off, want_quiet): (HashSet<String>, HashSet<String>) = {
        let all: HashSet<String> = v.members.iter().filter(in_rooms).map(|w| w.user.clone()).collect();
        if hard { (all, HashSet::new()) } else { (HashSet::new(), all) }
    };
    let was_quiet = PLANS.get(&v.lobby).map(|p| p.quiet.clone()).unwrap_or_default();
    if let Some(o) = &v.origin {
        for u in want_off.difference(&was_off) {
            call_off(state, o, u).await;
        }
        for u in want_quiet.difference(&was_quiet) {
            call_quiet(state, o, u).await;
        }
        for u in was_off.union(&was_quiet).filter(|u| !want_off.contains(*u) && !want_quiet.contains(*u)) {
            call_on(state, o, u).await;
        }
    }
    if let Some(mut e) = PLANS.get_mut(&v.lobby) {
        e.off = want_off;
        e.quiet = want_quiet;
    }
}

/// People on the call who aren't in the lobby hear once that the others switched, and may follow.
fn ask_to_follow(state: &Shared, v: &View, places: &HashMap<String, Place>) {
    let Some(o) = &v.origin else { return };
    let mut moved: Vec<&Who> = v.members.iter().filter(|w| places.get(&w.user).map(|p| p.merged).unwrap_or(false)).collect();
    moved.sort_by_key(|w| w.user != v.host);
    let others: Vec<String> = state.hub.voice.iter().filter(|x| &x.channel_id == o && !v.members.iter().any(|w| w.user == x.user_id)).map(|x| x.user_id.clone()).collect();
    let Some(mut plan) = PLANS.get_mut(&v.lobby) else { return };
    let Some(first) = moved.first() else {
        plan.asked.clear();
        return;
    };
    let who = match moved.len() {
        1 => first.name.clone(),
        2 => format!("{} and 1 other", first.name),
        n => format!("{} and {} others", first.name, n - 1),
    };
    for u in others {
        if plan.asked.insert(u.clone()) {
            state.hub.send_user(&u, "GAME_ASK", &json!({ "id": crate::error::new_id(), "kind": "follow", "lobby": v.lobby, "package": v.package, "game": "", "from": first.user, "from_name": who, "channel": o }));
        }
    }
}

/// Someone may only listen in a room: nothing they send gets in (tracks or data).
async fn listen_only(state: &Shared, room: &str, user: &str) -> bool {
    crate::api::voice::update_permission(state, room, user, json!({ "canSubscribe": true, "canPublish": false, "canPublishData": false, "canPublishSources": [] })).await
}

async fn call_off(state: &Shared, room: &str, user: &str) -> bool {
    crate::api::voice::update_permission(state, room, user, json!({ "canSubscribe": false, "canPublish": false, "canPublishData": true, "canPublishSources": [] })).await
}

/// In the lobby's voice instead of the call: nothing of their voice goes into the call; camera,
/// screen and what they receive stay.
async fn call_quiet(state: &Shared, room: &str, user: &str) -> bool {
    let sources: Vec<String> = crate::api::voice::JOINED.get(user).filter(|j| j.0 == room).map(|j| j.1.clone()).unwrap_or_default();
    let s: Vec<&str> = sources.iter().map(|x| x.as_str()).filter(|x| *x != "microphone").collect();
    let s = if s.is_empty() { vec!["camera"] } else { s };
    crate::api::voice::set_sources(state, room, user, &s).await;
    true
}

async fn call_on(state: &Shared, room: &str, user: &str) {
    let sources: Vec<String> = crate::api::voice::JOINED.get(user).filter(|j| j.0 == room).map(|j| j.1.clone()).unwrap_or_else(|| vec!["microphone".into()]);
    let s: Vec<&str> = sources.iter().map(|x| x.as_str()).collect();
    crate::api::voice::set_sources(state, room, user, &s).await;
}

/// The person's app hears where their voice goes now (`voice_route`).
fn tell(state: &Shared, v: &View, user: &str, p: Option<&Place>) {
    let msg = match p {
        Some(p) => json!({
            "op": "voice_route", "lobby": v.lobby, "room": p.label, "team": p.team, "hear": p.hear,
            // join game voice rooms (the app does on its own only for people in the lobby's call)
            "game_room": !p.grants.is_empty(), "call": v.origin, "split": split(v), "moved": p.moved,
            // out of the match or in it, and every room: where you talk and where you only listen
            "state": p.state(), "rooms": p.rooms_json(), "alone": p.alone, "merged": p.merged,
        }),
        None => json!({ "op": "voice_route", "lobby": v.lobby, "room": Value::Null, "game_room": false, "rooms": [], "state": "alive" }),
    };
    super::lobby::send(state, user, &v.package, msg);
}

async fn closed_now(state: &Shared, lobby: &str) {
    let Some((_, plan)) = PLANS.remove(lobby) else { return };
    IN_LOBBY_VOICE.retain(|_, l| l != lobby);
    let Some(v) = plan.view else { return };
    for u in plan.places.keys() {
        tell(state, &v, u, None);
    }
    if !crate::voice_server::enabled(state) {
        return;
    }
    if let Some(o) = &v.origin {
        for u in plan.off.union(&plan.quiet) {
            call_on(state, o, u).await;
        }
    }
    for r in &plan.rooms {
        if let Some(ps) = crate::api::voice::room_participants(state, r).await {
            for p in ps {
                if let Some(id) = p["identity"].as_str() {
                    crate::api::voice::remove_participant(state, r, id).await;
                }
            }
        }
    }
}

fn can_subscribe(p: &Value) -> Option<bool> {
    let perm = &p["permission"];
    perm["can_subscribe"].as_bool().or(perm["canSubscribe"].as_bool())
}

fn can_publish(p: &Value) -> Option<bool> {
    let perm = &p["permission"];
    perm["can_publish"].as_bool().or(perm["canPublish"].as_bool())
}

/// Every game room and every split call: whoever doesn't belong is removed (rooms), anyone
/// who may only listen but could send is made listen-only again, and players turned off in
/// the call are turned off again.
async fn sweep(state: &Shared) {
    if !crate::voice_server::enabled(state) {
        return;
    }
    // per plan: the call, who is off in it, rooms with tokens, and who may be in each room
    type Allowed = HashMap<String, HashMap<String, bool>>;
    let work: Vec<(Option<String>, HashSet<String>, HashSet<String>, Allowed)> = PLANS
        .iter()
        .filter_map(|p| {
            let v = p.view.as_ref()?;
            let mut allowed: Allowed = HashMap::new();
            for (u, x) in &p.places {
                for gr in &x.grants {
                    allowed.entry(gr.room.clone()).or_default().insert(u.clone(), gr.talk);
                }
            }
            Some((v.origin.clone(), p.off.clone(), p.rooms.clone(), allowed))
        })
        .collect();
    for (origin, off, rooms, allowed) in work {
        for r in rooms {
            let Some(ps) = crate::api::voice::room_participants(state, &r).await else { continue };
            for p in ps {
                let Some(id) = p["identity"].as_str() else { continue };
                match allowed.get(&r).and_then(|m| m.get(id)) {
                    None => {
                        tracing::info!("game voice: {id} isn't in {r} now: removed");
                        crate::api::voice::remove_participant(state, &r, id).await;
                    }
                    Some(false) if can_publish(&p) != Some(false) => {
                        tracing::info!("game voice: {id} may only listen in {r}: made listen-only");
                        listen_only(state, &r, id).await;
                    }
                    Some(true) if can_publish(&p) == Some(false) => {
                        crate::api::voice::set_sources(state, &r, id, &["microphone"]).await;
                    }
                    _ => {}
                }
            }
        }
        if let (Some(o), false) = (&origin, off.is_empty()) {
            let Some(ps) = crate::api::voice::room_participants(state, o).await else { continue };
            for p in ps {
                let Some(id) = p["identity"].as_str() else { continue };
                if off.contains(id) && (can_subscribe(&p) != Some(false) || can_publish(&p) != Some(false)) {
                    call_off(state, o, id).await;
                }
            }
        }
    }
}

/// A token for a game voice room this person belongs in now (POST /api/games/voice): `want`
/// is one of their rooms by its label (none: the first, where they talk). A room they may only
/// listen to gets a token that can't send anything.
pub async fn token(state: &Shared, auth: &crate::state::AuthUser, lobby: &str, want: Option<&str>, headers: &axum::http::HeaderMap) -> Result<Value, (u16, String)> {
    if !crate::features::now().f.lobby_voice {
        return Err((403, crate::features::LOBBY_VOICE.into()));
    }
    if !crate::voice_server::enabled(state) {
        return Err((400, "Voice isn't available on this server".into()));
    }
    if crate::kids::check_quiet(state, &auth.id).await.is_err() {
        return Err((403, "It's quiet hours right now".into()));
    }
    let (gr, team, dead) = {
        let p = PLANS.get(lobby).ok_or((404, "No game voice in that lobby".to_string()))?;
        let pl = p.places.get(&auth.id).ok_or((403, "You're not in that lobby".to_string()))?;
        if pl.grants.is_empty() {
            return Err((400, "You're in the lobby's call".to_string()));
        }
        let gr = match want {
            Some(w) => pl.grants.iter().find(|x| x.label == w).cloned().ok_or((403, "That isn't one of your voice rooms right now".to_string()))?,
            None => pl.grants[0].clone(),
        };
        (gr, pl.team, pl.dead)
    };
    let limits = crate::restrict::of(&auth.id);
    if limits.as_ref().map(|r| r.limits.voice == "off").unwrap_or(false) {
        return Err((403, "Voice is turned off for your account".into()));
    }
    let may_talk = limits.map(|r| r.limits.voice == "talk").unwrap_or(true);
    let name = crate::models::get_user(&state.db, &auth.id).await.map(|u| u.display_name).unwrap_or_default();
    let token = if gr.talk && may_talk {
        crate::api::voice::mint_token_ttl(state, &gr.room, &auth.id, &name, &["microphone"], 120).await
    } else {
        crate::api::voice::mint_listen_token(state, &gr.room, &auth.id, &name, 120).await
    }
    .map_err(|_| (500, "The voice token couldn't be made".to_string()))?;
    if let Some(mut p) = PLANS.get_mut(lobby) {
        p.rooms.insert(gr.room.clone());
    }
    let url = crate::voice_server::client_url(state, headers).await;
    Ok(json!({ "url": url, "token": token, "room": gr.room, "label": gr.label, "team": team, "talk": gr.talk && may_talk, "state": if dead { "dead" } else { "alive" } }))
}
