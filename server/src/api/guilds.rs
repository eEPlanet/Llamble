use crate::error::{invite_code, now_ms, new_id, ApiResult, AppError};
use crate::models::*;
use crate::perms::{self, require_guild};
use crate::stafflog::{turned, Line};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

pub async fn guild_payload(state: &Shared, guild_id: &str) -> ApiResult<Value> {
    guild_payload_inner(state, guild_id, None).await
}

/// The server as one person sees it: private spaces they aren't in are left out.
pub async fn guild_payload_for(state: &Shared, guild_id: &str, viewer: &str) -> ApiResult<Value> {
    guild_payload_inner(state, guild_id, Some(viewer)).await
}

async fn guild_payload_inner(state: &Shared, guild_id: &str, viewer: Option<&str>) -> ApiResult<Value> {
    let guild = sqlx::query_as::<_, Guild>(&format!("SELECT {GUILD_COLS} FROM guilds WHERE id = ?"))
        .bind(guild_id)
        .fetch_one(&state.db)
        .await?;
    let channels = sqlx::query_as::<_, Channel>(&format!(
        "SELECT {CHANNEL_COLS} FROM channels c WHERE c.guild_id = ? ORDER BY c.position, c.created_at"
    ))
    .bind(guild_id)
    .fetch_all(&state.db)
    .await?;
    let mut channels = channels;
    if let Some(u) = viewer {
        let mut keep = vec![];
        for c in channels {
            if crate::features::kind_off(&c.kind).is_some() {
                continue;
            }
            if (c.access != "private" && !crate::restrict::is(u)) || perms::sees_space(&state.db, &c, u).await {
                keep.push(c);
            }
        }
        channels = keep;
    }
    let roles = load_roles(&state.db, guild_id).await?;
    let members = load_members(&state.db, guild_id).await?;
    Ok(json!({ "guild": guild, "channels": channels, "roles": roles, "members": members }))
}

