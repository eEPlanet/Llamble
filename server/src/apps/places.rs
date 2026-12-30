//! People and places as apps see them (APP_PROTOCOL section 2), and membership events.
//!
//! A place is an app space in a server (a space of kind `app` for this app: whoever can see
//! it), a DM or a party (the people in it). Place ids are Llamble's space and chat ids. Apps
//! never keep membership lists; Llamble tells them who joins and leaves (`place_changed`, with
//! the time), when a place goes (`place_closed`) and when a person leaves the Llamble
//! (`person_removed`). Llamble remembers who was in each place an app has seen, and works out
//! the changes whenever servers, spaces, roles, DMs or parties change (and every 20 seconds).

use super::{has_perm, runtime};
use crate::error::{now_ms, ApiResult};
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::Json;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::time::Duration;

/// A person: {id, name, avatar, kid, guardians, kids}.
pub async fn person(state: &Shared, uid: &str) -> Option<Value> {
    let r: Option<(String, String, bool, bool)> = sqlx::query_as("SELECT display_name, username, is_kid, is_bot FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    let (name, username, kid, bot) = r?;
    if bot || username.starts_with("deleted-") {
        return None;
    }
    let guardians: Vec<String> = sqlx::query_scalar("SELECT guardian_id FROM guardians WHERE kid_id = ? ORDER BY guardian_id").bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    let kids: Vec<String> = sqlx::query_scalar("SELECT kid_id FROM guardians WHERE guardian_id = ? ORDER BY kid_id").bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    // (pictures need a sign-in the app's frame doesn't have: apps show initials)
    Some(json!({ "id": uid, "name": if name.is_empty() { username } else { name }, "avatar": Value::Null, "kid": kid, "guardians": guardians, "kids": kids }))
}

pub async fn people(state: &Shared, ids: &[String]) -> Vec<Value> {
    let mut out = vec![];
    for i in ids.iter().take(500) {
        if let Some(p) = person(state, i).await {
            out.push(p);
        }
    }
    out
}

struct Chan {
    id: String,
    guild_id: Option<String>,
    kind: String,
    name: String,
    app_id: Option<String>,
}

async fn chan(state: &Shared, id: &str) -> Option<Chan> {
    let r: Option<(String, Option<String>, String, String, Option<String>)> =
        sqlx::query_as("SELECT id, guild_id, kind, name, app_id FROM channels WHERE id = ?").bind(id).fetch_optional(&state.db).await.ok().flatten();
    r.map(|(id, guild_id, kind, name, app_id)| Chan { id, guild_id, kind, name, app_id })
}

/// Is this a place for this app: one of its spaces, a DM (not with the AI bot) or a party.
async fn is_place(state: &Shared, app: &str, c: &Chan) -> bool {
    if crate::features::kind_off(&c.kind).is_some() {
        return false; // turned off on this instance
    }
    match c.kind.as_str() {
        "app" => c.app_id.as_deref() == Some(app) && c.guild_id.is_some(),
        "party" => true,
        // one of this app's lobbies (lobbies.rs)
        super::lobbies::KIND => c.app_id.as_deref() == Some(app),
        "dm" => {
            let bots: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM dm_members d JOIN users u ON u.id = d.user_id WHERE d.channel_id = ? AND u.is_bot = 1").bind(&c.id).fetch_one(&state.db).await.unwrap_or(1);
            bots == 0
        }
        _ => false,
    }
}

fn place_kind(kind: &str) -> &'static str {
    match kind {
        "app" => "space",
        "party" => "party",
        super::lobbies::KIND => "lobby",
        _ => "dm",
    }
}

