//! App lobbies (APP_PROTOCOL section 2.1): a quick place to talk about one shared thing in an
//! app, with its own people, chat and voice.
//!
//! A game has one lobby per session; an app has one lobby per shared thing (in WishKeeper, a
//! list). The app says what kinds of lobby it has in its manifest (`lobbies`), and opens one
//! with `lobby.open` when someone starts working on the thing. Who is in it is the app's call
//! (`people: "access"`: exactly the people the app names, nobody else, ever) or anyone's
//! (`people: "anyone"`: people let themselves in). An app with no `lobbies` just opens.
//!
//! A lobby is a chat with no server (kind `applobby`), so chat, voice, unread marks and who's
//! here work like they do in a party, and only its people can see any of it. It is "open"
//! while someone is on it: it then shows on its people's rail under the app's own icon. A
//! lobby whose kind `ends: "idle"` closes by itself; its chat stays for the next time. People
//! can bookmark it (theirs alone) or add it to a server, where it shows as a space to the
//! people of the lobby who are in that server and to nobody else.

use super::{app_or_404, places, safe_id};
use crate::error::{new_id, now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

pub const KIND: &str = "applobby";

pub async fn init(state: &Shared) {
    let _ = sqlx::query(
        "CREATE TABLE IF NOT EXISTS app_lobbies (
            id TEXT PRIMARY KEY,
            app TEXT NOT NULL,
            kind TEXT NOT NULL,
            thing TEXT NOT NULL,
            open INTEGER NOT NULL DEFAULT 0,
            opened_by TEXT,
            active_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            UNIQUE (app, kind, thing)
        )",
    )
    .execute(&state.db)
    .await;
    let _ = sqlx::query(
        "CREATE TABLE IF NOT EXISTS app_lobby_pins (
            lobby TEXT NOT NULL,
            guild_id TEXT NOT NULL,
            by_user TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (lobby, guild_id)
        )",
    )
    .execute(&state.db)
    .await;
}

// ---------------------------------------------------------------- the manifest

/// The lobby kinds an app declares. Each: `kind`, `name`, `people` ("access" | "anyone"),
/// `shows` ("people" | "everyone"), `ends` ("idle" | "app"), `server_space`, `voice`.
pub fn check_manifest(m: &Value) -> Result<(), String> {
    let Some(list) = m.get("lobbies") else { return Ok(()) };
    let list = list.as_array().ok_or("The app's lobbies must be a list")?;
    let mut seen = std::collections::HashSet::new();
    for l in list {
        let kind = l["kind"].as_str().unwrap_or("");
        if !super::safe_kind(kind) || !seen.insert(kind.to_string()) {
            return Err(format!("The app's lobby kind {kind:?} isn't valid"));
        }
        if l["name"].as_str().map(|n| n.trim().is_empty() || n.len() > 40).unwrap_or(true) {
            return Err(format!("The lobby kind {kind:?} needs a short name"));
        }
        let people = l["people"].as_str().unwrap_or("access");
        let shows = l["shows"].as_str().unwrap_or("people");
        if !["access", "anyone"].contains(&people) {
            return Err(format!("The lobby kind {kind:?} has a people rule that isn't valid"));
        }
        if !["people", "everyone"].contains(&shows) {
            return Err(format!("The lobby kind {kind:?} has a shows rule that isn't valid"));
        }
        // a lobby for chosen people is never shown to anyone else
        if people == "access" && shows == "everyone" {
            return Err(format!("The lobby kind {kind:?} can't be shown to everyone while only chosen people can be in it"));
        }
        if !["idle", "app"].contains(&l["ends"].as_str().unwrap_or("idle")) {
            return Err(format!("The lobby kind {kind:?} has an ends rule that isn't valid"));
        }
    }
    Ok(())
}

fn kind_of<'a>(m: &'a Value, kind: &str) -> Option<&'a Value> {
    m["lobbies"].as_array()?.iter().find(|l| l["kind"].as_str() == Some(kind))
}

fn anyone(k: &Value) -> bool {
    k["people"].as_str() == Some("anyone")
}

fn everyone_sees(k: &Value) -> bool {
    anyone(k) && k["shows"].as_str() == Some("everyone")
}

fn ends_idle(k: &Value) -> bool {
    k["ends"].as_str().unwrap_or("idle") == "idle"
}

