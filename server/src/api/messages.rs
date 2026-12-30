use crate::error::{now_ms, new_id, ApiResult, AppError};
use crate::models::*;
use crate::perms::{self, require_channel};
use crate::state::{AuthUser, Shared};
use crate::stafflog::Line;
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct ListQ {
    pub before: Option<String>,
    pub after: Option<String>,
    pub around: Option<String>,
    pub limit: Option<i64>,
}

pub async fn list_messages(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Query(q): Query<ListQ>) -> ApiResult<Json<Vec<Message>>> {
    let ch = load_channel(&state.db, &cid).await?;
    if let Err(e) = require_channel(&state.db, &ch, &auth.id, perms::VIEW).await {
        if !crate::kids::guardian_can_read(&state, &ch, &auth.id).await {
            return Err(e); // (a locked space says so)
        }
    } else {
        space_chat_open(&state, &ch, &auth.id)?;
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 100);
    let rows = if let Some(after) = q.after {
        let mut r = sqlx::query_as::<_, MessageRow>(&format!(
            "SELECT {MSG_COLS} FROM messages WHERE channel_id = ? AND id > ? ORDER BY id ASC LIMIT ?"
        ))
        .bind(&cid).bind(after).bind(limit).fetch_all(&state.db).await?;
        r.reverse();
        r
    } else if let Some(around) = q.around {
        let half = limit / 2;
        let mut newer = sqlx::query_as::<_, MessageRow>(&format!(
            "SELECT {MSG_COLS} FROM messages WHERE channel_id = ? AND id >= ? ORDER BY id ASC LIMIT ?"
        ))
        .bind(&cid).bind(&around).bind(half.max(1)).fetch_all(&state.db).await?;
        newer.reverse();
        let older = sqlx::query_as::<_, MessageRow>(&format!(
            "SELECT {MSG_COLS} FROM messages WHERE channel_id = ? AND id < ? ORDER BY id DESC LIMIT ?"
        ))
        .bind(&cid).bind(&around).bind(limit - half).fetch_all(&state.db).await?;
        newer.extend(older);
        newer
    } else {
        sqlx::query_as::<_, MessageRow>(&format!(
            "SELECT {MSG_COLS} FROM messages WHERE channel_id = ? AND (? IS NULL OR id < ?) ORDER BY id DESC LIMIT ?"
        ))
        .bind(&cid).bind(&q.before).bind(&q.before).bind(limit).fetch_all(&state.db).await?
    };
    // a restricted member doesn't see what was said before they came
    let rows = match crate::restrict::oldest(&state.db, &ch, &auth.id).await {
        Some(o) => rows.into_iter().filter(|r| r.id >= o).collect(),
        None => rows,
    };
    // newest first
    Ok(Json(hydrate_messages(&state.db, rows).await?))
}

#[derive(Deserialize)]
pub struct AttachRef {
    pub id: String,
    #[serde(default)]
    pub spoiler: bool,
}

#[derive(Deserialize, Default)]
pub struct CreateMsg {
    #[serde(default)]
    pub content: String,
    pub reply_to: Option<String>,
    #[serde(default)]
    pub attachments: Vec<AttachRef>,
    pub nonce: Option<String>,
    /// a screen effect to play for everyone watching (confetti, fireworks...)
    pub effect: Option<String>,
    /// a voice message: its one attachment is the recording (Opus at the sender's mic quality, or 16 kHz WAV)
    pub voice: Option<VoiceIn>,
    /// set by share_message only (never from a client): the message being shared, whose
    /// attachments may be re-posted by someone who can see it
    #[serde(skip)]
    pub shared_from: Option<String>,
    /// forum spaces: a new post's title and tags; a reply's post (thread_id) and quotes
    pub title: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub thread_id: Option<String>,
    #[serde(default)]
    pub quotes: Vec<String>,
    /// forum spaces: a new post's category (one the forum's staff set up)
    pub category: Option<String>,
}

#[derive(Deserialize)]
pub struct VoiceIn {
    #[serde(default)]
    pub duration_ms: i64,
    /// alert everyone like an emergency (DMs and parties only)
    #[serde(default)]
    pub urgent: bool,
    /// left because a call wasn't answered (DMs and parties only)
    #[serde(default)]
    pub voicemail: bool,
    /// e.g. "from the Game Night call"
    pub about: Option<String>,
    /// said over Walkie (DMs and parties only; see walkie.rs)
    #[serde(default)]
    pub walkie: bool,
}

/// screen effects a message can carry
pub const EFFECTS: &[&str] = &["confetti", "fireworks", "snow", "hearts", "shake", "balloons", "lasers"];