pub async fn add_member(state: &Shared, guild_id: &str, user_id: &str) -> ApiResult<()> {
    let owner: Option<String> = sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?").bind(guild_id).fetch_optional(&state.db).await?;
    if owner.map(|o| crate::demo::apart(state, &o, user_id)).unwrap_or(false) {
        return Err(AppError::forbidden());
    }
    let banned: Option<i64> = sqlx::query_scalar("SELECT 1 FROM bans WHERE guild_id = ? AND user_id = ?")
        .bind(guild_id)
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?;
    if banned.is_some() {
        return Err(AppError::forbidden());
    }
    crate::restrict::may_enter(state, guild_id, user_id).await?;
    let r = sqlx::query("INSERT OR IGNORE INTO members (guild_id, user_id, joined_at) VALUES (?,?,?)")
        .bind(guild_id)
        .bind(user_id)
        .bind(now_ms())
        .execute(&state.db)
        .await?;
    if r.rows_affected() > 0 {
        crate::api::invite_cards::joined_guild(state, guild_id, user_id).await;
        let m = load_member(&state.db, guild_id, user_id).await?;
        state.emit_guild(guild_id, "GUILD_MEMBER_ADD", &m).await;
        let payload = guild_payload_for(state, guild_id, user_id).await?;
        state.hub.send_user(user_id, "GUILD_CREATE", &payload);
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct CreateGuild {
    pub name: String,
    /// the spaces it starts with ("Start with" when making a server), in order; left out: a chat
    /// and a voice room. An empty list makes a server with no spaces yet.
    #[serde(default)]
    pub spaces: Option<Vec<StartSpace>>,
}

#[derive(Deserialize)]
pub struct StartSpace {
    pub kind: String,
    pub name: String,
    /// the app (kind "app") or the game's package (kind "game")
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub game: Option<String>,
}
const MAX_START_SPACES: usize = 30;

pub async fn create_guild(State(state): State<Shared>, auth: AuthUser, Json(req): Json<CreateGuild>) -> ApiResult<Json<Value>> {
    if state.s().guild_create != "all" && !auth.is_admin {
        return Err(AppError::forbidden());
    }
    let name: String = req.name.trim().chars().take(100).collect();
    if name.is_empty() {
        return Err(AppError::bad("name required"));
    }
    crate::restrict::links_ok(&auth.id, &[&name])?;
    for s in req.spaces.iter().flatten() {
        crate::restrict::links_ok(&auth.id, &[&s.name])?;
    }
    // every space is checked before anything is made, so a refusal never leaves half a server
    let start = req.spaces.unwrap_or_else(|| {
        [("text", "general"), ("voice", "General")].into_iter().filter(|(k, _)| crate::features::kind_off(k).is_none()).map(|(k, n)| StartSpace { kind: k.into(), name: n.into(), app_id: None, game: None }).collect()
    });
    if start.len() > MAX_START_SPACES {
        return Err(AppError::bad("That's too many spaces to start with. Add the rest once the server is made."));
    }
    let mut spaces = vec![];
    let mut apps: Vec<&str> = vec![];
    for s in &start {
        if !["text", "voice", "watch", "forum", "stage", "app", "game"].contains(&s.kind.as_str()) {
            return Err(AppError::bad("A server can start with text, voice, watch, forum, stage, app or game spaces"));
        }
        let cname = clean_channel_name(&s.kind, &s.name);
        if cname.is_empty() {
            return Err(AppError::bad("every space needs a name"));
        }
        if s.kind == "app" {
            // each one may use a server seat, and seats are counted one at a time
            let app = s.app_id.as_deref().unwrap_or_default();
            if apps.contains(&app) {
                return Err(AppError::bad("Start with one space for each app. Add more once the server is made."));
            }
            apps.push(app);
        }
        let (app_id, game) = check_space_kind(&state, &s.kind, s.app_id.as_deref(), s.game.as_deref()).await?;
        spaces.push((s.kind.as_str(), cname, app_id, game));
    }
    let id = new_id();
    let now = now_ms();
    let mut tx = state.db.begin().await?;
    // AI pictures aren't auto-added to Highlights unless the server's admins turn it on
    sqlx::query("INSERT INTO guilds (id, name, owner_id, created_at, highlights_auto_pictures) VALUES (?,?,?,?,0)")
        .bind(&id).bind(&name).bind(&auth.id).bind(now).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO roles (id, guild_id, name, permissions, position) VALUES (?,?,?,?,0)")
        .bind(&id).bind(&id).bind("@everyone").bind(perms::DEFAULT_EVERYONE).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO members (guild_id, user_id, joined_at) VALUES (?,?,?)")
        .bind(&id).bind(&auth.id).bind(now).execute(&mut *tx).await?;
    // no groups to start: spaces sort under their type (Chat, Voice & Video) by themselves
    for (pos, (kind, cname, app_id, game)) in spaces.into_iter().enumerate() {
        sqlx::query("INSERT INTO channels (id, guild_id, kind, name, position, created_at, app_id, game) VALUES (?,?,?,?,?,?,?,?)")
            .bind(new_id()).bind(&id).bind(kind).bind(cname).bind(pos as i64).bind(now).bind(app_id).bind(game)
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    crate::restrict::own_server(&state, &auth.id, &id).await?;
    add_preset_roles(&state, &id).await?;
    let payload = guild_payload(&state, &id).await?;
    state.hub.send_user(&auth.id, "GUILD_CREATE", &payload);
    Ok(Json(payload))
}

/// The standard ladder below the server's Owner. Supervisor is meant to be tuned: tick the
/// admin powers you want them to have. Guest can read and listen but not post or talk.
pub const GUEST_DENY: i64 = perms::SEND | perms::ATTACH | perms::EMBED_LINKS | perms::REACT | perms::SPEAK | perms::VIDEO | perms::CREATE_INVITE | perms::MENTION_EVERYONE;

pub async fn add_preset_roles(state: &Shared, gid: &str) -> ApiResult<Vec<String>> {
    let presets: [(&str, i64, i64, i64, bool, i64); 4] = [
        ("Admin", perms::ADMINISTRATOR, 0, 0xe74c3c, true, 40),
        ("Supervisor", perms::MANAGE_MESSAGES | perms::KICK | perms::BAN | perms::MANAGE_CHANNELS | perms::CREATE_INVITE | perms::MENTION_EVERYONE, 0, 0xe67e22, true, 30),
        ("Moderator", perms::MANAGE_MESSAGES | perms::KICK, 0, 0x3498db, true, 20),
        ("Guest", 0, GUEST_DENY, 0x95a5a6, false, 10),
    ];
    let existing: Vec<String> = sqlx::query_scalar("SELECT name FROM roles WHERE guild_id = ?").bind(gid).fetch_all(&state.db).await?;
    let mut added = vec![];
    for (name, p, deny, color, hoist, pos) in presets {
        if existing.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            continue;
        }
        let rid = new_id();
        sqlx::query("INSERT INTO roles (id, guild_id, name, color, permissions, position, hoist, deny) VALUES (?,?,?,?,?,?,?,?)")
            .bind(&rid)
            .bind(gid)
            .bind(name)
            .bind(color)
            .bind(p)
            .bind(pos)
            .bind(hoist)
            .bind(deny)
            .execute(&state.db)
            .await?;
        if let Ok(role) = sqlx::query_as::<_, Role>("SELECT id, guild_id, name, color, permissions, position, hoist, deny FROM roles WHERE id = ?").bind(&rid).fetch_one(&state.db).await {
            state.emit_guild(gid, "ROLE_UPDATE", &role).await;
        }
        added.push(name.to_string());
    }
    Ok(added)
}

pub async fn add_presets(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>) -> ApiResult<Json<Value>> {
    require_guild(&state.db, &gid, &auth.id, perms::MANAGE_ROLES).await?;
    let added = add_preset_roles(&state, &gid).await?;
    if !added.is_empty() {
        Line::by(&auth.id, "roles", "Added the standard roles").note(added.join(", ")).guild(&gid).save(&state).await;
    }
    Ok(Json(json!({ "added": added })))
}

/// Used by parents (and kicks/bans) to take someone out of a server.
pub async fn remove_member(state: &Shared, gid: &str, uid: &str) -> ApiResult<()> {
    let owner: Option<String> = sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?").bind(gid).fetch_optional(&state.db).await?;
    if owner.as_deref() == Some(uid) {
        return Err(AppError::bad("they own that server; it has to be deleted or handed to someone else"));
    }
    remove_member_inner(state, gid, uid).await
}

#[derive(Deserialize)]
pub struct UpdateGuild {
    pub name: Option<String>,
    /// null removes the icon
    #[serde(default, deserialize_with = "double_option")]
    pub icon_file_id: Option<Option<String>>,
    pub highlights_auto_pictures: Option<bool>,
    pub highlights_auto_recordings: Option<bool>,
    /// open | preview | request | invite
    pub join_mode: Option<String>,
    pub description: Option<String>,
}

pub async fn update_guild(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Json(req): Json<UpdateGuild>) -> ApiResult<Json<Guild>> {
    require_guild(&state.db, &gid, &auth.id, perms::MANAGE_GUILD).await?;
    let words: Vec<&str> = req.name.iter().chain(&req.description).map(|s| s.as_str()).collect();
    crate::restrict::links_ok(&auth.id, &words)?;
    let load = || sqlx::query_as::<_, Guild>(&GUILD_SQL).bind(&gid).fetch_one(&state.db);
    let was = load().await?;
    if let Some(n) = req.name {
        let n: String = n.trim().chars().take(100).collect();
        if !n.is_empty() {
            sqlx::query("UPDATE guilds SET name = ? WHERE id = ?").bind(n).bind(&gid).execute(&state.db).await?;
        }
    }
    if let Some(icon) = req.icon_file_id {
        sqlx::query("UPDATE guilds SET icon_file_id = ? WHERE id = ?").bind(icon).bind(&gid).execute(&state.db).await?;
    }
    if let Some(v) = req.highlights_auto_pictures {
        sqlx::query("UPDATE guilds SET highlights_auto_pictures = ? WHERE id = ?").bind(v).bind(&gid).execute(&state.db).await?;
    }
    if let Some(v) = req.highlights_auto_recordings {
        sqlx::query("UPDATE guilds SET highlights_auto_recordings = ? WHERE id = ?").bind(v).bind(&gid).execute(&state.db).await?;
    }
    if let Some(m) = req.join_mode {
        if !crate::api::discover::MODES.contains(&m.as_str()) {
            return Err(AppError::bad("join_mode must be open, preview, request or invite"));
        }
        sqlx::query("UPDATE guilds SET join_mode = ?, listed_at = CASE WHEN ? <> 'invite' AND listed_at IS NULL THEN ? ELSE listed_at END WHERE id = ?")
            .bind(&m).bind(&m).bind(now_ms()).bind(&gid).execute(&state.db).await?;
    }
    if let Some(d) = req.description {
        sqlx::query("UPDATE guilds SET description = ? WHERE id = ?").bind(d.trim().chars().take(200).collect::<String>()).bind(&gid).execute(&state.db).await?;
    }
    let g = load().await?;
    state.emit_guild(&gid, "GUILD_UPDATE", &g).await;
    log_guild_changes(&state, &auth.id, &json!(was), &json!(g)).await;
    Ok(Json(g))
}

static GUILD_SQL: once_cell::sync::Lazy<String> = once_cell::sync::Lazy::new(|| format!("SELECT {GUILD_COLS} FROM guilds WHERE id = ?"));

/// One staff log line for each thing about a server that changed.
async fn log_guild_changes(state: &Shared, by: &str, was: &Value, g: &Value) {
    let gid = g["id"].as_str().unwrap_or_default();
    let differs = |k: &str| was[k] != g[k];
    let mut lines = vec![];
    if differs("name") {
        lines.push(Line::by(by, "settings", "Renamed the server").note(format!("{}, was {}", g["name"].as_str().unwrap_or_default(), was["name"].as_str().unwrap_or_default())));
    }
    if differs("icon_file_id") {
        lines.push(Line::by(by, "settings", if g["icon_file_id"].is_null() { "Removed the server's picture" } else { "Changed the server's picture" }));
    }
    if differs("description") {
        lines.push(Line::by(by, "settings", "Changed the server's description"));
    }
    if differs("join_mode") {
        let how = |v: &Value| match v.as_str().unwrap_or_default() {
            "open" => "anyone can join",
            "preview" => "anyone can look first, then join",
            "request" => "people ask to join",
            _ => "invite only",
        };
        lines.push(Line::by(by, "settings", "Changed how people join").note(format!("{}, was: {}", how(&g["join_mode"]), how(&was["join_mode"]))));
    }
    for (k, what) in [("highlights_auto_pictures", "pictures going to Highlights by themselves"), ("highlights_auto_recordings", "recordings going to Highlights by themselves")] {
        if differs(k) {
            lines.push(Line::by(by, "settings", turned(g[k].as_bool().unwrap_or(false), what)));
        }
    }
    for l in lines {
        l.guild(gid).save(state).await;
    }
}

/// Why, for the staff log (sent with a kick or a deletion, which carry no body).
#[derive(Deserialize)]
pub struct WhyQ {
    pub reason: Option<String>,
}

pub async fn delete_guild(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Query(why): Query<WhyQ>) -> ApiResult<Json<Value>> {
    let owner: String = sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?").bind(&gid).fetch_one(&state.db).await?;
    if owner != auth.id && !auth.is_admin {
        return Err(AppError::forbidden());
    }
    let members = crate::state::guild_member_ids(&state.db, &gid).await;
    let name: String = sqlx::query_scalar("SELECT name FROM guilds WHERE id = ?").bind(&gid).fetch_one(&state.db).await?;
    let people: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM members m JOIN users u ON u.id = m.user_id WHERE m.guild_id = ? AND u.is_bot = 0").bind(&gid).fetch_one(&state.db).await?;
    // for the staff log: what it was, looked up before it goes
    let line = Line::by(&auth.id, "accounts", format!("Deleted the server “{name}”")).note(format!("It had {people} member{}", if people == 1 { "" } else { "s" })).reason(why.reason.as_deref()).guild(&gid);
    sqlx::query("DELETE FROM guilds WHERE id = ?").bind(&gid).execute(&state.db).await?;
    state.hub.send_users(&members, "GUILD_DELETE", &json!({ "id": gid }));
    line.guild_named(&name).save(&state).await;
    Ok(Json(json!({ "ok": true })))
}

// ---------- channels ----------

#[derive(Deserialize)]
pub struct CreateChannel {
    pub name: String,
    pub kind: String,
    pub parent_id: Option<String>,
    pub topic: Option<String>,
    /// put it in a new category with this name (made first)
    #[serde(default)]
    pub new_category: Option<String>,
    /// app spaces (kind "app"): the app
    #[serde(default)]
    pub app_id: Option<String>,
    /// game spaces (kind "game"): the game inside the package in `app_id`
    #[serde(default)]
    pub game: Option<String>,
    /// member access: "public" (everyone in the server, the default) or "private"
    #[serde(default)]
    pub access: Option<String>,
    /// a private space's chosen people
    #[serde(default)]
    pub members: Vec<String>,
    /// a private space's chosen roles
    #[serde(default)]
    pub roles: Vec<String>,
}

/// A private space's chosen people and roles (people in the server, roles of the server).
pub async fn set_space_access(state: &Shared, gid: &str, cid: &str, access: &str, members: &[String], roles: &[String]) -> ApiResult<()> {
    if access != "public" && access != "private" {
        return Err(AppError::bad("A space is public (everyone in the server) or private (chosen people or roles)"));
    }
    sqlx::query("UPDATE channels SET access = ? WHERE id = ?").bind(access).bind(cid).execute(&state.db).await?;
    sqlx::query("DELETE FROM space_access WHERE channel_id = ?").bind(cid).execute(&state.db).await?;
    if access == "private" {
        for u in members.iter().take(500) {
            let ok: Option<i64> = sqlx::query_scalar("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?").bind(gid).bind(u).fetch_optional(&state.db).await?;
            if ok.is_some() {
                sqlx::query("INSERT OR IGNORE INTO space_access (channel_id, kind, target) VALUES (?, 'user', ?)").bind(cid).bind(u).execute(&state.db).await?;
            }
        }
        for r in roles.iter().take(100) {
            let ok: Option<i64> = sqlx::query_scalar("SELECT 1 FROM roles WHERE guild_id = ? AND id = ?").bind(gid).bind(r).fetch_optional(&state.db).await?;
            if ok.is_some() {
                sqlx::query("INSERT OR IGNORE INTO space_access (channel_id, kind, target) VALUES (?, 'role', ?)").bind(cid).bind(r).execute(&state.db).await?;
            }
        }
    }
    Ok(())
}

/// Who may come into a space: `{access, members, roles}`.
pub async fn space_access_json(state: &Shared, cid: &str) -> ApiResult<Value> {
    let access: String = sqlx::query_scalar("SELECT access FROM channels WHERE id = ?").bind(cid).fetch_one(&state.db).await?;
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT kind, target FROM space_access WHERE channel_id = ?").bind(cid).fetch_all(&state.db).await?;
    let members: Vec<&String> = rows.iter().filter(|r| r.0 == "user").map(|r| &r.1).collect();
    let roles: Vec<&String> = rows.iter().filter(|r| r.0 == "role").map(|r| &r.1).collect();
    Ok(json!({ "access": access, "members": members, "roles": roles }))
}

#[derive(Deserialize)]
pub struct SpaceAccessReq {
    pub access: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub roles: Vec<String>,
}

/// GET /api/channels/{id}/access: who may come into a space (whoever manages spaces, or is in it).
pub async fn get_space_access(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    if ch.guild_id.is_none() || !perms::sees_space(&state.db, &ch, &auth.id).await {
        return Err(AppError::not_found());
    }
    Ok(Json(space_access_json(&state, &cid).await?))
}

/// PUT /api/channels/{id}/access: change a space's member access (whoever manages spaces).
/// The staff lock is separate.
pub async fn put_space_access(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(req): Json<SpaceAccessReq>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    let gid = ch.guild_id.clone().ok_or_else(AppError::forbidden)?;
    require_guild(&state.db, &gid, &auth.id, perms::MANAGE_CHANNELS).await?;
    if ch.kind == "category" {
        return Err(AppError::bad("Groups don't have access of their own"));
    }
    set_space_access(&state, &gid, &cid, &req.access, &req.members, &req.roles).await?;
    let ch = load_channel(&state.db, &cid).await?;
    // people who can see it now hear about it; people who can't hear it's gone
    state.emit_space(&ch, "CHANNEL_CREATE", &ch).await;
    let how = if ch.access == "private" { "chosen people and roles" } else { "everyone in the server" };
    Line::by(&auth.id, "spaces", "Changed who can come into {space}").note(how).space(&ch).save(&state).await;
    Ok(Json(space_access_json(&state, &cid).await?))
}

/// Make a category at the bottom of the list (for "New category…" when adding or moving a space).
async fn make_category(state: &Shared, gid: &str, name: &str) -> ApiResult<String> {
    let name = clean_channel_name("category", name);
    if name.is_empty() {
        return Err(AppError::bad("name the new category"));
    }
    let pos: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(position)+1, 0) FROM channels WHERE guild_id = ? AND kind = 'category'").bind(gid).fetch_one(&state.db).await?;
    let id = new_id();
    sqlx::query("INSERT INTO channels (id, guild_id, kind, name, topic, parent_id, position, created_at) VALUES (?,?, 'category', ?, '', NULL, ?, ?)")
        .bind(&id).bind(gid).bind(&name).bind(pos).bind(now_ms())
        .execute(&state.db).await?;
    let ch = load_channel(&state.db, &id).await?;
    state.emit_space(&ch, "CHANNEL_CREATE", &ch).await;
    Ok(id)
}

pub fn clean_channel_name(kind: &str, name: &str) -> String {
    let n: String = name.trim().chars().take(100).collect();
    if kind == "text" {
        n.to_lowercase().split_whitespace().collect::<Vec<_>>().join("-")
    } else {
        n
    }
}

/// Can a new space of this kind be made on this Llamble: the app or game it's of (installed
/// here, with a seat left), and whether that kind is turned on. Gives back what the space
/// keeps: (app_id, game).
async fn check_space_kind(state: &Shared, kind: &str, app_id: Option<&str>, game: Option<&str>) -> ApiResult<(Option<String>, Option<String>)> {
    let app_id = app_id.unwrap_or_default();
    if let Some(why) = crate::features::kind_off(kind) {
        return Err(AppError::forbidden_msg(why));
    }
    match kind {
        // a game space: an installed game (the same place every time for it)
        "game" => {
            let (_, m) = crate::games::active(state, app_id).await.ok_or_else(|| AppError::bad("That game isn't installed here"))?;
            let game = game.or_else(|| m["games"][0]["id"].as_str()).unwrap_or_default().to_string();
            if crate::games::game_of(&m, &game).is_none() {
                return Err(AppError::bad("No such game in that package"));
            }
            Ok((Some(app_id.to_string()), Some(game)))
        }
        // an app space: an installed app that has spaces, that this person may use
        "app" => {
            let (_, m) = crate::apps::active(state, app_id).await.ok_or_else(|| AppError::bad("That app isn't installed here"))?;
            if !crate::apps::has_surface(&m, "space") {
                return Err(AppError::bad("This app has no space. Add a bookmark instead."));
            }
            crate::apps::seat_for_new_space(state, app_id, &m).await.map_err(AppError::forbidden_msg)?;
            Ok((Some(app_id.to_string()), None))
        }
        _ => Ok((None, None)),
    }
}

pub async fn create_channel(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Json(req): Json<CreateChannel>) -> ApiResult<Json<Channel>> {
    require_guild(&state.db, &gid, &auth.id, perms::MANAGE_CHANNELS).await?;
    if !["text", "voice", "category", "watch", "forum", "stage", "app", "game", "space_type"].contains(&req.kind.as_str()) {
        return Err(AppError::bad("kind must be text, voice, watch, forum, stage, app, game or category"));
    }
    let (app_id, game) = if req.kind == "space_type" {
        if let Some(why) = crate::features::kind_off(&req.kind) {
            return Err(AppError::forbidden_msg(why));
        }
        // a space type from the store (spaces.rs): added to this server first
        let id = req.app_id.clone().unwrap_or_default();
        crate::spaces::check_new_space(&state, &gid, &id).await?;
        (Some(id), None)
    } else {
        check_space_kind(&state, &req.kind, req.app_id.as_deref(), req.game.as_deref()).await?
    };
    let words: Vec<&str> = [Some(&req.name), req.topic.as_ref(), req.new_category.as_ref()].into_iter().flatten().map(|s| s.as_str()).collect();
    crate::restrict::links_ok(&auth.id, &words)?;
    let name = clean_channel_name(&req.kind, &req.name);
    if name.is_empty() {
        return Err(AppError::bad("name required"));
    }
    let mut req = req;
    if let (Some(c), true) = (&req.new_category, req.kind != "category") {
        req.parent_id = Some(make_category(&state, &gid, c).await?);
    }
    let pos: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(position)+1, 0) FROM channels WHERE guild_id = ? AND parent_id IS ?")
        .bind(&gid).bind(&req.parent_id).fetch_one(&state.db).await?;
    let id = new_id();
    sqlx::query("INSERT INTO channels (id, guild_id, kind, name, topic, parent_id, position, created_at, app_id, game) VALUES (?,?,?,?,?,?,?,?,?,?)")
        .bind(&id).bind(&gid).bind(&req.kind).bind(&name).bind(req.topic.unwrap_or_default())
        .bind(if req.kind == "category" { None } else { req.parent_id })
        .bind(pos).bind(now_ms()).bind(&app_id).bind(&game)
        .execute(&state.db).await?;
    // member access: public by default; a private space has its chosen people (its maker too)
    if req.kind != "category" && req.access.as_deref() == Some("private") {
        let mut members = req.members.clone();
        if !members.contains(&auth.id) {
            members.push(auth.id.clone());
        }
        set_space_access(&state, &gid, &id, "private", &members, &req.roles).await?;
    }
    let ch = load_channel(&state.db, &id).await?;
    state.emit_space(&ch, "CHANNEL_CREATE", &ch).await;
    Line::by(&auth.id, "spaces", if ch.kind == "category" { "Made the group {space}" } else { "Made the space {space}" }).space(&ch).save(&state).await;
    Ok(Json(ch))
}