pub fn has_voice(k: &Value) -> bool {
    k["voice"].as_bool().unwrap_or(true)
}

// ---------------------------------------------------------------- rows

struct Row {
    id: String,
    app: String,
    kind: String,
    thing: String,
    open: bool,
}

async fn row(state: &Shared, id: &str) -> Option<Row> {
    let r: Option<(String, String, String, String, bool)> = sqlx::query_as("SELECT id, app, kind, thing, open FROM app_lobbies WHERE id = ?").bind(id).fetch_optional(&state.db).await.ok().flatten();
    r.map(|(id, app, kind, thing, open)| Row { id, app, kind, thing, open })
}

async fn row_for(state: &Shared, app: &str, kind: &str, thing: &str) -> Option<Row> {
    let id: Option<String> = sqlx::query_scalar("SELECT id FROM app_lobbies WHERE app = ? AND kind = ? AND thing = ?").bind(app).bind(kind).bind(thing).fetch_optional(&state.db).await.ok().flatten();
    row(state, &id?).await
}

pub async fn people_of(state: &Shared, id: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ? ORDER BY rowid").bind(id).fetch_all(&state.db).await.unwrap_or_default()
}

async fn name_of(state: &Shared, id: &str) -> String {
    sqlx::query_scalar("SELECT name FROM channels WHERE id = ?").bind(id).fetch_optional(&state.db).await.ok().flatten().unwrap_or_default()
}

/// What the app is told about a lobby (a place of kind `lobby`).
pub async fn place_extra(state: &Shared, id: &str) -> Value {
    match row(state, id).await {
        Some(r) => json!({ "kind": r.kind, "thing": r.thing, "open": r.open }),
        None => Value::Null,
    }
}

/// Is this chat a lobby of this app?
pub async fn is_lobby_of(state: &Shared, app: &str, id: &str) -> bool {
    row(state, id).await.map(|r| r.app == app).unwrap_or(false)
}

/// May this lobby carry voice (its kind says so, and its app is still installed)?
pub async fn voice_ok(state: &Shared, id: &str) -> bool {
    let Some(r) = row(state, id).await else { return false };
    let Some((_, m)) = super::active(state, &r.app).await else { return false };
    kind_of(&m, &r.kind).map(has_voice).unwrap_or(false)
}

/// The people who should hear that the lobby list changed.
async fn poke(state: &Shared, extra: &[String], everyone: bool) {
    if everyone {
        state.hub.send_users(&state.hub.online_users(), "APP_LOBBIES", &json!({}));
    } else {
        state.hub.send_users(extra, "APP_LOBBIES", &json!({}));
    }
}

async fn payload(state: &Shared, id: &str) -> Option<Value> {
    crate::api::messages::dm_payload(state, id).await.ok()
}

/// Put exactly these people in the lobby. People who come in get the chat; people who go out
/// lose it at once, and are taken off its voice.
async fn set_people(state: &Shared, id: &str, want: &[String]) {
    let have = people_of(state, id).await;
    let gone: Vec<String> = have.iter().filter(|u| !want.contains(u)).cloned().collect();
    let new: Vec<String> = want.iter().filter(|u| !have.contains(u)).cloned().collect();
    for u in &gone {
        let _ = sqlx::query("DELETE FROM dm_members WHERE channel_id = ? AND user_id = ?").bind(id).bind(u).execute(&state.db).await;
        if state.hub.voice.iter().any(|v| &v.user_id == u && v.channel_id == id) {
            crate::api::voice::leave_voice(state, u).await;
        }
        let _ = sqlx::query("DELETE FROM app_bookmarks WHERE user_id = ? AND kind = 'lobby' AND target = ?").bind(u).bind(id).execute(&state.db).await;
    }
    for u in &new {
        let _ = sqlx::query("INSERT OR IGNORE INTO dm_members (channel_id, user_id) VALUES (?,?)").bind(id).bind(u).execute(&state.db).await;
    }
    if !gone.is_empty() {
        state.hub.send_users(&gone, "CHANNEL_DELETE", &json!({ "id": id }));
    }
    if let Some(v) = payload(state, id).await {
        state.hub.send_users(&new, "CHANNEL_CREATE", &v);
        let stay: Vec<String> = want.iter().filter(|u| have.contains(u)).cloned().collect();
        if !new.is_empty() || !gone.is_empty() {
            state.hub.send_users(&stay, "CHANNEL_UPDATE", &v);
        }
    }
    places::poke();
}