pub async fn create_message(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, headers: axum::http::HeaderMap, Json(req): Json<CreateMsg>) -> ApiResult<Json<Value>> {
    crate::bot::note_tz(&auth.id, &headers);
    let ch = load_channel(&state.db, &cid).await?;
    if ch.kind == "category" {
        return Err(AppError::bad("can't post in a category"));
    }
    let mut need = perms::VIEW | perms::SEND;
    // (a restricted member's attachments are checked one by one below: their GIFs aren't uploads)
    if !req.attachments.is_empty() && !crate::restrict::is(&auth.id) {
        need |= perms::ATTACH;
    }
    let p = require_channel(&state.db, &ch, &auth.id, need).await?;
    space_chat_open(&state, &ch, &auth.id)?;
    let walkie = req.voice.as_ref().map(|v| v.walkie).unwrap_or(false);
    if !walkie || !crate::walkie::quiet_exception(&state, &ch, &auth.id).await {
        crate::kids::check_quiet(&state, &auth.id).await?;
    }
    if ch.guild_id.is_none() {
        let others: Vec<String> = sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ? AND user_id != ?").bind(&ch.id).bind(&auth.id).fetch_all(&state.db).await?;
        // a 1-on-1 DM with someone either of you has blocked is closed
        if ch.kind == "dm" && others.len() == 1 && crate::api::safety::blocked_either(&state, &auth.id, &others[0]).await {
            return Err(AppError::forbidden_msg("You can't message this person."));
        }
        for o in others {
            if let Err(kid) = crate::kids::dm_allowed(&state, &auth.id, &o).await {
                let target = if kid == auth.id { o.clone() } else { auth.id.clone() };
                crate::kids::request(&state, &kid, "dm", &target).await?;
                return Err(AppError::forbidden_msg("A parent needs to approve this conversation first. They've been asked."));
            }
        }
    }
    crate::restrict::dm_open(&state, &ch, &auth.id).await?;
    let content = req.content.trim_end().to_string();
    if content.chars().count() > 4000 {
        return Err(AppError::bad("message too long (4000 max)"));
    }
    if crate::restrict::is(&auth.id) {
        // GIFs from this instance's library aren't uploads
        let mut files = 0;
        for a in &req.attachments {
            let gif: Option<i64> = sqlx::query_scalar("SELECT 1 FROM gifs WHERE file_id = ?").bind(&a.id).fetch_optional(&state.db).await?;
            if gif.is_none() || crate::restrict::of(&auth.id).map(|r| !r.limits.react).unwrap_or(false) {
                files += 1;
            }
        }
        // (whether they may talk over Walkie is asked below, with who they can reach)
        if !walkie {
            crate::restrict::message_ok(&auth.id, &content, req.voice.is_some(), files)?;
        }
        let extra: Vec<&str> = req.title.iter().chain(&req.tags).map(|s| s.as_str()).chain(req.voice.as_ref().and_then(|v| v.about.as_deref())).collect();
        crate::restrict::links_ok(&auth.id, &extra)?;
    }
    if content.trim().is_empty() && req.attachments.is_empty() {
        return Err(AppError::bad("empty message"));
    }
    if req.attachments.len() > 10 {
        return Err(AppError::bad("max 10 attachments"));
    }
    for a in &req.attachments {
        let f = get_file(&state.db, &a.id).await.map_err(|_| AppError::bad("unknown attachment"))?;
        if let Some(src) = &req.shared_from {
            let on_source: Option<i64> = sqlx::query_scalar("SELECT 1 FROM message_attachments WHERE message_id = ? AND file_id = ?")
                .bind(src).bind(&a.id).fetch_optional(&state.db).await?;
            if on_source.is_some() {
                continue;
            }
        }
        if f.uploader_id != auth.id {
            let is_gif: Option<i64> = sqlx::query_scalar("SELECT 1 FROM gifs WHERE file_id = ?")
                .bind(&a.id).fetch_optional(&state.db).await?;
            if is_gif.is_none() {
                return Err(AppError::bad("unknown attachment"));
            }
            let _ = sqlx::query("UPDATE gifs SET uses = uses + 1 WHERE file_id = ?").bind(&a.id).execute(&state.db).await;
        }
    }
    if let Some(v) = &req.voice {
        if req.attachments.len() != 1 {
            return Err(AppError::bad("a voice message is one recording"));
        }
        let f = get_file(&state.db, &req.attachments[0].id).await?;
        if !f.mime.starts_with("audio/") {
            return Err(AppError::bad("a voice message must be audio"));
        }
        if v.urgent && ch.guild_id.is_some() {
            return Err(AppError::bad("urgent voice messages are for DMs and parties"));
        }
        if v.voicemail && ch.guild_id.is_some() {
            return Err(AppError::bad("voicemail is for DMs and parties"));
        }
        if v.voicemail && p & perms::CONNECT == 0 {
            return Err(perms::refusal(&state.db, &ch, &auth.id, perms::CONNECT, AppError::forbidden()).await);
        }
        if v.walkie && (v.voicemail || !content.trim().is_empty()) {
            return Err(AppError::bad("a Walkie message is only a recording"));
        }
    }
    // who hears it, and how: decided before it's stored, so "Walkie is off" stores nothing
    let walkie_to = match &req.voice {
        Some(v) if v.walkie => crate::walkie::before_send(&state, &ch, &auth.id, v.urgent, v.duration_ms).await?,
        _ => vec![],
    };
    let reply_to = match req.reply_to {
        Some(r) => {
            let ok: Option<i64> = sqlx::query_scalar("SELECT 1 FROM messages WHERE id = ? AND channel_id = ?")
                .bind(&r).bind(&cid).fetch_optional(&state.db).await?;
            // (the answer quotes what it replies to, so it has to be one they can see)
            if ok.is_some() && crate::restrict::sees_message(&state.db, &ch, &auth.id, &r).await { Some(r) } else { None }
        }
        None => None,
    };
    // forum spaces: every message is a post or a reply in one
    let forum = if ch.kind == "forum" {
        if req.voice.is_some() {
            return Err(AppError::bad("voice messages aren't for forums"));
        }
        let f = crate::api::forum::ForumIn { title: req.title.clone(), tags: req.tags.clone(), thread_id: req.thread_id.clone(), quotes: req.quotes.clone(), category: req.category.clone() };
        Some(crate::api::forum::check(&state, &ch, f, &reply_to).await?)
    } else {
        None
    };
    let id = new_id();
    let mut tx = state.db.begin().await?;
    sqlx::query("INSERT INTO messages (id, channel_id, author_id, content, reply_to, created_at) VALUES (?,?,?,?,?,?)")
        .bind(&id).bind(&cid).bind(&auth.id).bind(&content).bind(&reply_to).bind(now_ms())
        .execute(&mut *tx).await?;
    for (i, a) in req.attachments.iter().enumerate() {
        sqlx::query("INSERT OR IGNORE INTO message_attachments (message_id, file_id, position, spoiler) VALUES (?,?,?,?)")
            .bind(&id).bind(&a.id).bind(i as i64).bind(a.spoiler).execute(&mut *tx).await?;
    }
    // sending means you've read the chat up to here; a forum is read post by post instead
    // (writing one post isn't reading all the others), see forum::created
    if ch.kind != "forum" {
        sqlx::query("INSERT OR REPLACE INTO read_states (user_id, channel_id, last_read_id) VALUES (?,?,?)")
            .bind(&auth.id).bind(&cid).bind(&id).execute(&mut *tx).await?;
    }
    let can_transcribe = crate::voicebot::can_transcribe(&state).await;
    if let Some(v) = &req.voice {
        let about = v.about.as_deref().map(|a| a.trim().chars().take(80).collect::<String>()).filter(|a| !a.is_empty());
        sqlx::query("INSERT INTO voice_notes (message_id, duration_ms, urgent, status, voicemail, about, walkie) VALUES (?,?,?,?,?,?,?)")
            .bind(&id).bind(v.duration_ms.clamp(0, 15 * 60_000)).bind(v.urgent).bind(if can_transcribe { "pending" } else { "none" }).bind(v.voicemail).bind(about).bind(v.walkie)
            .execute(&mut *tx).await?;
        crate::walkie::store(&mut tx, &id, &walkie_to).await?;
    }
    if let Some(f) = &forum {
        crate::api::forum::store(&mut tx, &id, &cid, f).await?;
    }
    tx.commit().await?;

    let msg = load_message(&state.db, &id).await?;
    let mut payload = serde_json::to_value(&msg).unwrap();
    if forum.is_some() {
        payload["forum"] = crate::api::forum::parts(&state, &id).await.unwrap_or(json!({}));
    }
    if let Some(n) = req.nonce {
        payload["nonce"] = json!(n);
    }
    if let Some(e) = req.effect.as_deref().filter(|e| EFFECTS.contains(e)) {
        payload["effect"] = json!(e);
    }
    payload["guild_id"] = json!(ch.guild_id);
    state.emit_channel(&ch, "MESSAGE_CREATE", &payload).await;
    if ch.kind == "party" {
        crate::api::social::kept_by_message(&state, &ch.id).await;
    }
    crate::pushes::message_created(&state, &ch, &payload, &auth.id).await;
    {
        // @mentions of people and replies to them land in their Notifications too
        let reply_author: Option<String> = match &reply_to {
            Some(r) => sqlx::query_scalar("SELECT author_id FROM messages WHERE id = ?").bind(r).fetch_optional(&state.db).await.ok().flatten(),
            None => None,
        };
        crate::api::notifications::message_mentions(&state, &ch, &payload, &auth.id, reply_author.as_deref()).await;
        if let Some(f) = &forum {
            crate::api::forum::created(&state, &ch, &id, &auth.id, f, reply_author.as_deref(), &content).await;
        }
    }
    if let Some(v) = &req.voice {
        if v.walkie {
            crate::walkie::sent(&state, &ch, &payload, &walkie_to).await;
        } else if v.urgent {
            crate::pushes::urgent(&state, &ch, &payload, &auth.id).await;
        }
        if can_transcribe {
            crate::voicebot::transcribe_note(state.clone(), ch.clone(), id.clone(), req.attachments[0].id.clone());
        }
    }

    if p & perms::EMBED_LINKS != 0 && state.s().unfurl_links {
        crate::api::embeds::spawn_unfurl(state.clone(), ch.clone(), id.clone(), content.clone());
    }
    crate::bot::maybe_respond(&state, &ch, &id, &auth.id, &content, reply_to.as_deref()).await;
    Ok(Json(payload))
}

