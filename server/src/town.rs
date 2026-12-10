//! What a space type shows live: who is walking around in it, and its settings.
//!
//! A space type (spaces.rs) that speaks `llamble-town-square/1` shows a server as a place you
//! walk around. Everything it shows of the server (its spaces, their messages and posts, who's
//! in a voice room, the games running) the person's own app already has, and gives to the frame
//! itself; posting and joining voice go through the app's normal calls. So nothing here hands
//! out content, and a space type can never see or do more than the person it runs for.
//!
//! What only the server can do is here:
//!   - **People.** Per space, in memory: who has it open, where they stand and which way they
//!     face. A position is "this person says they're here": clamped, rate-limited, and passed on
//!     about ten times a second to the others in the same copy. People who blocked each other
//!     (either way) never see each other. A space fills a copy up to the space type's
//!     `capacity`, then starts another.
//!   - **Settings.** Per space: which of the space type's buildings are switched on and which
//!     of the server's spaces are hidden from it. The people who manage the server's spaces set
//!     them; everyone in the space gets the change live.

use crate::error::{ApiResult, AppError};
use crate::models::load_channel;
use crate::perms;
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, State};
use axum::routing::put;
use axum::{Json, Router};
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// how far from the middle anyone can say they are (m)
const BOUND: f64 = 500.0;
/// positions taken from one person: at most one every this many ms
const POS_EVERY_MS: u128 = 80;
/// positions passed on to the others: this often
const FLUSH_MS: u64 = 100;
const DEFAULT_CAPACITY: usize = 50;

struct Person {
    name: String,
    conn: u64,
    copy: usize,
    x: f64,
    y: f64,
    z: f64,
    yaw: f64,
    moving: bool,
    color: String,
    /// people this person never sees and who never see them (a block either way)
    apart: HashSet<String>,
    last_pos: Instant,
    dirty: bool,
}

#[derive(Default)]
struct Town {
    capacity: usize,
    people: HashMap<String, Person>,
}

static TOWNS: Lazy<DashMap<String, Town>> = Lazy::new(Default::default);
/// the space each connection has open
static OPEN: Lazy<DashMap<u64, String>> = Lazy::new(Default::default);

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS space_settings (
    channel_id TEXT PRIMARY KEY,
    buildings TEXT NOT NULL DEFAULT '{}',   -- {building id: on}
    hidden TEXT NOT NULL DEFAULT '[]'       -- [space ids]
);
"#,
    )
    .execute(&state.db)
    .await;
    let st = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(FLUSH_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            flush(&st);
        }
    });
}

pub fn routes() -> Router<Shared> {
    Router::new().route("/api/channels/{cid}/space-type/settings", put(set_settings))
}

// ------------------------------------------------------------------ settings

/// The switches for one space: every building the space type has (its own default unless
/// someone changed it), and the spaces hidden from it.
pub async fn settings(state: &Shared, cid: &str, manifest: &Value) -> Value {
    let row: Option<(String, String)> = sqlx::query_as("SELECT buildings, hidden FROM space_settings WHERE channel_id = ?").bind(cid).fetch_optional(&state.db).await.ok().flatten();
    let (b, h) = row.unwrap_or_else(|| ("{}".into(), "[]".into()));
    let saved: Map<String, Value> = serde_json::from_str(&b).unwrap_or_default();
    let mut buildings = Map::new();
    for d in manifest["space"]["buildings"].as_array().into_iter().flatten() {
        let Some(id) = d["id"].as_str() else { continue };
        let on = saved.get(id).and_then(Value::as_bool).unwrap_or_else(|| d["default"].as_bool().unwrap_or(true));
        buildings.insert(id.to_string(), json!(on));
    }
    json!({ "buildings": buildings, "hidden": serde_json::from_str::<Value>(&h).unwrap_or(json!([])) })
}

#[derive(Deserialize)]
pub struct SettingsReq {
    #[serde(default)]
    pub buildings: Option<HashMap<String, bool>>,
    #[serde(default)]
    pub hidden: Option<Vec<String>>,
}