/// Only real people of this Llamble, and kids only in apps for kids.
async fn real_people(state: &Shared, m: &Value, ids: &[String]) -> Vec<String> {
    let kids_ok = super::has_perm(m, "kids");
    let mut out: Vec<String> = vec![];
    for u in ids {
        let r: Option<(bool, bool, String)> = sqlx::query_as("SELECT is_kid, is_bot, username FROM users WHERE id = ?").bind(u).fetch_optional(&state.db).await.ok().flatten();
        let Some((kid, bot, name)) = r else { continue };
        if bot || (kid && !kids_ok) || name.starts_with("deleted-") || out.contains(u) {
            continue;
        }
        out.push(u.clone());
    }
    out
}

// ---------------------------------------------------------------- services (the app asks)

fn ids(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).take(500).collect()).unwrap_or_default()
}

/// `lobby.open`, `lobby.people`, `lobby.rename`, `lobby.close`, `lobby.remove`, `lobby.get`.
/// Ok(result) or Err((code, message)).
pub async fn service(state: &Shared, app: &str, m: &Value, service: &str, p: &Value) -> Result<Value, (&'static str, String)> {
    let bad = |s: &str| ("bad_request", s.to_string());
    // find the lobby: by place id, or by kind and thing
    let find = |p: &Value| {
        let (pid, kind, thing) = (p["place"].as_str().unwrap_or("").to_string(), p["kind"].as_str().unwrap_or("").to_string(), p["thing"].as_str().unwrap_or("").to_string());
        let (state, app) = (state.clone(), app.to_string());
        async move {
            let r = if !pid.is_empty() { row(&state, &pid).await } else { row_for(&state, &app, &kind, &thing).await };
            r.filter(|r| r.app == app)
        }
    };
    match service {
        "lobby.open" => {
            let kind = p["kind"].as_str().unwrap_or("");
            let thing = p["thing"].as_str().unwrap_or("");
            let Some(k) = kind_of(m, kind) else { return Err(bad("the manifest doesn't list that lobby kind")) };
            if thing.is_empty() || thing.len() > 120 {
                return Err(bad("the lobby needs the thing it is about"));
            }
            let name: String = p["name"].as_str().unwrap_or("").trim().chars().take(60).collect();
            let by = p["by"].as_str().unwrap_or("").to_string();
            let mut want = real_people(state, m, &ids(&p["people"])).await;
            let by_ok = !real_people(state, m, &[by.clone()]).await.is_empty();
            if !by_ok {
                return Err(bad("the lobby needs the person who is opening it (by)"));
            }
            if !want.contains(&by) {
                if anyone(k) {
                    want.push(by.clone());
                } else {
                    return Err(("forbidden", "the person opening it isn't one of its people".into()));
                }
            }
            let now = now_ms();
            let existing = row_for(state, app, kind, thing).await;
            let was_open = existing.as_ref().map(|r| r.open).unwrap_or(false);
            let id = match existing {
                Some(r) => {
                    if !name.is_empty() && name != name_of(state, &r.id).await {
                        let _ = sqlx::query("UPDATE channels SET name = ? WHERE id = ?").bind(&name).bind(&r.id).execute(&state.db).await;
                    }
                    let _ = sqlx::query("UPDATE app_lobbies SET open = 1, opened_by = ?, active_at = ? WHERE id = ?").bind(&by).bind(now).bind(&r.id).execute(&state.db).await;
                    r.id
                }
                None => {
                    if name.is_empty() {
                        return Err(bad("a new lobby needs a name"));
                    }
                    let id = new_id();
                    let made = sqlx::query("INSERT INTO channels (id, guild_id, kind, name, owner_id, created_at, app_id) VALUES (?, NULL, ?, ?, ?, ?, ?)").bind(&id).bind(KIND).bind(&name).bind(&by).bind(now).bind(app).execute(&state.db).await;
                    if made.is_err() {
                        return Err(("internal", "couldn't make the lobby".into()));
                    }
                    let _ = sqlx::query("INSERT INTO app_lobbies (id, app, kind, thing, open, opened_by, active_at, created_at) VALUES (?, ?, ?, ?, 1, ?, ?, ?)").bind(&id).bind(app).bind(kind).bind(thing).bind(&by).bind(now).bind(now).execute(&state.db).await;
                    id
                }
            };
            // in an "anyone" lobby the people already in stay; the app only adds
            if anyone(k) {
                for u in people_of(state, &id).await {
                    if !want.contains(&u) {
                        want.push(u);
                    }
                }
            }
            set_people(state, &id, &want).await;
            if !was_open {
                poke(state, &want, everyone_sees(k)).await;
            }
            Ok(json!({ "place": places::place_with_members(state, app, &id).await }))
        }
        "lobby.people" => {
            let Some(r) = find(p).await else { return Err(("not_found", "no such lobby".into())) };
            let Some(k) = kind_of(m, &r.kind) else { return Err(bad("the manifest doesn't list that lobby kind")) };
            let before = people_of(state, &r.id).await;
            let want = real_people(state, m, &ids(&p["people"])).await;
            set_people(state, &r.id, &want).await;
            let mut all = before;
            all.extend(want.iter().cloned());
            poke(state, &all, everyone_sees(k)).await;
            Ok(json!({ "place": places::place_with_members(state, app, &r.id).await }))
        }
        "lobby.rename" => {
            let Some(r) = find(p).await else { return Err(("not_found", "no such lobby".into())) };
            let name: String = p["name"].as_str().unwrap_or("").trim().chars().take(60).collect();
            if name.is_empty() {
                return Err(bad("the lobby needs a name"));
            }
            let _ = sqlx::query("UPDATE channels SET name = ? WHERE id = ?").bind(&name).bind(&r.id).execute(&state.db).await;
            let people = people_of(state, &r.id).await;
            if let Some(v) = payload(state, &r.id).await {
                state.hub.send_users(&people, "CHANNEL_UPDATE", &v);
            }
            poke(state, &people, kind_of(m, &r.kind).map(everyone_sees).unwrap_or(false)).await;
            Ok(json!({}))
        }
        "lobby.close" => {
            let Some(r) = find(p).await else { return Err(("not_found", "no such lobby".into())) };
            close(state, &r, kind_of(m, &r.kind).map(everyone_sees).unwrap_or(false)).await;
            Ok(json!({}))
        }
        "lobby.remove" => {
            let Some(r) = find(p).await else { return Err(("not_found", "no such lobby".into())) };
            remove(state, &r.id).await;
            Ok(json!({}))
        }
        "lobby.get" => {
            let Some(r) = find(p).await else { return Ok(json!({ "place": null })) };
            Ok(json!({ "place": places::place_with_members(state, app, &r.id).await }))
        }
        _ => Err(bad("unknown lobby service")),
    }
}