#[derive(Deserialize)]
pub struct ShareMsg {
    pub channel_id: String,
    #[serde(default)]
    pub comment: String,
}

/// "Share to…": post a message (its text, links and attachments) into another channel or DM,
/// credited to whoever wrote it. Goes through create_message, so every normal rule applies
/// (permissions, kids' quiet hours and DM approvals); you must be able to see the original.
pub async fn share_message(State(state): State<Shared>, auth: AuthUser, Path(mid): Path<String>, headers: axum::http::HeaderMap, Json(req): Json<ShareMsg>) -> ApiResult<Json<Value>> {
    let (row, ch) = get_msg_and_channel(&state, &mid).await?;
    require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    if !crate::restrict::sees_message(&state.db, &ch, &auth.id, &mid).await {
        return Err(AppError::not_found());
    }
    let author = crate::models::get_user(&state.db, &row.author_id).await.map(|u| u.display_name).unwrap_or_else(|_| "someone".into());
    let place = match &ch.guild_id {
        Some(g) => {
            let gname: String = sqlx::query_scalar("SELECT name FROM guilds WHERE id = ?").bind(g).fetch_one(&state.db).await.unwrap_or_default();
            format!("#{} ({gname})", ch.name)
        }
        None => "a direct message".into(),
    };
    let comment = req.comment.trim();
    let mut quoted: String = row.content.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
    let head = format!("{}↪ Shared from **{author}** in {place}", if comment.is_empty() { String::new() } else { format!("{comment}\n\n") });
    let room = 3900usize.saturating_sub(head.chars().count());
    if quoted.chars().count() > room {
        quoted = quoted.chars().take(room.saturating_sub(1)).collect::<String>() + "…";
    }
    let content = if quoted.is_empty() { head } else { format!("{head}\n{quoted}") };
    let attachments: Vec<AttachRef> = sqlx::query_as::<_, (String, bool)>("SELECT file_id, spoiler FROM message_attachments WHERE message_id = ? ORDER BY position")
        .bind(&mid)
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .map(|(id, spoiler)| AttachRef { id, spoiler })
        .collect();
    create_message(
        State(state),
        auth,
        Path(req.channel_id),
        headers,
        Json(CreateMsg { content, reply_to: None, attachments, nonce: None, effect: None, shared_from: Some(mid), voice: None, ..Default::default() }),
    )
    .await
}