#[derive(Deserialize)]
pub struct UpdateChannel {
    pub name: Option<String>,
    pub topic: Option<String>,
    /// null takes it out of its category
    #[serde(default, deserialize_with = "double_option")]
    pub parent_id: Option<Option<String>>,
    pub position: Option<i64>,
    /// auto-delete messages older than N days; null turns it off
    #[serde(default, deserialize_with = "double_option")]
    pub retention_days: Option<Option<i64>>,
    /// move it into a new category with this name (made first)
    #[serde(default)]
    pub new_category: Option<String>,
    /// forum spaces: card colors {base, branch}
    pub style: Option<serde_json::Value>,
}

pub async fn update_channel(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(req): Json<UpdateChannel>) -> ApiResult<Json<Channel>> {
    let ch = load_channel(&state.db, &cid).await?;
    let gid = ch.guild_id.clone().ok_or_else(AppError::forbidden)?;
    require_guild(&state.db, &gid, &auth.id, perms::MANAGE_CHANNELS).await?;
    let words: Vec<&str> = [&req.name, &req.topic, &req.new_category].into_iter().flatten().map(|s| s.as_str()).collect();
    crate::restrict::links_ok(&auth.id, &words)?;
    if let Some(n) = req.name {
        let n = clean_channel_name(&ch.kind, &n);
        if !n.is_empty() {
            sqlx::query("UPDATE channels SET name = ? WHERE id = ?").bind(n).bind(&cid).execute(&state.db).await?;
        }
    }
    if let (Some(st), "forum") = (&req.style, ch.kind.as_str()) {
        sqlx::query("UPDATE channels SET style = ? WHERE id = ?").bind(crate::api::forum::clean_style(st).to_string()).bind(&cid).execute(&state.db).await?;
    }
    if let Some(t) = req.topic {
        sqlx::query("UPDATE channels SET topic = ? WHERE id = ?").bind(t.chars().take(1024).collect::<String>()).bind(&cid).execute(&state.db).await?;
    }
    let parent = match (&req.new_category, ch.kind != "category") {
        (Some(c), true) => Some(Some(make_category(&state, &gid, c).await?)),
        _ => req.parent_id,
    };
    if let Some(p) = parent {
        if ch.kind != "category" {
            sqlx::query("UPDATE channels SET parent_id = ? WHERE id = ?").bind(p).bind(&cid).execute(&state.db).await?;
        }
    }
    if let Some(r) = req.retention_days {
        let r = r.filter(|d| *d > 0).map(|d| d.min(3650));
        sqlx::query("UPDATE channels SET retention_days = ? WHERE id = ?").bind(r).bind(&cid).execute(&state.db).await?;
    }
    if let Some(p) = req.position {
        sqlx::query("UPDATE channels SET position = ? WHERE id = ?").bind(p).bind(&cid).execute(&state.db).await?;
    }
    let was = ch;
    let ch = load_channel(&state.db, &cid).await?;
    state.emit_space(&ch, "CHANNEL_UPDATE", &ch).await;
    if was.name != ch.name {
        let l = Line::by(&auth.id, "spaces", "Renamed the space {space}").space(&ch);
        // a private space's old name stays private too
        (if ch.access == "private" { l } else { l.note(format!("was {}", was.name)) }).save(&state).await;
    }
    if was.topic != ch.topic || was.style != ch.style {
        Line::by(&auth.id, "spaces", "Changed how {space} looks").space(&ch).save(&state).await;
    }
    if was.retention_days != ch.retention_days {
        let days = ch.retention_days.map(|d| format!("after {d} day{}", if d == 1 { "" } else { "s" })).unwrap_or_else(|| "off".into());
        Line::by(&auth.id, "spaces", "Changed when old messages in {space} are deleted").note(days).space(&ch).save(&state).await;
    }
    Ok(Json(ch))
}