async fn place_json(state: &Shared, c: &Chan) -> Value {
    let kind = place_kind(&c.kind);
    let mut v = json!({ "id": c.id, "kind": kind, "name": c.name });
    match kind {
        "space" => {
            let g = c.guild_id.clone().unwrap_or_default();
            let gname: String = sqlx::query_scalar("SELECT name FROM guilds WHERE id = ?").bind(&g).fetch_optional(&state.db).await.ok().flatten().unwrap_or_default();
            v["server"] = json!({ "id": g, "name": gname });
        }
        "dm" => {
            let names: Vec<String> = sqlx::query_scalar("SELECT u.display_name FROM dm_members d JOIN users u ON u.id = d.user_id WHERE d.channel_id = ? ORDER BY d.rowid").bind(&c.id).fetch_all(&state.db).await.unwrap_or_default();
            v["name"] = json!(names.join(", "));
        }
        "lobby" => v["lobby"] = super::lobbies::place_extra(state, &c.id).await,
        _ => {}
    }
    v
}

/// The place (no members), if it's a place for this app.
pub async fn place(state: &Shared, app: &str, pid: &str) -> Option<Value> {
    let c = chan(state, pid).await?;
    if !is_place(state, app, &c).await {
        return None;
    }
    Some(place_json(state, &c).await)
}

/// Who is in a place now (None: it's gone, or not a place for this app). Kids only count in
/// apps for kids.
pub async fn members(state: &Shared, app: &str, pid: &str) -> Option<Vec<String>> {
    let c = chan(state, pid).await?;
    if !is_place(state, app, &c).await {
        return None;
    }
    let ids: Vec<String> = match &c.guild_id {
        Some(g) => {
            let all: Vec<String> = sqlx::query_scalar("SELECT m.user_id FROM members m JOIN users u ON u.id = m.user_id WHERE m.guild_id = ? AND u.is_bot = 0 ORDER BY m.joined_at").bind(g).fetch_all(&state.db).await.ok()?;
            let ch = crate::models::load_channel(&state.db, pid).await.ok()?;
            let mut out = vec![];
            for u in all {
                if crate::perms::channel_perms(&state.db, &ch, &u).await.map(|p| p & crate::perms::VIEW != 0).unwrap_or(false) {
                    out.push(u);
                }
            }
            out
        }
        None => sqlx::query_scalar("SELECT d.user_id FROM dm_members d JOIN users u ON u.id = d.user_id WHERE d.channel_id = ? AND u.is_bot = 0 ORDER BY d.rowid").bind(pid).fetch_all(&state.db).await.ok()?,
    };
    let kids_ok = super::active(state, app).await.map(|(_, m)| has_perm(&m, "kids")).unwrap_or(false);
    let mut out = vec![];
    for u in ids {
        let (kid, name): (bool, String) = sqlx::query_as("SELECT is_kid, username FROM users WHERE id = ?").bind(&u).fetch_one(&state.db).await.unwrap_or((false, String::new()));
        if (kid && !kids_ok) || name.starts_with("deleted-") {
            continue;
        }
        out.push(u);
    }
    Some(out)
}

pub async fn in_place(state: &Shared, app: &str, pid: &str, uid: &str) -> bool {
    members(state, app, pid).await.map(|m| m.iter().any(|x| x == uid)).unwrap_or(false)
}

/// The place with its members (places.get).
pub async fn place_with_members(state: &Shared, app: &str, pid: &str) -> Option<Value> {
    let mut p = place(state, app, pid).await?;
    p["members"] = json!(members(state, app, pid).await?);
    Some(p)
}

/// Every place this person is in where this app can share: its spaces they can see, and all
/// their DMs and parties.
pub async fn places_for(state: &Shared, app: &str, uid: &str) -> Vec<Value> {
    let mut out = vec![];
    let spaces: Vec<String> = sqlx::query_scalar(
        "SELECT c.id FROM channels c JOIN members m ON m.guild_id = c.guild_id WHERE c.kind = 'app' AND c.app_id = ? AND m.user_id = ? ORDER BY c.guild_id, c.position, c.created_at",
    )
    .bind(app)
    .bind(uid)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let chats: Vec<String> = sqlx::query_scalar(
        "SELECT c.id FROM channels c JOIN dm_members d ON d.channel_id = c.id WHERE d.user_id = ? AND (c.kind IN ('dm', 'party') OR (c.kind = 'applobby' AND c.app_id = ?)) ORDER BY CASE c.kind WHEN 'dm' THEN 0 WHEN 'party' THEN 1 ELSE 2 END, c.created_at",
    )
    .bind(uid)
    .bind(app)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    for id in spaces.into_iter().chain(chats) {
        let Some(c) = chan(state, &id).await else { continue };
        if !is_place(state, app, &c).await {
            continue;
        }
        if c.guild_id.is_some() {
            let Ok(ch) = crate::models::load_channel(&state.db, &id).await else { continue };
            if crate::perms::channel_perms(&state.db, &ch, uid).await.map(|p| p & crate::perms::VIEW == 0).unwrap_or(true) {
                continue;
            }
        }
        out.push(place_json(state, &c).await);
    }
    out
}