async fn get_msg_and_channel(state: &Shared, mid: &str) -> ApiResult<(MessageRow, Channel)> {
    let row = sqlx::query_as::<_, MessageRow>(&format!("SELECT {MSG_COLS} FROM messages WHERE id = ?"))
        .bind(mid).fetch_one(&state.db).await?;
    let ch = load_channel(&state.db, &row.channel_id).await?;
    Ok((row, ch))
}

#[derive(Deserialize)]
pub struct EditMsg {
    pub content: String,
}

pub async fn edit_message(State(state): State<Shared>, auth: AuthUser, Path(mid): Path<String>, Json(req): Json<EditMsg>) -> ApiResult<Json<Message>> {
    let (row, ch) = get_msg_and_channel(&state, &mid).await?;
    let p = require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    if row.author_id != auth.id {
        return Err(AppError::forbidden());
    }
    let content = req.content.trim_end().to_string();
    if content.chars().count() > 4000 {
        return Err(AppError::bad("message too long"));
    }
    crate::restrict::message_ok(&auth.id, &content, false, 0)?;
    crate::restrict::dm_open(&state, &ch, &auth.id).await?;
    sqlx::query("UPDATE messages SET content = ?, edited_at = ?, embeds = ? WHERE id = ?")
        .bind(&content).bind(now_ms()).bind(Value::Array(kept_embeds(&row.embeds)).to_string()).bind(&mid).execute(&state.db).await?;
    let msg = load_message(&state.db, &mid).await?;
    state.emit_channel(&ch, "MESSAGE_UPDATE", &msg).await;
    if p & perms::EMBED_LINKS != 0 && state.s().unfurl_links {
        crate::api::embeds::spawn_unfurl(state.clone(), ch, mid, content);
    }
    Ok(Json(msg))
}

pub async fn delete_message(State(state): State<Shared>, auth: AuthUser, Path(mid): Path<String>) -> ApiResult<Json<Value>> {
    let (row, ch) = get_msg_and_channel(&state, &mid).await?;
    let p = require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    if row.author_id != auth.id && p & perms::MANAGE_MESSAGES == 0 {
        return Err(AppError::forbidden());
    }
    kid_may_delete(&state, &auth).await?;
    crate::api::highlights::forget(&state, "message_id", &mid).await;
    crate::api::notifications::forget_message(&state, &mid).await;
    crate::api::forum::delete_thread(&state, &mid).await;
    sqlx::query("DELETE FROM messages WHERE id = ?").bind(&mid).execute(&state.db).await?;
    state.emit_channel(&ch, "MESSAGE_DELETE", &json!({ "id": mid, "channel_id": ch.id })).await;
    log_deleted(&state, &auth.id, &ch, &[row.author_id]).await;
    Ok(Json(json!({ "ok": true })))
}

