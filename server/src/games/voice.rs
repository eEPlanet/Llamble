//! Team voice for games (manifest `voice`). During a game with team voice each player hears
//! only their own team, spectators have their own room, and people in the call who aren't in
//! the lobby hear none of the players. When the game ends everyone hears everyone again.
//!
//! This is decided here, on the server, through the voice server (it can't be undone in an
//! app):
//! - Game voice rooms are voice server rooms of their own: `game-<lobby>` (the lobby, before
//!   and after a game), `game-<lobby>-t<team>` (a team), `game-<lobby>-s` (spectators). A token
//!   for one is only given to who belongs there right now, and it's short-lived. Every couple of
//!   seconds each room is checked and anyone who no longer belongs is removed.
//! - A lobby started from a call: during a team game its members' permissions in the call are
//!   changed so they receive nothing and send nothing there (their app connects their team
//!   room instead). Rejoining the call with an old token gives the full permissions back, so
//!   the call is checked every couple of seconds too and they're turned off again. After the
//!   game they get what they had when they joined the call.
//! - Kids: a kid is only put in a game room where everyone may talk with them (the same rule as
//!   messages); otherwise they get a room of their own and the host is told.
//! - Nobody is put in game voice who didn't ask: people who aren't in the lobby's call get a
//!   "Join race voice" button; people in the call are moved with it.

use crate::state::Shared;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub struct Conf {
    /// "team" | "all" | "unchanged"
    pub in_game: String,
    /// "separate" | "with_players"
    pub spectators: String,
    pub lobby: String,
}

/// A game's voice rules; `unchanged` (today's behavior) when the manifest has none.
pub fn conf_of(m: &Value, game: &str) -> Conf {
    let v = super::game_of(m, game).map(|g| g["voice"].clone()).unwrap_or(Value::Null);
    let pick = |k: &str, ok: &[&str], d: &str| v[k].as_str().filter(|x| ok.contains(x)).unwrap_or(d).to_string();
    Conf {
        in_game: pick("in_game", &["team", "all", "unchanged"], "unchanged"),
        spectators: pick("spectators", &["separate", "with_players"], "separate"),
        lobby: pick("lobby", &["all"], "all"),
    }
}

#[derive(Clone, Debug)]
pub struct Who {
    pub user: String,
    pub name: String,
    pub team: Option<usize>,
    pub player: bool,
}

/// The lobby as voice sees it.
#[derive(Clone, Debug)]
pub struct View {
    pub lobby: String,
    pub package: String,
    pub host: String,
    pub origin: Option<String>,
    pub playing: bool,
    pub team_voice: bool,
    pub talk_to_players: bool,
    pub conf: Conf,
    pub members: Vec<Who>,
}

/// Where someone's voice goes.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    /// "lobby" | "team" | "spectators" | "main"
    label: String,
    /// a game voice room (None: their call, "main")
    room: Option<String>,
    team: Option<usize>,
    hear: Vec<String>,
}

#[derive(Default)]
struct Plan {
    view: Option<View>,
    places: HashMap<String, Place>,
    /// call members whose call is turned off for this game
    off: HashSet<String>,
    /// game rooms someone got a token for
    rooms: HashSet<String>,
    /// kids already noted to the host
    noted: HashSet<String>,
}

static PLANS: Lazy<DashMap<String, Plan>> = Lazy::new(Default::default);

enum Cmd {
    Update(View),
    Closed(String),
    Resend(String, String),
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
                            }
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

fn in_call(state: &Shared, user: &str, origin: &Option<String>) -> bool {
    origin.as_ref().map(|o| state.hub.voice.get(user).map(|v| &v.channel_id == o).unwrap_or(false)).unwrap_or(false)
}

/// Is the team split on right now.
fn split(v: &View) -> bool {
    v.playing && v.conf.in_game == "team" && v.team_voice
}

/// Everyone's place, before the kids' rule.
fn places(state: &Shared, v: &View) -> HashMap<String, Place> {
    let base = format!("game-{}", v.lobby);
    let mut out = HashMap::new();
    for w in &v.members {
        let call = in_call(state, &w.user, &v.origin);
        let (label, room, team) = if split(v) {
            match (w.player, w.team) {
                (true, Some(t)) => ("team", format!("{base}-t{t}"), Some(t)),
                _ => ("spectators", format!("{base}-s"), None),
            }
        } else if v.playing && !w.player && (v.conf.spectators == "separate" || !v.talk_to_players) {
            ("spectators", format!("{base}-s"), None)
        } else {
            ("lobby", base.clone(), None)
        };
        // people in the lobby's call stay in their call unless the teams split
        let p = if call && !split(v) {
            Place { label: "main".into(), room: None, team: None, hear: vec![] }
        } else {
            Place { label: label.into(), room: Some(room), team, hear: vec![] }
        };
        out.insert(w.user.clone(), p);
    }
    out
}

