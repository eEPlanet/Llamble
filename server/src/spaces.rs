//! Space types: store add-ons that show a server in their own way (Llamble Town Square is the
//! first). Proposal "Installable spaces" (llamble/2026-12-03) and the Town Square handback.
//!
//! A space type is a store-signed package like a game's (`llamble-game.json` with
//! `"type": "space"` and a `space` block), kept with the game packages but never listed, hosted
//! or launched as a game. What's here is the plumbing:
//!   - on this Llamble: added from the store (or a file), updated and removed like a game, by
//!     the people who manage games and apps;
//!   - on a server: someone who runs the server asks to add it, and the people who approve
//!     lends approve every install (asking is approving, when they ask themselves). A paid
//!     space type uses one server seat per server, from the seats members lent here;
//!   - in a server: "Add a Space" offers the space types installed on it, and opening that
//!     space runs the space type's web build in the space view.
//! Taking a space type off a server (or off this Llamble) never deletes anything in the
//! server: its space stays and says what it needs. What a space type shows live (the town's
//! spaces, people, voice areas) is in town.rs.

use crate::error::ApiResult;
use crate::error::{now_ms, AppError};
use crate::games;
use crate::models::load_channel;
use crate::perms;
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS space_installs (
    package TEXT NOT NULL,
    guild_id TEXT NOT NULL,
    state TEXT NOT NULL,           -- pending | approved | declined
    requested_by TEXT NOT NULL,
    requested_at INTEGER NOT NULL,
    decided_by TEXT,
    decided_at INTEGER,
    PRIMARY KEY (package, guild_id)
);
"#,
    )
    .execute(&state.db)
    .await;
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/space-types", get(list))
        .route("/api/space-types/store", get(store_list))
        .route("/api/space-types/requests", get(requests))
        .route("/api/space-types/{id}/servers/{gid}", post(ask).delete(take_off))
        .route("/api/space-types/{id}/servers/{gid}/decide", post(decide))
        .route("/api/space-types/{id}", delete(uninstall))
        .route("/api/channels/{cid}/space-type", get(open))
}

/// Is this (signed) manifest a space type's.
pub fn is_space(m: &Value) -> bool {
    m["type"].as_str() == Some("space") && m["space"].is_object()
}

/// The space types on this Llamble: (package, version, manifest).
pub async fn installed(state: &Shared) -> Vec<(String, String, Value)> {
    let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT id, version, manifest FROM game_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await.unwrap_or_default();
    rows.into_iter().filter_map(|(id, v, m)| serde_json::from_str::<Value>(&m).ok().filter(is_space).map(|m| (id, v, m))).collect()
}

async fn one(state: &Shared, id: &str) -> Option<(String, Value)> {
    games::active(state, id).await.filter(|(_, m)| is_space(m))
}

async fn install_state(state: &Shared, id: &str, gid: &str) -> Option<String> {
    sqlx::query_scalar("SELECT state FROM space_installs WHERE package = ? AND guild_id = ?").bind(id).bind(gid).fetch_optional(&state.db).await.ok().flatten()
}

/// Server seats: a free space type needs none; a paid one has the seats members lent here.
async fn seats(state: &Shared, id: &str, m: &Value) -> (Option<i64>, i64) {
    let used: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM space_installs WHERE package = ? AND state = 'approved'").bind(id).fetch_one(&state.db).await.unwrap_or(0);
    if games::is_free(m) {
        return (None, used);
    }
    let pool = games::licenses::addon_pool(state, id).await;
    (if pool >= games::licenses::UNLIMITED_SEATS { None } else { Some(pool) }, used)
}

fn brief(id: &str, version: &str, m: &Value) -> Value {
    let sp = &m["space"];
    json!({
        "id": id, "version": version, "name": m["name"], "publisher": m["publisher"],
        "kind": sp["kind"], "space_name": sp["name"], "blurb": sp["blurb"], "protocol": sp["protocol"],
        "one_per_server": sp["one_per_server"].as_bool().unwrap_or(false),
        "admin_only_install": sp["admin_only_install"].as_bool().unwrap_or(false),
        "free": games::is_free(m), "web": m["client"]["web"].is_string(),
    })
}