/// Staff deleted other people's messages: how many, whose and where. Never what they said.
async fn log_deleted(state: &Shared, by: &str, ch: &Channel, authors: &[String]) {
    if ch.guild_id.is_none() {
        return;
    }
    let mut n: std::collections::BTreeMap<&String, usize> = Default::default();
    for a in authors.iter().filter(|a| *a != by) {
        *n.entry(a).or_default() += 1;
    }
    for (a, n) in n {
        Line::by(by, "messages", "Deleted {n} by {target} in {space}").act("delete").count(n).target(a).space(ch).save(state).await;
    }
}

/// Remove a message for everyone (no permission checks: callers decide).
pub async fn remove_message(state: &Shared, mid: &str) {
    let Ok((_, ch)) = get_msg_and_channel(state, mid).await else { return };
    crate::api::highlights::forget(state, "message_id", mid).await;
    crate::api::notifications::forget_message(state, mid).await;
    crate::api::forum::delete_thread(state, mid).await;
    let _ = sqlx::query("DELETE FROM messages WHERE id = ?").bind(mid).execute(&state.db).await;
    state.emit_channel(&ch, "MESSAGE_DELETE", &json!({ "id": mid, "channel_id": ch.id })).await;
}

/// The embeds an edit or a link preview must keep: a published show's player, an invite card.
pub fn kept_embeds(embeds: &str) -> Vec<Value> {
    serde_json::from_str::<Vec<Value>>(embeds).unwrap_or_default().into_iter().filter(|e| e["type"] == "show" || e["type"] == "invite").collect()
}