pub async fn delete_channel(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    let gid = ch.guild_id.clone().ok_or_else(AppError::forbidden)?;
    require_guild(&state.db, &gid, &auth.id, perms::MANAGE_CHANNELS).await?;
    sqlx::query("UPDATE channels SET parent_id = NULL WHERE parent_id = ?").bind(&cid).execute(&state.db).await?;
    sqlx::query("DELETE FROM channels WHERE id = ?").bind(&cid).execute(&state.db).await?;
    crate::town::space_deleted(&state, &cid).await;
    state.emit_guild(&gid, "CHANNEL_DELETE", &json!({ "id": cid, "guild_id": gid })).await;
    Line::by(&auth.id, "spaces", if ch.kind == "category" { "Deleted the group {space}" } else { "Deleted the space {space}" }).space(&ch).save(&state).await;
    Ok(Json(json!({ "ok": true })))
}

// ---------- roles ----------

/// Where someone stands in the server's role ladder: None for the owner (above everything),
/// otherwise the position of their highest role (0 with no roles). Someone can only hand out,
/// take away, edit or delete roles below their own top role, and only kick or ban people
/// whose top role is below theirs. Holding Manage Roles is not enough to climb the ladder.
/// Roles with Administrator sit above every other role wherever they are in the list, so an
/// admin is never outranked by a role that just happens to be placed higher.
const ADMIN_TIER: i64 = 1 << 40;