// ---------------------------------------------------------------- membership events

static POKE: Lazy<tokio::sync::Notify> = Lazy::new(tokio::sync::Notify::new);

/// Something about servers, spaces, roles, DMs or parties changed: check the places apps know.
pub fn poke() {
    POKE.notify_one();
}

/// Membership events Llamble's own events mean (called for every event sent to people).
pub fn event_sent(t: &str) {
    if t.starts_with("GUILD_") || t == "CHANNEL_CREATE" || t == "CHANNEL_UPDATE" || t == "CHANNEL_DELETE" || t == "USER_UPDATE" {
        poke();
    }
}

/// Remember places an app has seen, with who is in them now (only new ones).
pub async fn track(state: &Shared, app: &str, places: &[Value]) {
    for p in places {
        let Some(id) = p["id"].as_str() else { continue };
        let known: Option<i64> = sqlx::query_scalar("SELECT 1 FROM app_places WHERE app = ? AND place = ?").bind(app).bind(id).fetch_optional(&state.db).await.ok().flatten();
        if known.is_some() {
            continue;
        }
        let m = match p.get("members").and_then(|m| m.as_array()) {
            Some(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            None => members(state, app, id).await.unwrap_or_default(),
        };
        let _ = sqlx::query("INSERT OR IGNORE INTO app_places (app, place, kind, name, members, closed) VALUES (?, ?, ?, ?, ?, 0)")
            .bind(app)
            .bind(id)
            .bind(p["kind"].as_str().unwrap_or(""))
            .bind(p["name"].as_str().unwrap_or(""))
            .bind(json!(m).to_string())
            .execute(&state.db)
            .await;
    }
}

fn tick_ms() -> u64 {
    std::env::var("LLAMBLE_APP_PLACES_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000)
}

pub fn start(state: Shared) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = POKE.notified() => tokio::time::sleep(Duration::from_millis(250)).await,
                _ = tokio::time::sleep(Duration::from_millis(tick_ms())) => {}
            }
            reconcile(&state).await;
        }
    });
}

static RECONCILING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Work out what changed in the places apps know, and tell them.
pub async fn reconcile(state: &Shared) {
    let _g = RECONCILING.lock().await;
    for app in super::installed_ids(state).await {
        reconcile_app(state, &app).await;
    }
}