pub async fn add_reaction(State(state): State<Shared>, auth: AuthUser, Path((mid, emoji)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let (_, ch) = get_msg_and_channel(&state, &mid).await?;
    require_channel(&state.db, &ch, &auth.id, perms::VIEW | perms::REACT).await?;
    if !crate::restrict::sees_message(&state.db, &ch, &auth.id, &mid).await {
        return Err(AppError::not_found());
    }
    crate::restrict::links_ok(&auth.id, &[&emoji])?;
    crate::restrict::dm_open(&state, &ch, &auth.id).await?;
    let emoji: String = emoji.chars().take(64).collect();
    if emoji.trim().is_empty() {
        return Err(AppError::bad("emoji required"));
    }
    let distinct: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT emoji) FROM reactions WHERE message_id = ?")
        .bind(&mid).fetch_one(&state.db).await?;
    if distinct >= 20 {
        return Err(AppError::bad("too many reactions"));
    }
    sqlx::query("INSERT OR IGNORE INTO reactions (message_id, user_id, emoji, created_at) VALUES (?,?,?,?)")
        .bind(&mid).bind(&auth.id).bind(&emoji).bind(now_ms()).execute(&state.db).await?;
    state.emit_channel(&ch, "REACTION_ADD", &json!({ "message_id": mid, "channel_id": ch.id, "user_id": auth.id, "emoji": emoji })).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn remove_reaction(State(state): State<Shared>, auth: AuthUser, Path((mid, emoji)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let (_, ch) = get_msg_and_channel(&state, &mid).await?;
    require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    sqlx::query("DELETE FROM reactions WHERE message_id = ? AND user_id = ? AND emoji = ?")
        .bind(&mid).bind(&auth.id).bind(&emoji).execute(&state.db).await?;
    state.emit_channel(&ch, "REACTION_REMOVE", &json!({ "message_id": mid, "channel_id": ch.id, "user_id": auth.id, "emoji": emoji })).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn typing(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    require_channel(&state.db, &ch, &auth.id, perms::VIEW | perms::SEND).await?;
    state.emit_channel(&ch, "TYPING_START", &json!({ "channel_id": cid, "user_id": auth.id, "ts": now_ms() })).await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Ack {
    pub message_id: String,
}

pub async fn ack(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(req): Json<Ack>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    sqlx::query(
        "INSERT INTO read_states (user_id, channel_id, last_read_id) VALUES (?,?,?)
         ON CONFLICT(user_id, channel_id) DO UPDATE SET last_read_id = MAX(last_read_id, excluded.last_read_id)",
    )
    .bind(&auth.id).bind(&cid).bind(&req.message_id).execute(&state.db).await?;
    state.hub.send_user(&auth.id, "READ_STATE_UPDATE", &json!({ "channel_id": cid, "last_read_id": req.message_id }));
    crate::api::notifications::read_mentions_upto(&state, &auth.id, &cid, &req.message_id).await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct SearchQ {
    pub q: String,
    pub limit: Option<i64>,
}

/// A voice & video space's chat is only for the people in the space: in its call, or with it
/// open (you can hang up and keep chatting).
fn space_chat_open(state: &Shared, ch: &crate::models::Channel, uid: &str) -> ApiResult<()> {
    if ch.kind == "voice" && !state.in_space(uid, &ch.id) {
        return Err(AppError::forbidden_msg("join this space to see its chat"));
    }
    Ok(())
}

/// Simple per-channel substring search.
pub async fn search(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Query(q): Query<SearchQ>) -> ApiResult<Json<Vec<Message>>> {
    let ch = load_channel(&state.db, &cid).await?;
    require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    space_chat_open(&state, &ch, &auth.id)?;
    let term = q.q.trim();
    if term.len() < 2 {
        return Ok(Json(vec![]));
    }
    let oldest = crate::restrict::oldest(&state.db, &ch, &auth.id).await.unwrap_or_default();
    let like = format!("%{}%", term.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let rows = sqlx::query_as::<_, MessageRow>(&format!(
        "SELECT {MSG_COLS} FROM messages WHERE channel_id = ? AND content LIKE ? ESCAPE '\\' AND id >= ? ORDER BY id DESC LIMIT ?"
    ))
    .bind(&cid).bind(like).bind(oldest).bind(q.limit.unwrap_or(25).clamp(1, 100)).fetch_all(&state.db).await?;
    Ok(Json(hydrate_messages(&state.db, rows).await?))
}

// ---------- DMs ----------

#[derive(Deserialize)]
pub struct OpenDm {
    pub recipient_id: String,
}

pub async fn open_dm(State(state): State<Shared>, auth: AuthUser, Json(req): Json<OpenDm>) -> ApiResult<Json<Value>> {
    if req.recipient_id == auth.id {
        return Err(AppError::bad("can't DM yourself"));
    }
    if crate::demo::apart(&state, &auth.id, &req.recipient_id) {
        return Err(AppError::forbidden());
    }
    if crate::api::safety::blocked_either(&state, &auth.id, &req.recipient_id).await {
        return Err(AppError::forbidden_msg("You can't message this person."));
    }
    crate::restrict::talk_allowed(&state, &auth.id, &req.recipient_id).await?;
    let shares: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM members a JOIN members b ON a.guild_id = b.guild_id WHERE a.user_id = ? AND b.user_id = ? LIMIT 1",
    ).bind(&auth.id).bind(&req.recipient_id).fetch_optional(&state.db).await?;
    let family = crate::kids::is_guardian(&state, &auth.id, &req.recipient_id).await || crate::kids::is_guardian(&state, &req.recipient_id, &auth.id).await;
    if shares.is_none() && !auth.is_admin && !family && !crate::api::social::is_friend(&state, &auth.id, &req.recipient_id).await {
        return Err(AppError::forbidden());
    }
    // DMs off for the whole instance: only a kid and their own parents still have one
    if let Some(why) = crate::features::kind_off("dm") {
        if !(family && crate::features::now().f.dms_parents) {
            return Err(AppError::forbidden_msg(why));
        }
    }
    if let Err(kid) = crate::kids::dm_allowed(&state, &auth.id, &req.recipient_id).await {
        let target = if kid == auth.id { req.recipient_id.clone() } else { auth.id.clone() };
        crate::kids::request(&state, &kid, "dm", &target).await?;
        return Err(AppError::forbidden_msg("A parent needs to approve this conversation first. They've been asked."));
    }
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT a.channel_id FROM dm_members a JOIN dm_members b ON a.channel_id = b.channel_id
         JOIN channels ch ON ch.id = a.channel_id AND ch.kind = 'dm'
         WHERE a.user_id = ? AND b.user_id = ?
         AND (SELECT COUNT(*) FROM dm_members c WHERE c.channel_id = a.channel_id) = 2 LIMIT 1",
    ).bind(&auth.id).bind(&req.recipient_id).fetch_optional(&state.db).await?;
    let cid = match existing {
        Some(c) => c,
        None => {
            let c = new_id();
            sqlx::query("INSERT INTO channels (id, guild_id, kind, created_at) VALUES (?, NULL, 'dm', ?)")
                .bind(&c).bind(now_ms()).execute(&state.db).await?;
            for u in [&auth.id, &req.recipient_id] {
                sqlx::query("INSERT INTO dm_members (channel_id, user_id) VALUES (?,?)").bind(&c).bind(u).execute(&state.db).await?;
            }
            c
        }
    };
    let payload = dm_payload(&state, &cid).await?;
    state.hub.send_users(&[auth.id.clone(), req.recipient_id.clone()], "CHANNEL_CREATE", &payload);
    Ok(Json(payload))
}

pub async fn dm_payload(state: &Shared, cid: &str) -> ApiResult<Value> {
    let ch = load_channel(&state.db, cid).await?;
    let ids: Vec<String> = sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ?")
        .bind(cid).fetch_all(&state.db).await?;
    let users = load_users(&state.db, &ids).await?;
    let mut v = serde_json::to_value(&ch).unwrap();
    v["recipients"] = json!(users.values().collect::<Vec<_>>());
    if ch.kind == "party" {
        let (owner, unsaved): (Option<String>, bool) = sqlx::query_as("SELECT owner_id, unsaved FROM channels WHERE id = ?").bind(cid).fetch_one(&state.db).await?;
        v["owner_id"] = json!(owner);
        // made by adding someone to a call, and not kept yet (see voice::add_to_call)
        v["unsaved"] = json!(unsaved);
    }
    Ok(v)
}

/// Kid accounts can be stopped from deleting messages (so parents still see them).
pub async fn kid_may_delete(state: &Shared, auth: &AuthUser) -> ApiResult<()> {
    if auth.is_kid && !crate::kids::settings(state, &auth.id).await.can_delete {
        return Err(AppError::forbidden_msg("Ask a parent if you need something deleted."));
    }
    Ok(())
}

// ---------- clearing messages ----------

#[derive(Deserialize)]
pub struct BulkDelete {
    pub ids: Vec<String>,
}

async fn emit_bulk(state: &Shared, ch: &Channel, ids: &[String]) {
    if !ids.is_empty() {
        state.emit_channel(ch, "MESSAGE_DELETE_BULK", &json!({ "channel_id": ch.id, "ids": ids })).await;
    }
}

/// Delete several messages at once. Your own always; anyone's with Manage Messages.
pub async fn bulk_delete(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(req): Json<BulkDelete>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    let p = require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    kid_may_delete(&state, &auth).await?;
    if req.ids.len() > 500 {
        return Err(AppError::bad("up to 500 at a time"));
    }
    let mut done = vec![];
    let mut whose = vec![];
    for id in req.ids {
        let author: Option<String> = sqlx::query_scalar("SELECT author_id FROM messages WHERE id = ? AND channel_id = ?").bind(&id).bind(&cid).fetch_optional(&state.db).await?;
        let Some(author) = author else { continue };
        if author != auth.id && p & perms::MANAGE_MESSAGES == 0 {
            return Err(AppError::forbidden_msg("you can only delete other people's messages with Manage Messages"));
        }
        sqlx::query("DELETE FROM messages WHERE id = ?").bind(&id).execute(&state.db).await?;
        done.push(id);
        whose.push(author);
    }
    emit_bulk(&state, &ch, &done).await;
    log_deleted(&state, &auth.id, &ch, &whose).await;
    Ok(Json(json!({ "deleted": done.len() })))
}

/// Wipe a channel. Server channels: needs Manage Server. Your DM with the AI: you can clear it.
pub async fn clear_channel(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    match &ch.guild_id {
        Some(g) => {
            perms::require_guild(&state.db, g, &auth.id, perms::MANAGE_GUILD).await?;
        }
        None => {
            require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
            let with_bot: Option<i64> = sqlx::query_scalar("SELECT 1 FROM dm_members WHERE channel_id = ? AND user_id = ?").bind(&cid).bind(&state.bot_id).fetch_optional(&state.db).await?;
            if with_bot.is_none() {
                return Err(AppError::forbidden_msg("only conversations with the AI can be cleared"));
            }
            kid_may_delete(&state, &auth).await?;
        }
    }
    let n = sqlx::query("DELETE FROM messages WHERE channel_id = ?").bind(&cid).execute(&state.db).await?.rows_affected();
    state.emit_channel(&ch, "CHANNEL_CLEARED", &json!({ "channel_id": cid })).await;
    if ch.guild_id.is_some() && n > 0 {
        Line::by(&auth.id, "messages", "Cleared {space}: deleted all {n}").act("delete").count(n as usize).space(&ch).save(&state).await;
    }
    Ok(Json(json!({ "deleted": n })))
}

/// Remove everything one person wrote in a server (needs Manage Server).
pub async fn delete_user_messages(State(state): State<Shared>, auth: AuthUser, Path((gid, uid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    perms::require_guild(&state.db, &gid, &auth.id, perms::MANAGE_GUILD).await?;
    let mut total = 0;
    for ch in crate::models::load_channels(&state.db, &gid).await? {
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM messages WHERE channel_id = ? AND author_id = ?").bind(&ch.id).bind(&uid).fetch_all(&state.db).await?;
        if ids.is_empty() {
            continue;
        }
        sqlx::query("DELETE FROM messages WHERE channel_id = ? AND author_id = ?").bind(&ch.id).bind(&uid).execute(&state.db).await?;
        total += ids.len();
        emit_bulk(&state, &ch, &ids).await;
    }
    if total > 0 && uid != auth.id {
        Line::by(&auth.id, "messages", "Deleted everything {target} wrote ({n})").act("delete").count(total).target(&uid).guild(&gid).save(&state).await;
    }
    Ok(Json(json!({ "deleted": total })))
}

/// Auto-delete: called by the janitor. Returns how many messages were removed.
pub async fn apply_retention(state: &Shared) -> u64 {
    let chans: Vec<(String, i64)> = sqlx::query_as("SELECT id, retention_days FROM channels WHERE retention_days IS NOT NULL AND retention_days > 0")
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
    let mut n = 0;
    for (cid, days) in chans {
        let cutoff = now_ms() - days * 86_400_000;
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM messages WHERE channel_id = ? AND created_at < ? LIMIT 2000").bind(&cid).bind(cutoff).fetch_all(&state.db).await.unwrap_or_default();
        if ids.is_empty() {
            continue;
        }
        let _ = sqlx::query("DELETE FROM messages WHERE channel_id = ? AND created_at < ?").bind(&cid).bind(cutoff).execute(&state.db).await;
        n += ids.len() as u64;
        if let Ok(ch) = load_channel(&state.db, &cid).await {
            emit_bulk(state, &ch, &ids).await;
        }
    }
    n
}

/// "Got it" on an urgent voice message, or "listened" on a voicemail: everyone in the chat
/// sees who has heard it.
pub async fn ack_voice(State(state): State<Shared>, auth: AuthUser, Path((cid, mid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    require_channel(&state.db, &ch, &auth.id, perms::VIEW).await?;
    let kind: Option<(bool, bool, bool)> = sqlx::query_as("SELECT v.urgent, v.voicemail, v.walkie FROM voice_notes v JOIN messages m ON m.id = v.message_id WHERE v.message_id = ? AND m.channel_id = ?")
        .bind(&mid).bind(&cid).fetch_optional(&state.db).await?;
    if let Some((.., true)) = kind {
        crate::walkie::became(&state, &ch, &auth.id, &mid, "heard", false).await?;
        return Ok(Json(serde_json::to_value(load_message(&state.db, &mid).await?).unwrap()));
    }
    if !matches!(kind, Some((true, ..)) | Some((_, true, _))) {
        return Err(AppError::bad("not an urgent voice message or a voicemail"));
    }
    sqlx::query("INSERT OR IGNORE INTO voice_acks (message_id, user_id, at) VALUES (?,?,?)").bind(&mid).bind(&auth.id).bind(now_ms()).execute(&state.db).await?;
    let msg = load_message(&state.db, &mid).await?;
    state.emit_channel(&ch, "MESSAGE_UPDATE", &msg).await;
    crate::pushes::urgent_done(&auth.id, &mid);
    if !crate::restrict::sees_message(&state.db, &ch, &auth.id, &mid).await {
        return Ok(Json(json!({ "ok": true })));
    }
    Ok(Json(serde_json::to_value(&msg).unwrap()))
}

/// Your voicemail: what people left you when you didn't answer, newest first.
/// Take a voicemail out of your Voicemail list (it stays in your chat with them: it's their
/// message). Counts as heard.
pub async fn remove_voicemail(State(state): State<Shared>, auth: AuthUser, Path(mid): Path<String>) -> ApiResult<Json<Value>> {
    let ok: Option<String> = sqlx::query_scalar(
        "SELECT m.id FROM messages m JOIN voice_notes v ON v.message_id = m.id JOIN dm_members d ON d.channel_id = m.channel_id WHERE m.id = ? AND (v.voicemail = 1 OR v.walkie = 1) AND d.user_id = ?",
    )
    .bind(&mid)
    .bind(&auth.id)
    .fetch_optional(&state.db)
    .await?;
    if ok.is_none() {
        return Err(AppError::not_found());
    }
    sqlx::query("INSERT OR IGNORE INTO voicemail_removed (message_id, user_id) VALUES (?, ?)").bind(&mid).bind(&auth.id).execute(&state.db).await?;
    sqlx::query("INSERT OR IGNORE INTO voice_acks (message_id, user_id, at) VALUES (?, ?, ?)").bind(&mid).bind(&auth.id).bind(now_ms()).execute(&state.db).await?;
    Ok(Json(json!({ "removed": true })))
}

pub async fn voicemail(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let rows = sqlx::query_as::<_, crate::models::MessageRow>(&format!(
        "SELECT {} FROM messages WHERE id IN (SELECT v.message_id FROM voice_notes v JOIN messages m ON m.id = v.message_id JOIN dm_members d ON d.channel_id = m.channel_id \
         LEFT JOIN walkie_to w ON w.message_id = v.message_id AND w.user_id = d.user_id \
         WHERE ((v.voicemail = 1 AND ?) OR (v.walkie = 1 AND w.live = 0 AND ?)) AND d.user_id = ? AND m.author_id != ? \
         AND NOT EXISTS (SELECT 1 FROM voicemail_removed r WHERE r.message_id = v.message_id AND r.user_id = d.user_id)) ORDER BY id DESC LIMIT 200",
        crate::models::MSG_COLS.split(", ").map(|c| c.to_string()).collect::<Vec<_>>().join(", ")
    ))
    .bind(crate::features::now().calls())
    .bind(crate::walkie::on())
    .bind(&auth.id)
    .bind(&auth.id)
    .fetch_all(&state.db)
    .await?;
    let mut seen = vec![];
    for r in rows {
        if crate::restrict::is(&auth.id) || crate::features::kind_off("dm").is_some() || crate::features::kind_off("party").is_some() {
            let ch = load_channel(&state.db, &r.channel_id).await?;
            if !perms::sees_space(&state.db, &ch, &auth.id).await || !crate::restrict::sees_message(&state.db, &ch, &auth.id, &r.id).await {
                continue;
            }
        }
        seen.push(r);
    }
    let msgs = crate::models::hydrate_messages(&state.db, seen).await?;
    Ok(Json(serde_json::to_value(msgs).unwrap()))
}