/// Switch buildings on or off, or hide spaces from it (the people who manage this server's spaces).
pub async fn set_settings(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(r): Json<SettingsReq>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await.map_err(|_| AppError::not_found())?;
    let (Some(gid), "space_type") = (ch.guild_id.clone(), ch.kind.as_str()) else { return Err(AppError::not_found()) };
    perms::require_guild(&state.db, &gid, &auth.id, perms::MANAGE_CHANNELS).await?;
    let Some(m) = crate::spaces::manifest_of(&state, &cid).await else { return Err(AppError::bad("This space's add-on isn't on this Llamble")) };
    let now = settings(&state, &cid, &m).await;
    let mut buildings: Map<String, Value> = now["buildings"].as_object().cloned().unwrap_or_default();
    if let Some(b) = r.buildings {
        for (k, on) in b {
            // only the buildings this space type has
            if buildings.contains_key(&k) {
                buildings.insert(k, json!(on));
            }
        }
    }
    let hidden: Vec<String> = match r.hidden {
        Some(h) => {
            // only this server's own spaces, each once
            let mine: HashSet<String> = sqlx::query_scalar("SELECT id FROM channels WHERE guild_id = ?").bind(&gid).fetch_all(&state.db).await?.into_iter().collect();
            let mut seen = HashSet::new();
            h.into_iter().filter(|id| mine.contains(id) && seen.insert(id.clone())).take(500).collect()
        }
        None => now["hidden"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect(),
    };
    sqlx::query("INSERT INTO space_settings (channel_id, buildings, hidden) VALUES (?1, ?2, ?3) ON CONFLICT(channel_id) DO UPDATE SET buildings = ?2, hidden = ?3")
        .bind(&cid)
        .bind(Value::Object(buildings.clone()).to_string())
        .bind(json!(hidden).to_string())
        .execute(&state.db)
        .await?;
    let out = json!({ "channel": cid, "buildings": buildings, "hidden": hidden });
    state.emit_guild(&gid, "SPACE_SETTINGS_UPDATE", &out).await;
    Ok(Json(out))
}

/// A space was deleted: its settings go, and whoever was in it is told it's gone by the app.
pub async fn space_deleted(state: &Shared, cid: &str) {
    let _ = sqlx::query("DELETE FROM space_settings WHERE channel_id = ?").bind(cid).execute(&state.db).await;
    if let Some((_, t)) = TOWNS.remove(cid) {
        for p in t.people.values() {
            OPEN.remove(&p.conn);
        }
    }
}

// ------------------------------------------------------------------ people

/// A steady color per person, until avatars have looks of their own.
fn color_of(uid: &str) -> String {
    const COLORS: [&str; 12] = ["#3f8cff", "#ff8a3d", "#7bd146", "#c068e0", "#ffd23f", "#ff5d7a", "#35c9c0", "#9a7bff", "#f2a65a", "#5fb3ff", "#8fd16a", "#e07ab8"];
    let h = uid.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    COLORS[(h as usize) % COLORS.len()].to_string()
}

fn clamp(v: &Value, lo: f64, hi: f64) -> f64 {
    let f = v.as_f64().unwrap_or(0.0);
    if f.is_finite() { (f.clamp(lo, hi) * 100.0).round() / 100.0 } else { 0.0 }
}

fn card(uid: &str, p: &Person) -> Value {
    json!({ "user": uid, "name": p.name, "x": p.x, "y": p.y, "z": p.z, "yaw": p.yaw, "moving": p.moving, "look": { "color": p.color } })
}

/// The copy a newcomer goes in: the first with room.
fn pick_copy(t: &Town) -> usize {
    let mut counts: HashMap<usize, usize> = HashMap::new();
    for p in t.people.values() {
        *counts.entry(p.copy).or_default() += 1;
    }
    (1..).find(|c| counts.get(c).copied().unwrap_or(0) < t.capacity.max(1)).unwrap_or(1)
}

/// A message from the app (gateway op `town`): `do` is `enter`, `pos` or `leave`.
pub async fn from_app(state: &Shared, auth: &AuthUser, conn: u64, v: &Value) {
    match v["do"].as_str() {
        Some("enter") => {
            if let Some(space) = v["space"].as_str() {
                enter(state, auth, conn, space).await;
            }
        }
        Some("pos") => pos(&auth.id, conn, v),
        Some("leave") => leave(state, &auth.id, conn),
        _ => {}
    }
}

async fn enter(state: &Shared, auth: &AuthUser, conn: u64, space: &str) {
    // the same checks as opening the space
    let Ok(ch) = load_channel(&state.db, space).await else { return };
    if ch.kind != "space_type" || ch.guild_id.is_none() || perms::require_channel(&state.db, &ch, &auth.id, perms::VIEW).await.is_err() {
        return;
    }
    let Some(m) = crate::spaces::manifest_of(state, space).await else { return };
    // one place at a time per connection, and one avatar per person in a space
    leave(state, &auth.id, conn);
    let name: String = sqlx::query_scalar("SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE id = ?").bind(&auth.id).fetch_optional(&state.db).await.ok().flatten().unwrap_or_default();
    let pairs: Vec<(String, String)> = sqlx::query_as("SELECT user_id, blocked_id FROM blocks WHERE user_id = ?1 OR blocked_id = ?1").bind(&auth.id).fetch_all(&state.db).await.unwrap_or_default();
    let apart: HashSet<String> = pairs.into_iter().map(|(a, b)| if a == auth.id { b } else { a }).collect();
    let capacity = m["space"]["capacity"].as_u64().map(|c| c as usize).filter(|c| *c > 0).unwrap_or(DEFAULT_CAPACITY).min(500);

    let (copy, me, others, replaced) = {
        let mut t = TOWNS.entry(space.to_string()).or_default();
        t.capacity = capacity;
        // this person's other device had the space open: this one takes over
        let replaced = t.people.remove(&auth.id).map(|p| p.conn);
        let copy = pick_copy(&t);
        for (uid, p) in t.people.iter_mut() {
            if apart.contains(uid) {
                p.apart.insert(auth.id.clone());
            }
        }
        let p = Person { name, conn, copy, x: 0.0, y: 0.0, z: 0.0, yaw: 0.0, moving: false, color: color_of(&auth.id), apart, last_pos: Instant::now() - Duration::from_secs(1), dirty: false };
        let me = card(&auth.id, &p);
        let others: Vec<(String, Value)> = t.people.iter().filter(|(uid, o)| o.copy == copy && !p.apart.contains(*uid)).map(|(uid, o)| (uid.clone(), card(uid, o))).collect();
        t.people.insert(auth.id.clone(), p);
        (copy, me, others, replaced)
    };
    if let Some(old) = replaced {
        OPEN.remove(&old);
    }
    OPEN.insert(conn, space.to_string());
    state.hub.send_user(&auth.id, "TOWN_PEOPLE", &json!({ "space": space, "copy": copy, "capacity": capacity, "people": others.iter().map(|(_, c)| c).collect::<Vec<_>>() }));
    let ids: Vec<String> = others.into_iter().map(|(u, _)| u).collect();
    state.hub.send_users(&ids, "TOWN_JOINED", &json!({ "space": space, "person": me }));
}

fn pos(uid: &str, conn: u64, v: &Value) {
    let Some(space) = OPEN.get(&conn).map(|s| s.clone()) else { return };
    let Some(mut t) = TOWNS.get_mut(&space) else { return };
    let Some(p) = t.people.get_mut(uid) else { return };
    if p.conn != conn || p.last_pos.elapsed().as_millis() < POS_EVERY_MS {
        return;
    }
    p.last_pos = Instant::now();
    p.x = clamp(&v["x"], -BOUND, BOUND);
    p.y = clamp(&v["y"], -50.0, 200.0);
    p.z = clamp(&v["z"], -BOUND, BOUND);
    p.yaw = clamp(&v["yaw"], -7.0, 7.0);
    p.moving = v["moving"].as_bool().unwrap_or(false);
    p.dirty = true;
}

/// This connection closed the space (or went away).
pub fn leave(state: &Shared, uid: &str, conn: u64) {
    let Some((_, space)) = OPEN.remove(&conn) else { return };
    let mut tell: Vec<String> = vec![];
    let mut empty = false;
    if let Some(mut t) = TOWNS.get_mut(&space) {
        if t.people.get(uid).is_some_and(|p| p.conn == conn) {
            if let Some(me) = t.people.remove(uid) {
                tell = t.people.iter().filter(|(u, o)| o.copy == me.copy && !me.apart.contains(*u)).map(|(u, _)| u.clone()).collect();
            }
        }
        empty = t.people.is_empty();
    }
    if empty {
        TOWNS.remove_if(&space, |_, t| t.people.is_empty());
    }
    state.hub.send_users(&tell, "TOWN_LEFT", &json!({ "space": space, "user": uid }));
}

/// Someone blocked someone: from now on neither sees the other walking around.
pub fn blocked(state: &Shared, a: &str, b: &str) {
    for mut t in TOWNS.iter_mut() {
        let space = t.key().clone();
        let both = t.people.get(a).map(|p| p.copy).zip(t.people.get(b).map(|p| p.copy));
        if let Some(p) = t.people.get_mut(a) {
            p.apart.insert(b.to_string());
        }
        if let Some(p) = t.people.get_mut(b) {
            p.apart.insert(a.to_string());
        }
        if both.is_some_and(|(x, y)| x == y) {
            state.hub.send_user(a, "TOWN_LEFT", &json!({ "space": space, "user": b }));
            state.hub.send_user(b, "TOWN_LEFT", &json!({ "space": space, "user": a }));
        }
    }
}

/// Pass on who moved since last time, to the others in their copy.
fn flush(state: &Shared) {
    for mut t in TOWNS.iter_mut() {
        let space = t.key().clone();
        let moved: Vec<(String, usize, Value)> = t
            .people
            .iter_mut()
            .filter(|(_, p)| p.dirty)
            .map(|(uid, p)| {
                p.dirty = false;
                (uid.clone(), p.copy, json!({ "user": uid, "x": p.x, "y": p.y, "z": p.z, "yaw": p.yaw, "moving": p.moving }))
            })
            .collect();
        if moved.is_empty() {
            continue;
        }
        for (uid, p) in t.people.iter() {
            let moves: Vec<&Value> = moved.iter().filter(|(who, copy, _)| who != uid && *copy == p.copy && !p.apart.contains(who)).map(|(_, _, m)| m).collect();
            if !moves.is_empty() {
                state.hub.send_user(uid, "TOWN_MOVES", &json!({ "space": space, "moves": moves }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(copy: usize) -> Person {
        Person { name: "x".into(), conn: 1, copy, x: 0.0, y: 0.0, z: 0.0, yaw: 0.0, moving: false, color: color_of("x"), apart: HashSet::new(), last_pos: Instant::now(), dirty: false }
    }

    #[test]
    fn a_copy_fills_then_another_starts() {
        let mut t = Town { capacity: 2, people: HashMap::new() };
        assert_eq!(pick_copy(&t), 1);
        t.people.insert("a".into(), person(1));
        assert_eq!(pick_copy(&t), 1);
        t.people.insert("b".into(), person(1));
        assert_eq!(pick_copy(&t), 2);
        t.people.insert("c".into(), person(2));
        t.people.remove("a");
        assert_eq!(pick_copy(&t), 1, "room in the first copy again");
    }

    #[test]
    fn positions_are_clamped() {
        assert_eq!(clamp(&json!(1e9), -BOUND, BOUND), BOUND);
        assert_eq!(clamp(&json!(-1e9), -BOUND, BOUND), -BOUND);
        assert_eq!(clamp(&json!(1.23456), -BOUND, BOUND), 1.23);
        assert_eq!(clamp(&json!("no"), -BOUND, BOUND), 0.0);
    }
}
