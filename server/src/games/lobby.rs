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

use super::{game_of, is_free, referee};
use crate::error::{new_id, now_ms};
use crate::state::{AuthUser, Shared};
use once_cell::sync::Lazy;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;
use tokio::sync::Mutex;

pub const GRACE_MS: i64 = 60_000;

/// (tests shorten it with LLAMBLE_GAME_GRACE_MS)
fn grace_ms() -> i64 {
    std::env::var("LLAMBLE_GAME_GRACE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(GRACE_MS)
}
const OFFER_MS: i64 = 30_000;
const DELAYS: [i64; 3] = [0, 30, 120];

type CallResult = Result<(), (String, String)>;

fn err(code: &str, msg: &str) -> (String, String) {
    (code.to_string(), msg.to_string())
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
    privacy: String,
    settings: Map<String, Value>,
    options: Map<String, Value>,
    members: Vec<Member>,
    invited: HashSet<String>,
    state: String,
    table: Option<String>,
    session_n: u64,
    v: u64,
    origin: Option<String>,
    delayed: Vec<(i64, String, Value)>,
    /// slots to act now (from the referee's last answer)
    to_act: Vec<usize>,
    /// when the computer makes its next move (the ticker plays it)
    bot_due: Option<i64>,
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
        (0..max).find(|s| self.at(*s).is_none())
    }

    fn json(&self, you: &str, max: usize) -> Value {
        let members: Vec<Value> = self
            .members
            .iter()
            .map(|m| {
                let mut o = json!({
                    "user": m.user, "name": m.name, "slot": m.slot, "spectator": m.spectator, "ready": m.ready,
                    "away": m.offline_since.is_some(), "waiting": m.waiting,
                });
                if let Some(l) = m.bot {
                    o["bot"] = json!(true);
                    o["level"] = json!(l);
                }
                o
            })
            .collect();
        json!({
            "v": self.v, "id": self.id, "package": self.package, "game": self.game, "host": self.host,
            "privacy": self.privacy, "scope": "instance", "settings": self.settings, "options": self.options,
            "members": members, "slots_free": max.saturating_sub(self.players()), "state": self.state, "you": you,
            "origin": self.origin,
        })
    }

    fn listing(&self, max: usize) -> Value {
        let host_name = self.member(&self.host).map(|m| m.name.clone()).unwrap_or_default();
        json!({
            "id": self.id, "game": self.game, "host_name": host_name, "players": self.players(),
            "slots_free": max.saturating_sub(self.players()), "options": self.options, "privacy": self.privacy,
            "settings": self.settings, "state": self.state,
        })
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
    l.v += 1;
    let m = manifest(state, l).await;
    let max = slots_max(&m, &l.game);
    for mem in l.members.iter().filter(|m| m.human()) {
        send(state, &mem.user, &l.package, json!({ "op": "lobby", "lobby": l.json(&mem.user, max) }));
    }
}

// ---------------------------------------------------------------- seats

async fn instance_seats(state: &Shared, package: &str) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COALESCE(SUM(seats), 0) FROM game_licenses WHERE package_id = ? AND (owner_kind = 'instance' OR lent_to = 'instance')").bind(package).fetch_one(&state.db).await.unwrap_or(0)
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

/// A seat for this person, if one is free: an instance seat first, then their own license,
/// then a guest seat on the license of someone in the same lobby.
async fn acquire(state: &Shared, g: &mut Games, package: &str, m: &Value, uid: &str, lobby: Option<&str>) -> Option<String> {
    if is_free(m) {
        return Some("free".into());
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
    if let Some((lid, _)) = personal(state, package, uid).await {
        let mine = format!("personal:{lid}");
        let in_use = g.lobbies.values().flat_map(|l| l.members.iter()).any(|x| x.seat.as_deref() == Some(mine.as_str()));
        if !in_use {
            return Some(mine);
        }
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
}

pub async fn seat_summary(state: &Shared, package: &str, m: &Value, uid: &str) -> Value {
    if is_free(m) {
        return json!({ "free": true });
    }
    let g = G.lock().await;
    let total = instance_seats(state, package).await;
    let used = instance_used(&g, package);
    json!({ "free": false, "total": total, "used": used, "open": (total - used).max(0), "personal": has_personal(state, package, uid).await })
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
        Some(l) => json!({ "id": l.id, "package": l.package, "game": l.game, "state": l.state }),
        None => Value::Null,
    }
}

/// The lobby as the app's lobby space shows it (members, invited people, or listed lobbies).
pub async fn lobby_for(id: &str, uid: &str) -> Option<Value> {
    let g = G.lock().await;
    let l = g.lobbies.get(id)?;
    if l.member(uid).is_none() && !l.invited.contains(uid) && l.privacy == "hidden" {
        return None;
    }
    Some(l.json(uid, 0))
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
    // a player leaving a game in progress resigns it
    if l.state == "playing" {
        if let (Some(slot), Some(table)) = (gone.slot, l.table.clone()) {
            if let Ok(r) = referee::get(state, &l.package, &l.version).await {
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
            if let Ok(r) = referee::get(state, &l.package, &l.version).await {
                r.call(json!({ "op": "close", "table": t })).await;
            }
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
    let seat = if spectator { None } else { acquire(state, g, &package, &m, uid, Some(l_id)).await };
    let name = display_name(state, uid).await;
    let l = g.lobbies.get_mut(l_id).unwrap();
    let max = slots_max(&m, &game);
    let slot = if !spectator && seat.is_some() && l.state != "playing" { l.free_slot(max) } else { None };
    let waiting = !spectator && seat.is_none();
    l.members.push(Member {
        user: uid.to_string(), name, slot, spectator, ready: false, bot: None, seat, waiting,
        offline_since: None, joined: now_ms(), watch: json!("public"), kick_votes: HashSet::new(),
    });
    g.by_user.insert(uid.to_string(), l_id.to_string());
    if waiting {
        enqueue(state, g, &package, uid, Some(l_id.to_string()));
    }
    let l = g.lobbies.get_mut(l_id).unwrap();
    push_lobby(state, l).await;
    if l.state == "playing" {
        send_start(state, l, uid).await;
    }
    Ok(())
}

fn default_settings(m: &Value, game: &str) -> Map<String, Value> {
    let g = game_of(m, game).cloned().unwrap_or(Value::Null);
    let mut s = Map::new();
    s.insert("spectators".into(), json!(g["spectate"]["allowed"].as_bool().unwrap_or(true)));
    s.insert("free_look".into(), json!(false));
    s.insert("delay_s".into(), json!(0));
    s.insert("talk_to_players".into(), json!(false));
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

// ---------------------------------------------------------------- the game

fn referee_options(o: &Map<String, Value>) -> Value {
    Value::Object(o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// The view a member gets from a referee response with views.
fn view_for(l: &Lobby, mem: &Member, views: &Value, free_look_ok: bool) -> (Value, Value) {
    if let Some(s) = mem.slot {
        if !mem.spectator {
            return (views[s.to_string()].clone(), json!(s));
        }
    }
    let _ = l;
    match &mem.watch {
        Value::Number(n) => {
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

async fn free_look_ok(state: &Shared, l: &Lobby) -> bool {
    let m = manifest(state, l).await;
    let game_has = game_of(&m, &l.game).and_then(|g| g["spectate"]["free_look"].as_bool()).unwrap_or(false);
    game_has && l.settings.get("free_look").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// Send everyone their own view from a referee response; note the end of the game.
async fn distribute(state: &Shared, l: &mut Lobby, resp: &Value) {
    if let Some(t) = resp["to_act"].as_array() {
        l.to_act = t.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect();
    }
    let views = &resp["views"];
    let fl = free_look_ok(state, l).await;
    let delay = l.settings.get("delay_s").and_then(|v| v.as_i64()).unwrap_or(0);
    let now = now_ms();
    let members: Vec<Member> = l.members.iter().filter(|m| m.human()).cloned().collect();
    for mem in members {
        let (v, of) = view_for(l, &mem, views, fl);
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
        l.state = "ended".into();
        for m in l.members.iter().filter(|m| m.human()) {
            send(state, &m.user, &l.package, json!({ "op": "ended", "session": l.table, "outcome": outcome }));
        }
        push_lobby(state, l).await;
    }
}

async fn send_start(state: &Shared, l: &Lobby, uid: &str) {
    let Some(mem) = l.member(uid) else { return };
    let m = manifest(state, l).await;
    let max = slots_max(&m, &l.game);
    let names: Vec<String> = (0..max).map(|s| l.at(s).map(|x| x.name.clone()).unwrap_or_default()).collect();
    let slot = if mem.spectator { None } else { mem.slot };
    send(state, uid, &l.package, json!({
        "op": "start", "session": l.table, "slot": slot, "here": slot.map(|s| vec![s]).unwrap_or_default(),
        "slots": names, "options": l.options,
    }));
    // and where things stand now
    if let (Some(t), Ok(r)) = (&l.table, referee::get(state, &l.package, &l.version).await) {
        let fl = free_look_ok(state, l).await;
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
        let (v, of) = view_for(l, mem, &Value::Object(views), fl);
        if !v.is_null() {
            send(state, uid, &l.package, json!({ "op": "view", "session": l.table, "view": v, "of": of }));
        }
    }
}

async fn start_game(state: &Shared, l: &mut Lobby) -> CallResult {
    let m = manifest(state, l).await;
    if l.players() < slots_min(&m, &l.game) {
        return Err(err("not_enough", "Fill every slot first"));
    }
    if l.members.iter().any(|x| x.slot.is_some() && x.human() && !x.ready && x.user != l.host) {
        return Err(err("not_ready", "Not everyone is ready"));
    }
    let r = referee::get(state, &l.package, &l.version).await.map_err(|e| err("referee", &e))?;
    if let Some(old) = l.table.take() {
        r.call(json!({ "op": "close", "table": old })).await;
    }
    let mut bots = Map::new();
    for x in &l.members {
        if let (Some(s), Some(lv)) = (x.slot, x.bot) {
            bots.insert(s.to_string(), json!(lv));
        }
    }
    let table = new_id();
    let resp = r
        .call(json!({ "op": "create", "table": table, "game": l.game, "options": referee_options(&l.options), "with_views": true }))
        .await;
    if resp["ok"].as_bool() != Some(true) {
        return Err(err(resp["error"]["code"].as_str().unwrap_or("referee"), resp["error"]["message"].as_str().unwrap_or("The game couldn't start")));
    }
    l.table = Some(table);
    l.session_n += 1;
    l.state = "playing".into();
    l.delayed.clear();
    push_lobby(state, l).await;
    let max = slots_max(&m, &l.game);
    let names: Vec<String> = (0..max).map(|s| l.at(s).map(|x| x.name.clone()).unwrap_or_default()).collect();
    for x in l.members.iter().filter(|x| x.human()) {
        let slot = if x.spectator { None } else { x.slot };
        send(state, &x.user, &l.package, json!({
            "op": "start", "session": l.table, "slot": slot, "here": slot.map(|s| vec![s]).unwrap_or_default(),
            "slots": names, "options": l.options,
        }));
    }
    distribute(state, l, &resp).await;
    Ok(())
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
    let Ok(r) = referee::get(state, &l.package, &l.version).await else { return };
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
    let Some(table) = ev["table"].as_str() else { return };
    let mut g = G.lock().await;
    let Some(l) = g.lobbies.values_mut().find(|l| l.package == package && l.version == version && l.table.as_deref() == Some(table)) else { return };
    let Ok(r) = referee::get(state, package, version).await else { return };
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

pub async fn call(state: &Shared, auth: &AuthUser, package: &str, msg: Value) -> CallResult {
    let uid = auth.id.as_str();
    let op = msg["op"].as_str().unwrap_or("").to_string();
    let (version, m) = super::active(state, package).await.ok_or(err("not_installed", "That game isn't installed here"))?;
    let mut g = G.lock().await;
    let mine: Option<String> = g.by_user.get(uid).cloned().filter(|id| g.lobbies.get(id).map(|l| l.package == package).unwrap_or(false));

    match op.as_str() {
        "hello" => {
            if let Some(id) = &mine {
                let l = g.lobbies.get_mut(id).unwrap();
                let max = slots_max(&m, &l.game);
                send(state, uid, package, json!({ "op": "lobby", "lobby": l.json(uid, max) }));
                if l.state == "playing" {
                    send_start(state, l, uid).await;
                }
            }
            return Ok(());
        }
        "list_lobbies" => {
            let game = msg["filters"]["game"].as_str();
            let mut out = vec![];
            for l in g.lobbies.values().filter(|l| l.package == package && game.map(|x| x == l.game).unwrap_or(true)) {
                if l.privacy == "hidden" && !l.invited.contains(uid) {
                    continue;
                }
                if auth.is_kid && !l.invited.contains(uid) {
                    continue;
                }
                out.push(l.listing(slots_max(&m, &l.game)));
            }
            send(state, uid, package, json!({ "op": "lobby_list", "lobbies": out }));
            return Ok(());
        }
        "host" | "quick_match" => {
            let game = msg["game"].as_str().unwrap_or("").to_string();
            let gi = game_of(&m, &game).ok_or(err("bad_game", "No such game"))?;
            if auth.is_kid && !gi["kids_ok"].as_bool().unwrap_or(false) {
                return Err(err("not_for_kids", "This game isn't available"));
            }
            if op == "quick_match" {
                if auth.is_kid {
                    return Err(err("not_for_kids", "Ask a parent to invite you to a game"));
                }
                let max = slots_max(&m, &game);
                let found = g
                    .lobbies
                    .values()
                    .filter(|l| l.package == package && l.game == game && l.state != "playing" && l.privacy == "open" && l.free_slot(max).is_some())
                    .min_by_key(|l| l.members.first().map(|x| x.joined).unwrap_or(0))
                    .map(|l| l.id.clone());
                if let Some(id) = found {
                    if mine.as_deref() != Some(id.as_str()) {
                        remove_member(state, &mut g, uid, None).await;
                        return add_member(state, &mut g, &id, uid, false).await;
                    }
                    return Ok(());
                }
            }
            remove_member(state, &mut g, uid, None).await;
            let Some(seat) = acquire(state, &mut g, package, &m, uid, None).await else {
                enqueue(state, &mut g, package, uid, None);
                return Err(err("no_seat", "All seats are in use. You're in line for the next one."));
            };
            let mut options = default_options(&m, &game);
            if let Some(o) = msg["options"].as_object() {
                for (k, v) in o {
                    if check_option(&m, &game, k, v).is_ok() {
                        options.insert(k.clone(), v.clone());
                    }
                }
            }
            let mut settings = default_settings(&m, &game);
            if let Some(s) = msg["settings"].as_object() {
                for (k, v) in s {
                    if let Ok(v) = check_setting(&m, &game, k, v) {
                        settings.insert(k.clone(), v);
                    }
                }
            }
            let mut privacy = msg["privacy"].as_str().filter(|p| ["open", "invite", "hidden"].contains(p)).unwrap_or("open").to_string();
            if auth.is_kid {
                privacy = "invite".into();
            }
            // started from a call / party / voice room: a locked lobby, everyone there invited
            let mut invited = HashSet::new();
            let origin = msg["origin"].as_str().map(|s| s.to_string());
            if let Some(o) = &origin {
                let here: Vec<String> = state.hub.voice.iter().filter(|v| v.channel_id == *o).map(|v| v.user_id.clone()).collect();
                if !here.iter().any(|u| u == uid) {
                    return Err(err("not_in_call", "Join the call first"));
                }
                privacy = "invite".into();
                invited.extend(here.into_iter().filter(|u| u != uid));
            }
            let id = new_id();
            let name = display_name(state, uid).await;
            let l = Lobby {
                id: id.clone(), package: package.to_string(), version: version.clone(), game: game.clone(), host: uid.to_string(), privacy, settings, options,
                members: vec![Member { user: uid.to_string(), name: name.clone(), slot: Some(0), spectator: false, ready: true, bot: None, seat: Some(seat), waiting: false, offline_since: None, joined: now_ms(), watch: json!("public"), kick_votes: HashSet::new() }],
                invited: invited.clone(), state: "open".into(), table: None, session_n: 0, v: 0, origin, delayed: vec![], to_act: vec![], bot_due: None,
            };
            g.lobbies.insert(id.clone(), l);
            g.by_user.insert(uid.to_string(), id.clone());
            let l = g.lobbies.get_mut(&id).unwrap();
            push_lobby(state, l).await;
            for u in invited {
                state.hub.send_user(&u, "GAME_INVITE", &json!({ "lobby": id, "package": package, "game": game, "from": uid, "from_name": name }));
            }
            return Ok(());
        }
        "join" => {
            let id = msg["id"].as_str().unwrap_or("").to_string();
            let spectate = msg["spectate"].as_bool().unwrap_or(false);
            let l = g.lobbies.get(&id).filter(|l| l.package == package).ok_or(err("not_found", "That lobby is gone"))?;
            if mine.as_deref() == Some(id.as_str()) {
                return Ok(());
            }
            let invited = l.invited.contains(uid);
            if (l.privacy != "open" || auth.is_kid) && !invited {
                return Err(err("invite_only", "This lobby is invite only"));
            }
            remove_member(state, &mut g, uid, None).await;
            return add_member(state, &mut g, &id, uid, spectate).await;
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
    let host_only = ["set_option", "set_privacy", "set_setting", "kick", "add_bot", "start", "rematch"];
    if host_only.contains(&op.as_str()) && !is_host {
        return Err(err("not_host", "Only the host can do that"));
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
            if let Some(x) = l.member_mut(uid) {
                x.ready = msg["on"].as_bool().unwrap_or(true);
            }
            push_lobby(state, l).await;
        }
        "pick_slot" => {
            let max = slots_max(&m, &g.lobbies[&id].game);
            let s = msg["slot"].as_u64().map(|s| s as usize).filter(|s| *s < max).ok_or(err("bad_slot", "No such slot"))?;
            let (taken, playing, spectating, has_seat) = {
                let l = &g.lobbies[&id];
                let me = l.member(uid).unwrap();
                (l.at(s).is_some(), l.state == "playing", me.spectator, me.seat.is_some())
            };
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
            if of == json!("all") && !free_look_ok(state, l).await {
                return Err(err("no_free_look", "Free look is off in this lobby"));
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
            let me = l.member(uid).cloned().unwrap();
            let slot = me.slot.filter(|_| !me.spectator).ok_or(err("watching", "You're watching this game"))?;
            if let Some(s) = msg["slot"].as_u64() {
                if s as usize != slot {
                    return Err(err("bad_slot", "That isn't your slot"));
                }
            }
            let r = referee::get(state, &l.package, &l.version).await.map_err(|e| err("referee", &e))?;
            let resp = r.call(json!({ "op": "apply", "table": l.table, "seat": slot, "action": msg["action"], "with_views": true })).await;
            if resp["ok"].as_bool() != Some(true) {
                return Err(err(resp["error"]["code"].as_str().unwrap_or("illegal"), resp["error"]["message"].as_str().unwrap_or("Not allowed")));
            }
            distribute(state, l, &resp).await;
        }
        "chat" => {
            let text: String = msg["text"].as_str().unwrap_or("").trim().chars().take(500).collect();
            if text.is_empty() {
                return Ok(());
            }
            let l = &g.lobbies[&id];
            let me = l.member(uid).cloned().unwrap();
            let watching = me.spectator || (l.state == "playing" && me.slot.is_none());
            for x in l.humans().filter(|x| l.can_talk(&me, x)) {
                send(state, &x.user, package, json!({ "op": "chat", "from": uid, "name": me.name, "text": text, "spectator": watching }));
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
            if auth.is_kid && p == "open" {
                return Err(err("not_for_kids", "Your lobbies are invite only"));
            }
            let l = g.lobbies.get_mut(&id).unwrap();
            l.privacy = p.to_string();
            push_lobby(state, l).await;
        }
        "set_setting" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            let key = msg["key"].as_str().unwrap_or("").to_string();
            let v = check_setting(&m, &l.game, &key, &msg["value"])?;
            l.settings.insert(key.clone(), v.clone());
            if key == "talk_to_players" && v == json!(true) {
                // talking to players turns free look off (the host can turn it back on)
                l.settings.insert("free_look".into(), json!(false));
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
            let max = slots_max(&m, &l.game);
            let s = msg["slot"].as_u64().map(|s| s as usize).filter(|s| *s < max).ok_or(err("bad_slot", "No such slot"))?;
            let levels: Vec<i64> = gi["bots"]["levels"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or(vec![1]);
            let lv = msg["level"].as_i64().filter(|l| levels.contains(l)).ok_or(err("bad_level", "No such level"))?;
            if let Some(x) = l.at(s) {
                if x.human() {
                    return Err(err("taken", "Someone is in that slot"));
                }
            }
            l.members.retain(|x| !(x.bot.is_some() && x.slot == Some(s)));
            let names = gi["bots"]["level_names"].as_array().cloned().unwrap_or_default();
            let lname = names.get((lv - 1).max(0) as usize).and_then(|n| n.as_str()).unwrap_or("Computer").to_string();
            l.members.push(Member {
                user: format!("bot{s}"), name: format!("Computer · {lname}"), slot: Some(s), spectator: false, ready: true, bot: Some(lv), seat: None,
                waiting: false, offline_since: None, joined: now_ms(), watch: Value::Null, kick_votes: HashSet::new(),
            });
            push_lobby(state, l).await;
        }
        "start" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.state == "playing" {
                return Err(err("playing", "The game is already on"));
            }
            start_game(state, l).await?;
        }
        "rematch" => {
            let l = g.lobbies.get_mut(&id).unwrap();
            if l.state != "ended" {
                return Err(err("not_ended", "The game isn't over"));
            }
            start_game(state, l).await?;
        }
        _ => return Err(err("bad_request", &format!("Unknown call {op}"))),
    }
    Ok(())
}

fn check_setting(m: &Value, game: &str, key: &str, v: &Value) -> Result<Value, (String, String)> {
    match key {
        "spectators" | "talk_to_players" => v.as_bool().map(|b| json!(b)).ok_or(err("bad_setting", "On or off")),
        "free_look" => {
            let has = game_of(m, game).and_then(|g| g["spectate"]["free_look"].as_bool()).unwrap_or(false);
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

/// Invite people (any member of an open lobby; the host otherwise).
pub async fn invite(state: &Shared, uid: &str, lobby: &str, users: &[String]) -> CallResult {
    let mut g = G.lock().await;
    let l = g.lobbies.get_mut(lobby).ok_or(err("not_found", "That lobby is gone"))?;
    if l.member(uid).is_none() {
        return Err(err("not_member", "You're not in that lobby"));
    }
    if l.privacy != "open" && l.host != uid {
        return Err(err("not_host", "Only the host can invite to this lobby"));
    }
    let from_name = l.member(uid).map(|m| m.name.clone()).unwrap_or_default();
    for u in users.iter().take(50) {
        if crate::api::safety::blocked_either(state, uid, u).await {
            continue;
        }
        l.invited.insert(u.clone());
        state.hub.send_user(u, "GAME_INVITE", &json!({ "lobby": l.id, "package": l.package, "game": l.game, "from": uid, "from_name": from_name }));
    }
    Ok(())
}

pub async fn close_package(state: &Shared, package: &str) {
    let mut g = G.lock().await;
    let ids: Vec<String> = g.lobbies.values().filter(|l| l.package == package).map(|l| l.id.clone()).collect();
    for id in ids {
        if let Some(l) = g.lobbies.remove(&id) {
            for m in l.members.iter().filter(|m| m.human()) {
                g.by_user.remove(&m.user);
                send(state, &m.user, package, json!({ "op": "kicked", "by": "", "reason": "The game was removed from this instance" }));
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

async fn tick(state: &Shared) {
    let now = now_ms();
    let mut g = G.lock().await;
    // the grace period ran out
    let gone: Vec<String> = g.lobbies.values().flat_map(|l| l.members.iter()).filter(|m| m.offline_since.map(|t| now - t > grace_ms()).unwrap_or(false)).map(|m| m.user.clone()).collect();
    for u in gone {
        remove_member(state, &mut g, &u, None).await;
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