fn role_rank(position: i64, permissions: i64) -> i64 {
    if permissions & perms::ADMINISTRATOR != 0 { ADMIN_TIER + position } else { position }
}

pub(crate) async fn rank(state: &Shared, gid: &str, uid: &str) -> ApiResult<Option<i64>> {
    let owner: String = sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?").bind(gid).fetch_one(&state.db).await?;
    if owner == uid {
        return Ok(None);
    }
    let roles: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT r.position, r.permissions FROM member_roles mr JOIN roles r ON r.id = mr.role_id WHERE mr.guild_id = ? AND mr.user_id = ?",
    ).bind(gid).bind(uid).fetch_all(&state.db).await?;
    Ok(Some(roles.into_iter().map(|(p, perm)| role_rank(p, perm)).max().unwrap_or(0)))
}

/// Someone's highest role, by name ("Moderator"); empty with none.
pub(crate) async fn standing_name(state: &Shared, gid: &str, uid: &str) -> String {
    let roles: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT r.name, r.position, r.permissions FROM member_roles mr JOIN roles r ON r.id = mr.role_id WHERE mr.guild_id = ? AND mr.user_id = ?",
    ).bind(gid).bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    roles.into_iter().max_by_key(|(_, p, perm)| role_rank(*p, *perm)).map(|r| r.0).unwrap_or_default()
}

fn below(target: i64, me: Option<i64>) -> bool {
    me.map_or(true, |m| target < m)
}

/// The acting member may manage this role: it sits below their top role and gives nothing
/// they don't hold themselves.
async fn require_role_below(state: &Shared, gid: &str, me: &str, mine: i64, role: &Role) -> ApiResult<()> {
    let r = rank(state, gid, me).await?;
    if r.is_none() {
        return Ok(());
    }
    if !below(role_rank(role.position, role.permissions), r) {
        return Err(AppError::forbidden_msg("That role is at or above your own highest role"));
    }
    if role.permissions & !mine != 0 {
        return Err(AppError::forbidden_msg("That role has permissions you don't have"));
    }
    Ok(())
}

/// The acting member outranks the person they are acting on (the owner outranks everyone).
async fn require_outranks(state: &Shared, gid: &str, me: &str, them: &str) -> ApiResult<()> {
    let mine = rank(state, gid, me).await?;
    let theirs = rank(state, gid, them).await?;
    match theirs {
        None => Err(AppError::forbidden()),
        Some(t) if below(t, mine) => Ok(()),
        Some(_) => Err(AppError::forbidden_msg("They have a role at or above your own highest role")),
    }
}

async fn load_role(state: &Shared, gid: &str, rid: &str) -> ApiResult<Role> {
    sqlx::query_as::<_, Role>("SELECT id, guild_id, name, color, permissions, position, hoist, deny FROM roles WHERE id = ? AND guild_id = ?")
        .bind(rid).bind(gid).fetch_optional(&state.db).await?.ok_or_else(AppError::not_found)
}

#[derive(Deserialize)]
pub struct RoleReq {
    pub name: Option<String>,
    pub color: Option<i64>,
    pub permissions: Option<i64>,
    pub position: Option<i64>,
    pub hoist: Option<bool>,
    /// permissions the role takes away (Guest-style)
    pub deny: Option<i64>,
}