/// The (signed) manifest of the space type a space is of, while it's added to that server.
pub async fn manifest_of(state: &Shared, cid: &str) -> Option<Value> {
    let (id, gid): (Option<String>, Option<String>) = sqlx::query_as("SELECT app_id, guild_id FROM channels WHERE id = ? AND kind = 'space_type'").bind(cid).fetch_optional(&state.db).await.ok().flatten()?;
    let (id, gid) = (id?, gid?);
    if install_state(state, &id, &gid).await.as_deref() != Some("approved") {
        return None;
    }
    one(state, &id).await.map(|(_, m)| m)
}

/// Who may ask for (or take off) a space type on a server: the people who run it. A space
/// type that says `admin_only_install` needs the server's managers, not only its space managers.
async fn runs_server(state: &Shared, auth: &AuthUser, gid: &str, m: &Value) -> ApiResult<()> {
    let need = if m["space"]["admin_only_install"].as_bool().unwrap_or(false) { perms::MANAGE_GUILD } else { perms::MANAGE_CHANNELS };
    perms::require_guild(&state.db, gid, &auth.id, need).await.map(|_| ())
}

async fn changed(state: &Shared) {
    let online = state.hub.online_users();
    state.hub.send_users(&online, "SPACE_TYPES_UPDATE", &json!({}));
}

#[derive(Deserialize, Default)]
pub struct ListQ {
    #[serde(default)]
    pub guild: Option<String>,
}

/// The space types on this Llamble; with `?guild=`, where each stands on that server.
pub async fn list(State(state): State<Shared>, auth: AuthUser, Query(q): Query<ListQ>) -> ApiResult<Json<Value>> {
    if let Some(g) = &q.guild {
        perms::require_guild(&state.db, g, &auth.id, perms::VIEW).await?;
    }
    let mut out = vec![];
    for (id, version, m) in installed(&state).await {
        let mut v = brief(&id, &version, &m);
        let (pool, used) = seats(&state, &id, &m).await;
        v["seats"] = json!({ "lent": pool, "used": used });
        if let Some(g) = &q.guild {
            v["server"] = json!({
                "state": install_state(&state, &id, g).await,
                "can_ask": runs_server(&state, &auth, g, &m).await.is_ok(),
                "spaces": sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM channels WHERE guild_id = ? AND kind = 'space_type' AND app_id = ?").bind(g).bind(&id).fetch_one(&state.db).await.unwrap_or(0),
            });
        }
        out.push(v);
    }
    Ok(Json(json!({ "types": out, "manager": games::manager(&state, &auth), "approver": games::approver(&state, &auth) })))
}

/// The store's space types, for the people who add things to this Llamble.
pub async fn store_list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !games::enabled(&state) {
        return Err(AppError::bad("Games and add-ons are turned off on this Llamble"));
    }
    let cat: Value = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build().unwrap_or_default()
        .get(format!("{}/api/catalog", games::store::store_url())).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?
        .json().await.map_err(|_| AppError::bad("The store's answer wasn't readable"))?;
    let here: Vec<String> = installed(&state).await.into_iter().map(|(id, _, _)| id).collect();
    let items: Vec<Value> = cat["items"].as_array().cloned().unwrap_or_default().into_iter().filter(|i| i["kind"] == "space")
        .map(|mut i| {
            i["installed"] = json!(i["package"].as_str().is_some_and(|p| here.iter().any(|x| x == p)));
            i
        })
        .collect();
    Ok(Json(json!({ "items": items, "manager": games::manager(&state, &auth), "store_url": games::store::store_url() })))
}