pub async fn reconcile_app(state: &Shared, app: &str) {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as("SELECT place, kind, name, members FROM app_places WHERE app = ? AND closed = 0").bind(app).fetch_all(&state.db).await.unwrap_or_default();
    for (pid, kind, name, raw) in rows {
        let before: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        match members(state, app, &pid).await {
            None => {
                let _ = sqlx::query("UPDATE app_places SET closed = 1 WHERE app = ? AND place = ?").bind(app).bind(&pid).execute(&state.db).await;
                runtime::tell(state, app, json!({ "op": "place_closed", "place": { "id": pid, "kind": kind, "name": name } })).await;
                for u in &before {
                    super::bridge::send_places(state, app, u).await;
                }
            }
            Some(now) => {
                let joined: Vec<String> = now.iter().filter(|u| !before.contains(u)).cloned().collect();
                let left: Vec<String> = before.iter().filter(|u| !now.contains(u)).cloned().collect();
                if joined.is_empty() && left.is_empty() {
                    continue;
                }
                let p = place(state, app, &pid).await.unwrap_or_else(|| json!({ "id": pid, "kind": kind, "name": name }));
                let _ = sqlx::query("UPDATE app_places SET members = ?, name = ? WHERE app = ? AND place = ?")
                    .bind(json!(now).to_string())
                    .bind(p["name"].as_str().unwrap_or(&name))
                    .bind(app)
                    .bind(&pid)
                    .execute(&state.db)
                    .await;
                runtime::tell(state, app, json!({ "op": "place_changed", "place": p, "joined": joined, "left": left, "at": super::iso(now_ms()) })).await;
                for u in joined.iter().chain(left.iter()) {
                    super::bridge::send_places(state, app, u).await;
                }
            }
        }
    }
    // people who left the Llamble: the app keeps their personal data until delete_after
    let gone: Vec<String> = sqlx::query_scalar(
        "SELECT p.user_id FROM app_people p LEFT JOIN users u ON u.id = p.user_id WHERE p.app = ? AND (u.id IS NULL OR u.username LIKE 'deleted-%')",
    )
    .bind(app)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    for uid in gone {
        let after = now_ms() + super::storage::person_keep_ms(state).await;
        let _ = sqlx::query("INSERT OR REPLACE INTO app_person_removed (app, user_id, delete_after) VALUES (?, ?, ?)").bind(app).bind(&uid).bind(after).execute(&state.db).await;
        let _ = sqlx::query("DELETE FROM app_people WHERE app = ? AND user_id = ?").bind(app).bind(&uid).execute(&state.db).await;
        let _ = sqlx::query("DELETE FROM app_devices WHERE app = ? AND user_id = ?").bind(app).bind(&uid).execute(&state.db).await;
        runtime::tell(state, app, json!({ "op": "person_removed", "person": uid, "delete_after": super::iso(after) })).await;
    }
}

/// The app is going: its spaces go too (they exist only while it's installed). The app hears
/// `place_closed` for each one it knew.
pub async fn remove_app_spaces(state: &Shared, app: &str) {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as("SELECT id, guild_id FROM channels WHERE kind = 'app' AND app_id = ?").bind(app).fetch_all(&state.db).await.unwrap_or_default();
    for (cid, gid) in rows {
        let _ = sqlx::query("DELETE FROM app_bookmarks WHERE kind = 'space' AND target = ?").bind(&cid).execute(&state.db).await;
        let _ = sqlx::query("DELETE FROM channels WHERE id = ?").bind(&cid).execute(&state.db).await;
        if let Some(g) = gid {
            state.emit_guild(&g, "CHANNEL_DELETE", &json!({ "id": cid, "guild_id": g })).await;
        }
    }
    let _g = RECONCILING.lock().await;
    reconcile_app(state, app).await;
}

/// Servers where this person can add app spaces (Manage spaces).
pub async fn spaces_mine(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let gids: Vec<(String, String)> = sqlx::query_as("SELECT g.id, g.name FROM guilds g JOIN members m ON m.guild_id = g.id WHERE m.user_id = ? ORDER BY g.name").bind(&auth.id).fetch_all(&state.db).await?;
    let mut servers = vec![];
    for (g, name) in gids {
        if crate::perms::guild_perms(&state.db, &g, &auth.id).await.map(|p| p & crate::perms::MANAGE_CHANNELS != 0).unwrap_or(false) {
            servers.push(json!({ "id": g, "name": name }));
        }
    }
    let spaces: Vec<(String, String, String, Option<String>)> =
        sqlx::query_as("SELECT c.id, c.name, c.guild_id, c.app_id FROM channels c JOIN members m ON m.guild_id = c.guild_id WHERE c.kind = 'app' AND m.user_id = ?").bind(&auth.id).fetch_all(&state.db).await?;
    let spaces: Vec<Value> = spaces.into_iter().map(|(id, name, g, app)| json!({ "id": id, "name": name, "guild_id": g, "app": app })).collect();
    Ok(Json(json!({ "servers": servers, "spaces": spaces })))
}