pub async fn create_role(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Json(req): Json<RoleReq>) -> ApiResult<Json<Role>> {
    let mine = require_guild(&state.db, &gid, &auth.id, perms::MANAGE_ROLES).await?;
    let p = req.permissions.unwrap_or(0) & mine; // can't grant what you don't have
    let pos: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(position)+1, 1) FROM roles WHERE guild_id = ?")
        .bind(&gid).fetch_one(&state.db).await?;
    // a new role made by someone other than the owner starts just below their own top role
    let pos = match rank(&state, &gid, &auth.id).await? {
        Some(r) if r < ADMIN_TIER => pos.min(r - 1).max(1),
        Some(_) => pos,
        None => pos,
    };
    let id = new_id();
    sqlx::query("INSERT INTO roles (id, guild_id, name, color, permissions, position, hoist) VALUES (?,?,?,?,?,?,?)")
        .bind(&id).bind(&gid)
        .bind(req.name.unwrap_or_else(|| "new role".into()).chars().take(64).collect::<String>())
        .bind(req.color.unwrap_or(0)).bind(p).bind(pos).bind(req.hoist.unwrap_or(false))
        .execute(&state.db).await?;
    let role = sqlx::query_as::<_, Role>("SELECT id, guild_id, name, color, permissions, position, hoist, deny FROM roles WHERE id = ?")
        .bind(&id).fetch_one(&state.db).await?;
    state.emit_guild(&gid, "ROLE_UPDATE", &role).await;
    Line::by(&auth.id, "roles", format!("Made the role {}", role.name)).guild(&gid).save(&state).await;
    Ok(Json(role))
}

pub async fn update_role(State(state): State<Shared>, auth: AuthUser, Path((gid, rid)): Path<(String, String)>, Json(req): Json<RoleReq>) -> ApiResult<Json<Role>> {
    let mine = require_guild(&state.db, &gid, &auth.id, perms::MANAGE_ROLES).await?;
    let role = load_role(&state, &gid, &rid).await?;
    if rid != gid {
        require_role_below(&state, &gid, &auth.id, mine, &role).await?;
    }
    let was = role.clone();
    if let Some(n) = req.name {
        if rid != gid {
            sqlx::query("UPDATE roles SET name = ? WHERE id = ?").bind(n.chars().take(64).collect::<String>()).bind(&rid).execute(&state.db).await?;
        }
    }
    if let Some(c) = req.color {
        sqlx::query("UPDATE roles SET color = ? WHERE id = ?").bind(c).bind(&rid).execute(&state.db).await?;
    }
    if let Some(p) = req.permissions {
        // keep bits the editor doesn't hold unchanged
        let newp = (role.permissions & !mine) | (p & mine);
        sqlx::query("UPDATE roles SET permissions = ? WHERE id = ?").bind(newp).bind(&rid).execute(&state.db).await?;
    }
    if let Some(p) = req.position {
        if !below(role_rank(p, role.permissions), rank(&state, &gid, &auth.id).await?) {
            return Err(AppError::forbidden_msg("A role can't be moved to or above your own highest role"));
        }
        sqlx::query("UPDATE roles SET position = ? WHERE id = ?").bind(p).bind(&rid).execute(&state.db).await?;
    }
    if let Some(h) = req.hoist {
        sqlx::query("UPDATE roles SET hoist = ? WHERE id = ?").bind(h).bind(&rid).execute(&state.db).await?;
    }
    if let Some(d) = req.deny {
        if rid == gid {
            return Err(AppError::bad("@everyone can't take permissions away; use a Guest role"));
        }
        sqlx::query("UPDATE roles SET deny = ? WHERE id = ?").bind(d & perms::ALL & !perms::VIEW).bind(&rid).execute(&state.db).await?;
    }
    let role = sqlx::query_as::<_, Role>("SELECT id, guild_id, name, color, permissions, position, hoist, deny FROM roles WHERE id = ?")
        .bind(&rid).fetch_one(&state.db).await?;
    state.emit_guild(&gid, "ROLE_UPDATE", &role).await;
    let mut what = vec![];
    if was.name != role.name {
        what.push(format!("was called {}", was.name));
    }
    if was.permissions != role.permissions || was.deny != role.deny {
        what.push("what it can do".into());
    }
    if was.position != role.position {
        what.push("its place in the list".into());
    }
    if was.color != role.color || was.hoist != role.hoist {
        what.push("how it looks".into());
    }
    if !what.is_empty() {
        let name = if rid == gid { "what everyone can do" } else { role.name.as_str() };
        Line::by(&auth.id, "roles", format!("Changed {}{name}", if rid == gid { "" } else { "the role " })).note(what.join(", ")).guild(&gid).save(&state).await;
    }
    Ok(Json(role))
}