/// Ask to add a space type to a server. The people who approve lends here approve every
/// install; when one of them asks, that's the approval.
pub async fn ask(State(state): State<Shared>, auth: AuthUser, Path((id, gid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let (_, m) = one(&state, &id).await.ok_or_else(|| AppError::bad("That space type isn't on this Llamble"))?;
    runs_server(&state, &auth, &gid, &m).await?;
    match install_state(&state, &id, &gid).await.as_deref() {
        Some("approved") => return Ok(Json(json!({ "state": "approved" }))),
        Some("pending") if !games::approver(&state, &auth) => return Ok(Json(json!({ "state": "pending" }))),
        _ => {}
    }
    let now = now_ms();
    sqlx::query("INSERT OR REPLACE INTO space_installs (package, guild_id, state, requested_by, requested_at) VALUES (?, ?, 'pending', ?, ?)").bind(&id).bind(&gid).bind(&auth.id).bind(now).execute(&state.db).await?;
    let st = if games::approver(&state, &auth) { approve(&state, &auth.id, &id, &gid, &m).await? } else { "pending" };
    changed(&state).await;
    Ok(Json(json!({ "state": st })))
}

async fn approve(state: &Shared, by: &str, id: &str, gid: &str, m: &Value) -> ApiResult<&'static str> {
    let (pool, used) = seats(state, id, m).await;
    if pool.is_some_and(|p| used >= p) {
        return Err(AppError::forbidden_msg("No server seats left for this space type here. Someone who owns it can lend more seats."));
    }
    sqlx::query("UPDATE space_installs SET state = 'approved', decided_by = ?, decided_at = ? WHERE package = ? AND guild_id = ?").bind(by).bind(now_ms()).bind(id).bind(gid).execute(&state.db).await?;
    Ok("approved")
}

#[derive(Deserialize)]
pub struct DecideReq {
    pub approve: bool,
}

pub async fn decide(State(state): State<Shared>, auth: AuthUser, Path((id, gid)): Path<(String, String)>, Json(r): Json<DecideReq>) -> ApiResult<Json<Value>> {
    if !games::approver(&state, &auth) {
        return Err(AppError::forbidden());
    }
    if install_state(&state, &id, &gid).await.as_deref() != Some("pending") {
        return Err(AppError::bad("That request isn't waiting anymore"));
    }
    let st = if r.approve {
        let (_, m) = one(&state, &id).await.ok_or_else(|| AppError::bad("That space type isn't on this Llamble"))?;
        approve(&state, &auth.id, &id, &gid, &m).await?
    } else {
        sqlx::query("UPDATE space_installs SET state = 'declined', decided_by = ?, decided_at = ? WHERE package = ? AND guild_id = ?").bind(&auth.id).bind(now_ms()).bind(&id).bind(&gid).execute(&state.db).await?;
        "declined"
    };
    changed(&state).await;
    Ok(Json(json!({ "state": st })))
}

/// The requests waiting, for the people who approve them.
pub async fn requests(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !games::approver(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let rows: Vec<(String, String, String, i64, String, String)> = sqlx::query_as(
        "SELECT i.package, i.guild_id, i.requested_by, i.requested_at, g.name, COALESCE(u.display_name, u.username, '') FROM space_installs i JOIN guilds g ON g.id = i.guild_id LEFT JOIN users u ON u.id = i.requested_by WHERE i.state = 'pending' ORDER BY i.requested_at",
    )
    .fetch_all(&state.db)
    .await?;
    let mut out = vec![];
    for (package, guild_id, by, at, guild, by_name) in rows {
        let Some((_, m)) = one(&state, &package).await else { continue };
        let (pool, used) = seats(&state, &package, &m).await;
        out.push(json!({ "package": package, "name": m["name"], "guild_id": guild_id, "guild": guild, "by": by, "by_name": by_name, "at": at, "seats": { "lent": pool, "used": used } }));
    }
    Ok(Json(json!({ "requests": out })))
}

/// Take a space type off a server (the people who run it, or the people who approve here).
/// Its seat goes back. Nothing in the server is deleted: a space of that type stays and says
/// what it needs.
pub async fn take_off(State(state): State<Shared>, auth: AuthUser, Path((id, gid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    if !games::approver(&state, &auth) {
        match one(&state, &id).await {
            Some((_, m)) => runs_server(&state, &auth, &gid, &m).await?,
            None => perms::require_guild(&state.db, &gid, &auth.id, perms::MANAGE_GUILD).await.map(|_| ())?,
        }
    }
    sqlx::query("DELETE FROM space_installs WHERE package = ? AND guild_id = ?").bind(&id).bind(&gid).execute(&state.db).await?;
    changed(&state).await;
    Ok(Json(json!({ "ok": true })))
}

/// Take a space type off this Llamble (the people who manage games and apps): its files and
/// every server's install of it. Spaces of that type stay in their servers.
pub async fn uninstall(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !games::manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    if one(&state, &id).await.is_none() {
        return Err(AppError::not_found());
    }
    games::remove_package(&state, &id).await?;
    sqlx::query("DELETE FROM space_installs WHERE package = ?").bind(&id).execute(&state.db).await?;
    changed(&state).await;
    Ok(Json(json!({ "ok": true })))
}

/// "Add a Space" with a space type: it must be installed on that server, and a space type
/// that's one per server can't be added twice.
pub async fn check_new_space(state: &Shared, gid: &str, id: &str) -> ApiResult<()> {
    let (_, m) = one(state, id).await.ok_or_else(|| AppError::bad("That space type isn't on this Llamble"))?;
    if install_state(state, id, gid).await.as_deref() != Some("approved") {
        return Err(AppError::forbidden_msg("This space type isn't added to this server yet. Ask for it in Server Settings."));
    }
    if m["space"]["one_per_server"].as_bool().unwrap_or(false) {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM channels WHERE guild_id = ? AND kind = 'space_type' AND app_id = ?").bind(gid).bind(id).fetch_one(&state.db).await?;
        if n > 0 {
            return Err(AppError::bad("This server already has one of these"));
        }
    }
    Ok(())
}

/// Opening a space of a space type: where its web build loads from, or what's missing.
pub async fn open(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await.map_err(|_| AppError::not_found())?;
    perms::require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    let (Some(gid), "space_type") = (ch.guild_id.clone(), ch.kind.as_str()) else { return Err(AppError::not_found()) };
    let id: String = sqlx::query_scalar::<_, Option<String>>("SELECT app_id FROM channels WHERE id = ?").bind(&cid).fetch_one(&state.db).await?.unwrap_or_default();
    let Some((version, m)) = one(&state, &id).await else {
        return Ok(Json(json!({ "ok": false, "missing": "llamble", "package": id })));
    };
    let mut v = brief(&id, &version, &m);
    if install_state(&state, &id, &gid).await.as_deref() != Some("approved") {
        v["ok"] = json!(false);
        v["missing"] = json!("server");
        v["can_ask"] = json!(runs_server(&state, &auth, &gid, &m).await.is_ok());
        return Ok(Json(v));
    }
    let Some(entry) = m["client"]["web"].as_str() else {
        v["ok"] = json!(false);
        v["missing"] = json!("web");
        return Ok(Json(v));
    };
    let token = games::play_token(&state, &auth.id, &id, &version, "web");
    v["ok"] = json!(true);
    v["url"] = json!(format!("/games/play/{token}/{entry}"));
    v["guild"] = json!(gid);
    v["space"] = json!(cid);
    // what it shows live (town.rs): its buildings and this space's switches
    v["buildings"] = m["space"]["buildings"].clone();
    v["settings"] = crate::town::settings(&state, &cid, &m).await;
    v["capacity"] = m["space"]["capacity"].clone();
    v["can_manage"] = json!(perms::require_guild(&state.db, &gid, &auth.id, perms::MANAGE_CHANNELS).await.is_ok());
    Ok(Json(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_space_manifest_is_a_space_type() {
        assert!(is_space(&json!({ "type": "space", "space": { "kind": "town_square" } })));
        assert!(!is_space(&json!({ "type": "space" })));
        assert!(!is_space(&json!({ "type": "addon", "space": {} })));
        assert!(!is_space(&json!({ "games": [{ "id": "a" }] })));
    }
}