async fn close(state: &Shared, r: &Row, everyone: bool) {
    if !r.open {
        return;
    }
    let _ = sqlx::query("UPDATE app_lobbies SET open = 0 WHERE id = ?").bind(&r.id).execute(&state.db).await;
    poke(state, &people_of(state, &r.id).await, everyone).await;
}

/// The thing is gone: the lobby, its chat, its bookmarks and its places in servers go too.
pub async fn remove(state: &Shared, id: &str) {
    let people = people_of(state, id).await;
    for u in &people {
        if state.hub.voice.iter().any(|v| &v.user_id == u && v.channel_id == id) {
            crate::api::voice::leave_voice(state, u).await;
        }
    }
    for q in [
        "DELETE FROM app_lobby_pins WHERE lobby = ?",
        "DELETE FROM app_bookmarks WHERE kind = 'lobby' AND target = ?",
        "DELETE FROM app_lobbies WHERE id = ?",
        "DELETE FROM messages WHERE channel_id = ?",
        "DELETE FROM dm_members WHERE channel_id = ?",
        "DELETE FROM channels WHERE id = ?",
    ] {
        let _ = sqlx::query(q).bind(id).execute(&state.db).await;
    }
    state.hub.send_users(&people, "CHANNEL_DELETE", &json!({ "id": id }));
    state.hub.send_users(&people, "APP_LOBBIES", &json!({}));
    places::poke();
}

/// The app was removed from this Llamble for good: its lobbies go.
pub async fn remove_app(state: &Shared, app: &str) {
    let all: Vec<String> = sqlx::query_scalar("SELECT id FROM app_lobbies WHERE app = ?").bind(app).fetch_all(&state.db).await.unwrap_or_default();
    for id in all {
        remove(state, &id).await;
    }
}