async fn apply(state: &Shared, v: View) {
    let mut places = places(state, &v);
    // kids: only in a room where everyone may talk with them
    let mut notes = vec![];
    let users: Vec<String> = places.keys().cloned().collect();
    for u in &users {
        let Some(room) = places[u].room.clone() else { continue };
        if !crate::kids::is_kid(state, u).await {
            continue;
        }
        let others: Vec<String> = places.iter().filter(|(o, p)| *o != u && p.room.as_deref() == Some(room.as_str())).map(|(o, _)| o.clone()).collect();
        let mut ok = true;
        for o in &others {
            if crate::kids::dm_allowed(state, u, o).await.is_err() {
                ok = false;
                break;
            }
        }
        if !ok {
            let p = places.get_mut(u).unwrap();
            p.room = Some(format!("game-{}-k{}", v.lobby, u));
            notes.push(u.clone());
        }
    }
    // who each person hears: the others in their room
    let snapshot: Vec<(String, Option<String>)> = places.iter().map(|(u, p)| (u.clone(), p.room.clone())).collect();
    for (u, p) in places.iter_mut() {
        p.hear = match &p.room {
            Some(r) => {
                let mut h: Vec<String> = snapshot.iter().filter(|(o, rr)| o != u && rr.as_deref() == Some(r.as_str())).map(|(o, _)| o.clone()).collect();
                h.sort();
                h
            }
            None => vec![],
        };
    }
    let (before, was_off, rooms) = {
        let mut e = PLANS.entry(v.lobby.clone()).or_default();
        let before = std::mem::take(&mut e.places);
        e.places = places.clone();
        e.view = Some(v.clone());
        (before, e.off.clone(), e.rooms.clone())
    };
    for (u, p) in &places {
        if before.get(u) != Some(p) {
            tell(state, &v, u, Some(p));
        }
    }
    for u in before.keys().filter(|u| !places.contains_key(*u)) {
        // out of the lobby: out of its voice
        tell(state, &v, u, None);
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
    // people whose game room changed leave the old one now (not at the next check)
    for (u, p) in &before {
        if let Some(r) = &p.room {
            if places.get(u).and_then(|x| x.room.as_ref()) != Some(r) && rooms.contains(r) {
                crate::api::voice::remove_participant(state, r, u).await;
            }
        }
    }
    // the call: off for everyone in the lobby while the teams are split, back on after
    let want_off: HashSet<String> = if split(&v) { v.members.iter().filter(|w| in_call(state, &w.user, &v.origin)).map(|w| w.user.clone()).collect() } else { HashSet::new() };
    if let Some(o) = &v.origin {
        for u in want_off.difference(&was_off) {
            call_off(state, o, u).await;
        }
        for u in was_off.difference(&want_off) {
            call_on(state, o, u).await;
        }
    }
    if let Some(mut e) = PLANS.get_mut(&v.lobby) {
        e.off = want_off;
    }
}

async fn call_off(state: &Shared, room: &str, user: &str) -> bool {
    crate::api::voice::update_permission(state, room, user, json!({ "canSubscribe": false, "canPublish": false, "canPublishData": true, "canPublishSources": [] })).await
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
            // join a game voice room (the app does on its own only for people in the lobby's call)
            "game_room": p.room.is_some(), "call": v.origin, "split": split(v),
        }),
        None => json!({ "op": "voice_route", "lobby": v.lobby, "room": Value::Null, "game_room": false }),
    };
    super::lobby::send(state, user, &v.package, msg);
}

async fn closed_now(state: &Shared, lobby: &str) {
    let Some((_, plan)) = PLANS.remove(lobby) else { return };
    let Some(v) = plan.view else { return };
    for u in plan.places.keys() {
        tell(state, &v, u, None);
    }
    if !crate::voice_server::enabled(state) {
        return;
    }
    if let Some(o) = &v.origin {
        for u in &plan.off {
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

/// Every game room and every split call: whoever doesn't belong is removed (rooms) or turned
/// off again (calls).
async fn sweep(state: &Shared) {
    if !crate::voice_server::enabled(state) {
        return;
    }
    let work: Vec<(Option<String>, HashSet<String>, HashSet<String>, HashMap<String, Option<String>>)> = PLANS
        .iter()
        .filter_map(|p| {
            let v = p.view.as_ref()?;
            let places = p.places.iter().map(|(u, x)| (u.clone(), x.room.clone())).collect();
            Some((v.origin.clone(), p.off.clone(), p.rooms.clone(), places))
        })
        .collect();
    for (origin, off, rooms, places) in work {
        for r in rooms {
            let Some(ps) = crate::api::voice::room_participants(state, &r).await else { continue };
            for p in ps {
                let Some(id) = p["identity"].as_str() else { continue };
                if places.get(id).and_then(|x| x.as_deref()) != Some(r.as_str()) {
                    tracing::info!("game voice: {id} isn't in {r} now: removed");
                    crate::api::voice::remove_participant(state, &r, id).await;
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

/// A token for the game voice room this person belongs in now (POST /api/games/voice).
pub async fn token(state: &Shared, auth: &crate::state::AuthUser, lobby: &str, headers: &axum::http::HeaderMap) -> Result<Value, (u16, String)> {
    if !crate::voice_server::enabled(state) {
        return Err((400, "Voice isn't available on this server".into()));
    }
    if crate::kids::check_quiet(state, &auth.id).await.is_err() {
        return Err((403, "It's quiet hours right now".into()));
    }
    let (room, label, team) = {
        let p = PLANS.get(lobby).ok_or((404, "No game voice in that lobby".to_string()))?;
        let pl = p.places.get(&auth.id).ok_or((403, "You're not in that lobby".to_string()))?;
        let room = pl.room.clone().ok_or((400, "You're in the lobby's call".to_string()))?;
        (room, pl.label.clone(), pl.team)
    };
    let name = crate::models::get_user(&state.db, &auth.id).await.map(|u| u.display_name).unwrap_or_default();
    let token = crate::api::voice::mint_token_ttl(state, &room, &auth.id, &name, &["microphone"], 120).await.map_err(|_| (500, "The voice token couldn't be made".to_string()))?;
    if let Some(mut p) = PLANS.get_mut(lobby) {
        p.rooms.insert(room.clone());
    }
    let url = crate::voice_server::client_url(state, headers).await;
    Ok(json!({ "url": url, "token": token, "room": room, "label": label, "team": team }))
}