pub async fn delete_role(State(state): State<Shared>, auth: AuthUser, Path((gid, rid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let mine = require_guild(&state.db, &gid, &auth.id, perms::MANAGE_ROLES).await?;
    if rid == gid {
        return Err(AppError::bad("cannot delete @everyone"));
    }
    let role = load_role(&state, &gid, &rid).await?;
    require_role_below(&state, &gid, &auth.id, mine, &role).await?;
    sqlx::query("DELETE FROM roles WHERE id = ? AND guild_id = ?").bind(&rid).bind(&gid).execute(&state.db).await?;
    state.emit_guild(&gid, "ROLE_DELETE", &json!({ "id": rid, "guild_id": gid })).await;
    Line::by(&auth.id, "roles", format!("Deleted the role {}", role.name)).guild(&gid).save(&state).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn add_member_role(State(state): State<Shared>, auth: AuthUser, Path((gid, uid, rid)): Path<(String, String, String)>) -> ApiResult<Json<Member>> {
    let mine = require_guild(&state.db, &gid, &auth.id, perms::MANAGE_ROLES).await?;
    if rid == gid {
        return Err(AppError::bad("everyone has @everyone"));
    }
    let role = load_role(&state, &gid, &rid).await?;
    require_role_below(&state, &gid, &auth.id, mine, &role).await?;
    if uid != auth.id {
        require_outranks(&state, &gid, &auth.id, &uid).await?;
    }
    // where they stood before this: a role given to yourself counts from now on
    let line = Line::by(&auth.id, "roles", format!("Gave {{target}} the role {}", role.name)).target(&uid).guild(&gid);
    let n = sqlx::query("INSERT OR IGNORE INTO member_roles (guild_id, user_id, role_id) SELECT ?, ?, id FROM roles WHERE id = ? AND guild_id = ?")
        .bind(&gid).bind(&uid).bind(&rid).bind(&gid).execute(&state.db).await?.rows_affected();
    if n > 0 {
        line.save(&state).await;
    }
    let m = load_member(&state.db, &gid, &uid).await?;
    state.emit_guild(&gid, "GUILD_MEMBER_UPDATE", &m).await;
    Ok(Json(m))
}

pub async fn remove_member_role(State(state): State<Shared>, auth: AuthUser, Path((gid, uid, rid)): Path<(String, String, String)>) -> ApiResult<Json<Member>> {
    let mine = require_guild(&state.db, &gid, &auth.id, perms::MANAGE_ROLES).await?;
    let role = load_role(&state, &gid, &rid).await?;
    require_role_below(&state, &gid, &auth.id, mine, &role).await?;
    if uid != auth.id {
        require_outranks(&state, &gid, &auth.id, &uid).await?;
    }
    let n = sqlx::query("DELETE FROM member_roles WHERE guild_id = ? AND user_id = ? AND role_id = ?")
        .bind(&gid).bind(&uid).bind(&rid).execute(&state.db).await?.rows_affected();
    if n > 0 {
        Line::by(&auth.id, "roles", format!("Took the role {} from {{target}}", role.name)).target(&uid).guild(&gid).save(&state).await;
    }
    let m = load_member(&state.db, &gid, &uid).await?;
    state.emit_guild(&gid, "GUILD_MEMBER_UPDATE", &m).await;
    Ok(Json(m))
}

#[derive(Deserialize)]
pub struct UpdateMember {
    pub nickname: Option<Option<String>>,
}

pub async fn update_member(State(state): State<Shared>, auth: AuthUser, Path((gid, uid)): Path<(String, String)>, Json(req): Json<UpdateMember>) -> ApiResult<Json<Member>> {
    let uid = if uid == "@me" { auth.id.clone() } else { uid };
    if uid != auth.id {
        require_guild(&state.db, &gid, &auth.id, perms::MANAGE_GUILD).await?;
    } else {
        require_guild(&state.db, &gid, &auth.id, perms::VIEW).await?;
    }
    if let Some(n) = req.nickname {
        let n = n.map(|s| s.trim().chars().take(32).collect::<String>()).filter(|s| !s.is_empty());
        crate::restrict::links_ok(&auth.id, &[n.as_deref().unwrap_or_default()])?;
        sqlx::query("UPDATE members SET nickname = ? WHERE guild_id = ? AND user_id = ?")
            .bind(n).bind(&gid).bind(&uid).execute(&state.db).await?;
        if uid != auth.id {
            Line::by(&auth.id, "people", "Changed {target}'s nickname").target(&uid).guild(&gid).save(&state).await;
        }
    }
    let m = load_member(&state.db, &gid, &uid).await?;
    state.emit_guild(&gid, "GUILD_MEMBER_UPDATE", &m).await;
    Ok(Json(m))
}

pub(crate) async fn remove_member_inner(state: &Shared, gid: &str, uid: &str) -> ApiResult<()> {
    let members = crate::state::guild_member_ids(&state.db, gid).await;
    sqlx::query("DELETE FROM members WHERE guild_id = ? AND user_id = ?").bind(gid).bind(uid).execute(&state.db).await?;
    // out of the server's voice rooms too, on the voice server, not only in the lists
    crate::api::voice::remove_from_voice(state, uid, Some(gid)).await;
    state.hub.send_users(&members, "GUILD_MEMBER_REMOVE", &json!({ "guild_id": gid, "user_id": uid }));
    state.hub.send_user(uid, "GUILD_DELETE", &json!({ "id": gid }));
    Ok(())
}

pub async fn kick_member(State(state): State<Shared>, auth: AuthUser, Path((gid, uid)): Path<(String, String)>, Query(why): Query<WhyQ>) -> ApiResult<Json<Value>> {
    let owner: String = sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?").bind(&gid).fetch_one(&state.db).await?;
    if uid == "@me" || uid == auth.id {
        if owner == auth.id {
            return Err(AppError::bad("owner can't leave; delete the server or transfer it"));
        }
        remove_member_inner(&state, &gid, &auth.id).await?;
    } else {
        require_guild(&state.db, &gid, &auth.id, perms::KICK).await?;
        if uid == owner {
            return Err(AppError::forbidden());
        }
        require_outranks(&state, &gid, &auth.id, &uid).await?;
        remove_member_inner(&state, &gid, &uid).await?;
        let guild = crate::api::notifications::guild_brief(&state, &gid).await;
        crate::api::notifications::notify(&state, &uid, "server_removed", Some(&gid), json!({ "guild": guild, "banned": false })).await;
        Line::by(&auth.id, "people", "Kicked {target}").act("kick").target(&uid).reason(why.reason.as_deref()).guild(&gid).save(&state).await;
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct BanReq {
    pub reason: Option<String>,
    pub delete_messages: Option<bool>,
}

pub async fn ban_member(State(state): State<Shared>, auth: AuthUser, Path((gid, uid)): Path<(String, String)>, Json(req): Json<BanReq>) -> ApiResult<Json<Value>> {
    require_guild(&state.db, &gid, &auth.id, perms::BAN).await?;
    let owner: String = sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?").bind(&gid).fetch_one(&state.db).await?;
    if uid == owner || uid == auth.id {
        return Err(AppError::forbidden());
    }
    require_outranks(&state, &gid, &auth.id, &uid).await?;
    sqlx::query("INSERT OR REPLACE INTO bans (guild_id, user_id, reason, created_at) VALUES (?,?,?,?)")
        .bind(&gid).bind(&uid).bind(&req.reason).bind(now_ms()).execute(&state.db).await?;
    if req.delete_messages.unwrap_or(false) {
        sqlx::query("DELETE FROM messages WHERE author_id = ? AND channel_id IN (SELECT id FROM channels WHERE guild_id = ?)")
            .bind(&uid).bind(&gid).execute(&state.db).await?;
    }
    remove_member_inner(&state, &gid, &uid).await?;
    let guild = crate::api::notifications::guild_brief(&state, &gid).await;
    crate::api::notifications::notify(&state, &uid, "server_removed", Some(&gid), json!({ "guild": guild, "banned": true })).await;
    let l = Line::by(&auth.id, "people", "Banned {target}").act("ban").target(&uid).reason(req.reason.as_deref()).guild(&gid);
    (if req.delete_messages.unwrap_or(false) { l.note("and deleted everything they wrote here") } else { l }).save(&state).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn unban_member(State(state): State<Shared>, auth: AuthUser, Path((gid, uid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    require_guild(&state.db, &gid, &auth.id, perms::BAN).await?;
    let n = sqlx::query("DELETE FROM bans WHERE guild_id = ? AND user_id = ?").bind(&gid).bind(&uid).execute(&state.db).await?.rows_affected();
    if n > 0 {
        Line::by(&auth.id, "people", "Lifted the ban on {target}").target(&uid).guild(&gid).save(&state).await;
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_bans(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>) -> ApiResult<Json<Value>> {
    require_guild(&state.db, &gid, &auth.id, perms::BAN).await?;
    let rows: Vec<(String, Option<String>, i64, Option<String>)> = sqlx::query_as(
        "SELECT b.user_id, b.reason, b.created_at, u.username FROM bans b LEFT JOIN users u ON u.id = b.user_id WHERE b.guild_id = ?",
    ).bind(&gid).fetch_all(&state.db).await?;
    Ok(Json(json!(rows.into_iter().map(|(u, r, c, n)| json!({"user_id": u, "reason": r, "created_at": c, "username": n})).collect::<Vec<_>>())))
}

// ---------- invites ----------

#[derive(Deserialize)]
pub struct CreateInvite {
    pub max_uses: Option<i64>,
    /// seconds; 0/None = never
    pub expires_in: Option<i64>,
    /// whoever uses it becomes your friend
    #[serde(default)]
    pub add_friend: bool,
}

pub async fn create_invite(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Json(req): Json<CreateInvite>) -> ApiResult<Json<Value>> {
    crate::api::discover::require_inviter(&state, &gid, &auth.id).await?;
    let code = invite_code();
    let exp = req.expires_in.filter(|s| *s > 0).map(|s| now_ms() + s * 1000);
    sqlx::query("INSERT INTO invites (code, guild_id, creator_id, max_uses, expires_at, created_at, add_friend, restrict_to) VALUES (?,?,?,?,?,?,?,?)")
        .bind(&code).bind(&gid).bind(&auth.id).bind(req.max_uses.unwrap_or(0).max(0)).bind(exp).bind(now_ms()).bind(req.add_friend).bind(crate::restrict::inherited(&auth.id, Some(&gid)))
        .execute(&state.db).await?;
    Ok(Json(json!({ "code": code, "guild_id": gid, "max_uses": req.max_uses.unwrap_or(0), "expires_at": exp, "uses": 0, "add_friend": req.add_friend })))
}

pub async fn list_invites(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>) -> ApiResult<Json<Value>> {
    require_guild(&state.db, &gid, &auth.id, perms::MANAGE_GUILD).await?;
    let rows: Vec<(String, Option<String>, i64, i64, Option<i64>, i64)> = sqlx::query_as(
        "SELECT code, creator_id, uses, max_uses, expires_at, created_at FROM invites WHERE guild_id = ? ORDER BY created_at DESC",
    ).bind(&gid).fetch_all(&state.db).await?;
    Ok(Json(json!(rows.into_iter().map(|(code, creator, uses, max, exp, c)| json!({
        "code": code, "creator_id": creator, "uses": uses, "max_uses": max, "expires_at": exp, "created_at": c
    })).collect::<Vec<_>>())))
}

pub async fn delete_invite(State(state): State<Shared>, auth: AuthUser, Path(code): Path<String>) -> ApiResult<Json<Value>> {
    let (gid, creator): (Option<String>, Option<String>) = sqlx::query_as("SELECT guild_id, creator_id FROM invites WHERE code = ?").bind(&code).fetch_one(&state.db).await?;
    // your own link is always yours to cancel
    match &gid {
        _ if creator.as_deref() == Some(auth.id.as_str()) => {}
        Some(g) => { require_guild(&state.db, g, &auth.id, perms::MANAGE_GUILD).await?; }
        None => if !auth.is_admin { return Err(AppError::forbidden()); },
    }
    sqlx::query("DELETE FROM invites WHERE code = ?").bind(&code).execute(&state.db).await?;
    let mut l = Line::by(&auth.id, "people", "Deleted an invite");
    if let Some(c) = creator.filter(|c| *c != auth.id) {
        l = Line::by(&auth.id, "people", "Deleted an invite {target} made").target(&c);
    }
    if let Some(g) = &gid {
        l = l.guild(g);
    }
    l.save(&state).await;
    Ok(Json(json!({ "ok": true })))
}

/// Public: preview an invite before signing up / joining.
pub async fn preview_invite(State(state): State<Shared>, Path(code): Path<String>) -> ApiResult<Json<Value>> {
    let (gid, _) = crate::api::auth::check_invite(&state, &code).await?;
    let guild = match &gid {
        Some(g) => {
            let (name, icon): (String, Option<String>) = sqlx::query_as("SELECT name, icon_file_id FROM guilds WHERE id = ?")
                .bind(g).fetch_one(&state.db).await?;
            // people only, like Discover (the bot is in every server)
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM members m JOIN users u ON u.id = m.user_id WHERE m.guild_id = ? AND u.is_bot = 0").bind(g).fetch_one(&state.db).await?;
            json!({ "id": g, "name": name, "icon_file_id": icon, "member_count": count })
        }
        None => Value::Null,
    };
    Ok(Json(json!({ "code": code, "guild": guild, "restricted": crate::restrict::is_restricted_invite(&state, &code).await })))
}

pub async fn accept_invite(State(state): State<Shared>, auth: AuthUser, Path(code): Path<String>) -> ApiResult<Json<Value>> {
    let (gid, grants_admin) = crate::api::auth::check_invite(&state, &code).await?;
    if crate::restrict::is_restricted_invite(&state, &code).await {
        return Err(AppError::bad("This link makes a new account, and you already have one. Ask whoever sent it to add you."));
    }
    if grants_admin && crate::restrict::is(&auth.id) {
        return Err(AppError::forbidden_msg("This account can't use that link."));
    }
    if grants_admin && !auth.is_kid {
        sqlx::query("UPDATE users SET is_admin = 1, instance_role = CASE WHEN instance_role = 'master' THEN 'master' ELSE 'admin' END WHERE id = ?")
            .bind(&auth.id)
            .execute(&state.db)
            .await?;
        if !auth.is_admin {
            log_admin_link(&state, &code, &auth.id).await;
        }
    }
    if let Some(g) = &gid {
        if !crate::kids::join_allowed(&state, &auth.id, g).await? {
            crate::api::auth::consume_invite(&state, &code).await?;
            return Ok(Json(json!({ "guild_id": gid, "pending": true })));
        }
        add_member(&state, g, &auth.id).await?;
    }
    crate::api::auth::consume_invite(&state, &code).await?;
    crate::api::discover::after_invite(&state, &code, &auth.id).await;
    Ok(Json(json!({ "guild_id": gid })))
}

/// Someone became an admin with an admin invite: said under whoever made the link.
pub(crate) async fn log_admin_link(state: &Shared, code: &str, uid: &str) {
    let maker: Option<String> = sqlx::query_scalar("SELECT creator_id FROM invites WHERE code = ?").bind(code).fetch_optional(&state.db).await.ok().flatten().flatten();
    match maker {
        Some(m) => Line::by(&m, "accounts", "Made {target} an Admin").note("with an admin invite they sent").target(uid).save(state).await,
        None => Line::itself("accounts", "{target} became an Admin").note("with an admin invite").target(uid).save(state).await,
    };
}

/// Instance admins: create an invite that makes accounts without joining a server (optionally granting admin).
#[derive(Deserialize)]
pub struct InstanceInvite {
    pub max_uses: Option<i64>,
    pub expires_in: Option<i64>,
    pub grants_admin: Option<bool>,
}

pub async fn create_instance_invite(State(state): State<Shared>, auth: AuthUser, Json(req): Json<InstanceInvite>) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    let code = invite_code();
    let exp = req.expires_in.filter(|s| *s > 0).map(|s| now_ms() + s * 1000);
    sqlx::query("INSERT INTO invites (code, guild_id, creator_id, max_uses, expires_at, grants_admin, created_at) VALUES (?,NULL,?,?,?,?,?)")
        .bind(&code).bind(&auth.id).bind(req.max_uses.unwrap_or(1)).bind(exp).bind(req.grants_admin.unwrap_or(false)).bind(now_ms())
        .execute(&state.db).await?;
    Line::by(&auth.id, "accounts", if req.grants_admin.unwrap_or(false) { "Made an admin invite" } else { "Made an invite to this instance" }).save(&state).await;
    Ok(Json(json!({ "code": code })))
}

/// A field that can be left out (no change) or sent as null (clear it).
pub(crate) fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}