/// Someone went into the lobby (its door was opened): it is open again, and stays fresh.
pub async fn touch(state: &Shared, id: &str, uid: &str) {
    let Some(r) = row(state, id).await else { return };
    let _ = sqlx::query("UPDATE app_lobbies SET open = 1, active_at = ?, opened_by = CASE WHEN open = 1 THEN opened_by ELSE ? END WHERE id = ?").bind(now_ms()).bind(uid).bind(id).execute(&state.db).await;
    if !r.open {
        let everyone = match super::active(state, &r.app).await {
            Some((_, m)) => kind_of(&m, &r.kind).map(everyone_sees).unwrap_or(false),
            None => false,
        };
        poke(state, &people_of(state, id).await, everyone).await;
    }
}

fn idle_ms() -> i64 {
    std::env::var("LLAMBLE_APP_LOBBY_IDLE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(10 * 60 * 1000)
}

/// Lobbies that end when idle close once nobody has them open or is on their voice.
pub fn start(state: Shared) {
    tokio::spawn(async move {
        let every = Duration::from_millis((idle_ms() as u64 / 4).clamp(500, 30_000));
        loop {
            tokio::time::sleep(every).await;
            let open: Vec<String> = sqlx::query_scalar("SELECT id FROM app_lobbies WHERE open = 1").fetch_all(&state.db).await.unwrap_or_default();
            for id in open {
                let Some(r) = row(&state, &id).await else { continue };
                let Some((_, m)) = super::active(&state, &r.app).await else { continue };
                let Some(k) = kind_of(&m, &r.kind) else { continue };
                if !ends_idle(k) {
                    continue;
                }
                let people = people_of(&state, &id).await;
                let busy = people.iter().any(|u| state.in_space(u, &id));
                if busy {
                    let _ = sqlx::query("UPDATE app_lobbies SET active_at = ? WHERE id = ?").bind(now_ms()).bind(&id).execute(&state.db).await;
                    continue;
                }
                let at: i64 = sqlx::query_scalar("SELECT active_at FROM app_lobbies WHERE id = ?").bind(&id).fetch_one(&state.db).await.unwrap_or(0);
                if now_ms() - at >= idle_ms() {
                    close(&state, &r, everyone_sees(k)).await;
                }
            }
        }
    });
}

// ---------------------------------------------------------------- what people see

async fn lobby_json(state: &Shared, r: &Row, m: &Value, uid: &str, mine: bool) -> Value {
    let k = kind_of(m, &r.kind).cloned().unwrap_or(json!({}));
    let people = people_of(state, &r.id).await;
    // its places in servers: only the servers this person is in
    let pins: Vec<String> = sqlx::query_scalar("SELECT p.guild_id FROM app_lobby_pins p JOIN members m ON m.guild_id = p.guild_id AND m.user_id = ? WHERE p.lobby = ? ORDER BY p.created_at")
        .bind(uid)
        .bind(&r.id)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
    json!({
        "id": r.id, "app": r.app, "kind": r.kind, "kind_name": k["name"], "thing": r.thing, "name": name_of(state, &r.id).await,
        "open": r.open, "mine": mine, "people": people.len(),
        "guilds": if mine { pins } else { vec![] },
        "can": { "server_space": k["server_space"].as_bool().unwrap_or(false), "voice": has_voice(&k), "join": !mine && anyone(&k) },
    })
}

/// Your lobbies (open or not: bookmarks and servers show them either way), and the open ones
/// anyone may walk into.
pub async fn list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let mut out = vec![];
    let mine: Vec<String> = sqlx::query_scalar("SELECT l.id FROM app_lobbies l JOIN dm_members d ON d.channel_id = l.id WHERE d.user_id = ? ORDER BY l.active_at DESC").bind(&auth.id).fetch_all(&state.db).await?;
    for id in &mine {
        let Some(r) = row(&state, id).await else { continue };
        let Some((_, m)) = super::active(&state, &r.app).await else { continue };
        if super::access(&state, &r.app, &m, &auth.id).await.is_err() {
            continue;
        }
        out.push(lobby_json(&state, &r, &m, &auth.id, true).await);
    }
    let open: Vec<String> = sqlx::query_scalar("SELECT id FROM app_lobbies WHERE open = 1 ORDER BY active_at DESC").fetch_all(&state.db).await?;
    for id in open.iter().filter(|id| !mine.contains(id)) {
        let Some(r) = row(&state, id).await else { continue };
        let Some((_, m)) = super::active(&state, &r.app).await else { continue };
        if !kind_of(&m, &r.kind).map(everyone_sees).unwrap_or(false) || super::access(&state, &r.app, &m, &auth.id).await.is_err() {
            continue;
        }
        out.push(lobby_json(&state, &r, &m, &auth.id, false).await);
    }
    Ok(Json(json!({ "lobbies": out })))
}

async fn mine_or_404(state: &Shared, id: &str, uid: &str) -> ApiResult<(Row, Value)> {
    let r = row(state, id).await.ok_or_else(AppError::not_found)?;
    if !people_of(state, id).await.iter().any(|u| u == uid) {
        return Err(AppError::not_found());
    }
    let (_, m) = app_or_404(state, &r.app).await?;
    Ok((r, m))
}

/// Walk into a lobby that anyone may be in.
pub async fn join(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let r = row(&state, &id).await.ok_or_else(AppError::not_found)?;
    let (_, m) = app_or_404(&state, &r.app).await?;
    super::access(&state, &r.app, &m, &auth.id).await.map_err(|e| AppError::forbidden_msg(e.1))?;
    let k = kind_of(&m, &r.kind).ok_or_else(AppError::not_found)?;
    let mut people = people_of(&state, &id).await;
    if !people.contains(&auth.id) {
        // a lobby for chosen people looks like it isn't there
        if !anyone(k) || !r.open {
            return Err(AppError::not_found());
        }
        if real_people(&state, &m, &[auth.id.clone()]).await.is_empty() {
            return Err(AppError::forbidden_msg("This app isn't for kid accounts"));
        }
        people.push(auth.id.clone());
        set_people(&state, &id, &people).await;
        poke(&state, &people, everyone_sees(k)).await;
    }
    Ok(Json(json!({ "channel": payload(&state, &id).await })))
}

#[derive(Deserialize)]
pub struct PinReq {
    pub guild_id: String,
}

/// Add the lobby to a server: a space there for the lobby's people who are in that server,
/// and nobody else. It works like a bookmark for all of them.
pub async fn pin(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(req): Json<PinReq>) -> ApiResult<Json<Value>> {
    let (r, m) = mine_or_404(&state, &id, &auth.id).await?;
    let k = kind_of(&m, &r.kind).ok_or_else(AppError::not_found)?;
    if !k["server_space"].as_bool().unwrap_or(false) {
        return Err(AppError::bad("This kind of lobby can't be added to a server"));
    }
    let member: Option<i64> = sqlx::query_scalar("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?").bind(&req.guild_id).bind(&auth.id).fetch_optional(&state.db).await?;
    if member.is_none() {
        return Err(AppError::not_found());
    }
    sqlx::query("INSERT OR IGNORE INTO app_lobby_pins (lobby, guild_id, by_user, created_at) VALUES (?, ?, ?, ?)").bind(&id).bind(&req.guild_id).bind(&auth.id).bind(now_ms()).execute(&state.db).await?;
    poke(&state, &people_of(&state, &id).await, false).await;
    Ok(Json(json!({})))
}

pub async fn unpin(State(state): State<Shared>, auth: AuthUser, Path((id, guild)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    mine_or_404(&state, &id, &auth.id).await?;
    let member: Option<i64> = sqlx::query_scalar("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?").bind(&guild).bind(&auth.id).fetch_optional(&state.db).await?;
    if member.is_none() {
        return Err(AppError::not_found());
    }
    sqlx::query("DELETE FROM app_lobby_pins WHERE lobby = ? AND guild_id = ?").bind(&id).bind(&guild).execute(&state.db).await?;
    poke(&state, &people_of(&state, &id).await, false).await;
    Ok(Json(json!({})))
}

/// For bookmarks: the lobby, if this person is still one of its people.
pub async fn bookmark_json(state: &Shared, id: &str, uid: &str) -> Option<Value> {
    let r = row(state, id).await?;
    if !people_of(state, id).await.iter().any(|u| u == uid) {
        return None;
    }
    Some(json!({ "id": r.id, "name": name_of(state, id).await, "open": r.open }))
}

/// A lobby id an app may use in a bookmark: a real lobby of that app.
pub async fn valid_bookmark(state: &Shared, app: &str, id: &str) -> bool {
    safe_id(app) && is_lobby_of(state, app, id).await
}
