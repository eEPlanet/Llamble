//! Talk: the two lists behind the Talk button, and who has a Walkie screen open.
//!
//!  - Quick dial is yours to arrange: people you put there, and your parties (until you take
//!    one off). What you pin
//!    stays in your order; the rest sorts by how much you use it.
//!  - Inbox is every DM and party with something in it, and what in it is waiting for you.
//!  - The Walkie screen asks who's there and for the last things said.
use crate::error::{now_ms, ApiResult, AppError};
use crate::models::{load_channel, MessageRow, MSG_COLS};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub async fn migrate(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS quick_dial (
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            target TEXT NOT NULL,
            on_dial INTEGER NOT NULL DEFAULT 0,
            pinned INTEGER,
            uses INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (user_id, target)
        );
        -- whose list has been started from the DMs they already had
        CREATE TABLE IF NOT EXISTS list_prefs (
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            list TEXT NOT NULL,
            data TEXT NOT NULL,
            PRIMARY KEY (user_id, list)
        );
        CREATE TABLE IF NOT EXISTS quick_dial_started (
            user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE
        );",
    )
    .execute(pool)
    .await?;
    // your parties are on quick dial unless you took them off
    crate::db::add_column(pool, "quick_dial", "hidden", "INTEGER NOT NULL DEFAULT 0").await?;
    Ok(())
}

/// The first time: everyone they already have a DM with is on it (what Direct listed), so
/// nobody disappears.
async fn start(state: &Shared, uid: &str) -> ApiResult<()> {
    let new = sqlx::query("INSERT OR IGNORE INTO quick_dial_started (user_id) VALUES (?)").bind(uid).execute(&state.db).await?;
    if new.rows_affected() == 1 {
        sqlx::query(
            "INSERT OR IGNORE INTO quick_dial (user_id, target, on_dial) SELECT ?1, o.user_id, 1 FROM channels c
             JOIN dm_members me ON me.channel_id = c.id AND me.user_id = ?1
             JOIN dm_members o ON o.channel_id = c.id AND o.user_id != ?1
             WHERE c.kind = 'dm' AND o.user_id != ?2",
        )
        .bind(uid)
        .bind(&state.bot_id)
        .execute(&state.db)
        .await?;
    }
    Ok(())
}

async fn list(state: &Shared, uid: &str) -> ApiResult<Value> {
    let rows: Vec<(String, bool, Option<i64>, i64, bool)> = sqlx::query_as("SELECT target, on_dial, pinned, uses, hidden FROM quick_dial WHERE user_id = ?").bind(uid).fetch_all(&state.db).await?;
    let dial: Vec<Value> = rows.into_iter().map(|(id, on, pinned, uses, off)| json!({ "id": id, "on": on, "pinned": pinned, "uses": uses, "off": off })).collect();
    Ok(json!({ "dial": dial }))
}

/// GET /api/talk
pub async fn get(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    start(&state, &auth.id).await?;
    Ok(Json(list(&state, &auth.id).await?))
}

async fn is_party_of(state: &Shared, uid: &str, target: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM channels c JOIN dm_members d ON d.channel_id = c.id WHERE c.id = ? AND c.kind = 'party' AND d.user_id = ?")
        .bind(target)
        .bind(uid)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0)
        > 0
}

/// A person (not yourself) or one of your parties. Says which.
async fn target_ok(state: &Shared, uid: &str, target: &str) -> ApiResult<bool> {
    if is_party_of(state, uid, target).await {
        return Ok(true);
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE id = ?").bind(target).fetch_one(&state.db).await?;
    if n == 0 || target == uid {
        return Err(AppError::not_found());
    }
    Ok(false)
}

async fn row(state: &Shared, uid: &str, target: &str) -> ApiResult<()> {
    sqlx::query("INSERT OR IGNORE INTO quick_dial (user_id, target) VALUES (?, ?)").bind(uid).bind(target).execute(&state.db).await?;
    Ok(())
}

/// Your other devices show the same list.
async fn tell(state: &Shared, uid: &str) -> ApiResult<Json<Value>> {
    let v = list(state, uid).await?;
    state.hub.send_user(uid, "TALK_UPDATE", &v);
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Change {
    pub on: Option<bool>,
    pub pinned: Option<bool>,
}

/// PUT /api/talk/dial/{target} — put someone on quick dial or take them off; pin or unpin.
pub async fn set(State(state): State<Shared>, auth: AuthUser, Path(target): Path<String>, Json(r): Json<Change>) -> ApiResult<Json<Value>> {
    start(&state, &auth.id).await?;
    target_ok(&state, &auth.id, &target).await?;
    row(&state, &auth.id, &target).await?;
    if let Some(on) = r.on {
        // off the list is also off the pins
        sqlx::query("UPDATE quick_dial SET on_dial = ?1, hidden = NOT ?1, pinned = CASE WHEN ?1 THEN pinned ELSE NULL END WHERE user_id = ?2 AND target = ?3").bind(on).bind(&auth.id).bind(&target).execute(&state.db).await?;
    }
    match r.pinned {
        // pinned goes to the end, and stays where it is from then on
        Some(true) => {
            sqlx::query("UPDATE quick_dial SET on_dial = 1, hidden = 0, pinned = COALESCE(pinned, (SELECT COALESCE(MAX(pinned), 0) + 1 FROM quick_dial WHERE user_id = ?1)) WHERE user_id = ?1 AND target = ?2")
                .bind(&auth.id)
                .bind(&target)
                .execute(&state.db)
                .await?;
        }
        Some(false) => {
            sqlx::query("UPDATE quick_dial SET pinned = NULL WHERE user_id = ? AND target = ?").bind(&auth.id).bind(&target).execute(&state.db).await?;
        }
        None => {}
    }
    tell(&state, &auth.id).await
}

#[derive(Deserialize)]
pub struct Order {
    pub ids: Vec<String>,
}

/// PUT /api/talk/pins — the pinned ones, in the order you want them.
pub async fn order(State(state): State<Shared>, auth: AuthUser, Json(r): Json<Order>) -> ApiResult<Json<Value>> {
    if r.ids.len() > 500 {
        return Err(AppError::bad("too many"));
    }
    for (i, id) in r.ids.iter().enumerate() {
        sqlx::query("UPDATE quick_dial SET pinned = ? WHERE user_id = ? AND target = ? AND pinned IS NOT NULL").bind(i as i64 + 1).bind(&auth.id).bind(id).execute(&state.db).await?;
    }
    tell(&state, &auth.id).await
}

/// POST /api/talk/dial/{target}/used — you messaged, walkied or called them from the list.
pub async fn used(State(state): State<Shared>, auth: AuthUser, Path(target): Path<String>) -> ApiResult<Json<Value>> {
    target_ok(&state, &auth.id, &target).await?;
    row(&state, &auth.id, &target).await?;
    sqlx::query("UPDATE quick_dial SET uses = uses + 1 WHERE user_id = ? AND target = ?").bind(&auth.id).bind(&target).execute(&state.db).await?;
    // (no news to your other devices: a list must not reorder under your thumb)
    Ok(Json(json!({ "ok": true })))
}

// ------------------------------------------------------------------ how your lists are arranged

/// The three lists you can arrange: Friends → People, Friends → Parties, and quick dial.
const LISTS: [&str; 3] = ["friends", "parties", "dial"];
const SORTS: [&str; 4] = ["custom", "name", "used", "online"];

/// What one list remembers. (Quick dial's pins are on quick_dial itself, and a friend's pin is
/// the old favorite mark: `pins` here is only their order, and for parties which ones.)
#[derive(Default, serde::Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Prefs {
    pins: Vec<String>,
    order: Vec<String>,
    sort_pins: Option<String>,
    sort_rest: Option<String>,
}

#[derive(Deserialize)]
pub struct PrefsChange {
    pins: Option<Vec<String>>,
    order: Option<Vec<String>>,
    sort_pins: Option<String>,
    sort_rest: Option<String>,
}

async fn all_prefs(state: &Shared, uid: &str) -> ApiResult<Value> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT list, data FROM list_prefs WHERE user_id = ?").bind(uid).fetch_all(&state.db).await?;
    let mut by: HashMap<String, Prefs> = rows.into_iter().map(|(l, d)| (l, serde_json::from_str(&d).unwrap_or_default())).collect();
    Ok(json!(LISTS.iter().map(|l| (*l, by.remove(*l).unwrap_or_default())).collect::<HashMap<_, _>>()))
}

/// GET /api/lists
pub async fn lists(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(all_prefs(&state, &auth.id).await?))
}

/// PUT /api/lists/{list} — change only what's sent.
pub async fn arrange(State(state): State<Shared>, auth: AuthUser, Path(list): Path<String>, Json(r): Json<PrefsChange>) -> ApiResult<Json<Value>> {
    if !LISTS.contains(&list.as_str()) {
        return Err(AppError::not_found());
    }
    for ids in [&r.pins, &r.order].into_iter().flatten() {
        if ids.len() > 2000 || ids.iter().any(|i| i.len() > 40) {
            return Err(AppError::bad("too many"));
        }
    }
    if [&r.sort_pins, &r.sort_rest].into_iter().flatten().any(|s| !SORTS.contains(&s.as_str())) {
        return Err(AppError::bad("no such order"));
    }
    let old: Option<String> = sqlx::query_scalar("SELECT data FROM list_prefs WHERE user_id = ? AND list = ?").bind(&auth.id).bind(&list).fetch_optional(&state.db).await?;
    let mut p: Prefs = old.and_then(|d| serde_json::from_str(&d).ok()).unwrap_or_default();
    p.pins = r.pins.unwrap_or(p.pins);
    p.order = r.order.unwrap_or(p.order);
    p.sort_pins = r.sort_pins.or(p.sort_pins);
    p.sort_rest = r.sort_rest.or(p.sort_rest);
    sqlx::query("INSERT INTO list_prefs (user_id, list, data) VALUES (?1,?2,?3) ON CONFLICT(user_id, list) DO UPDATE SET data = ?3").bind(&auth.id).bind(&list).bind(serde_json::to_string(&p).unwrap_or_default()).execute(&state.db).await?;
    let v = all_prefs(&state, &auth.id).await?;
    state.hub.send_user(&auth.id, "LISTS_UPDATE", &v);
    Ok(Json(v))
}

// ------------------------------------------------------------------ inbox

#[derive(sqlx::FromRow)]
struct Last {
    id: String,
    author_id: String,
    content: String,
    created_at: i64,
    duration_ms: Option<i64>,
    walkie: Option<bool>,
    voicemail: Option<bool>,
    files: i64,
}

const LAST: &str = "SELECT m.id, m.author_id, substr(m.content, 1, 90) AS content, m.created_at, v.duration_ms, v.walkie, v.voicemail, \
    (SELECT COUNT(*) FROM message_attachments a WHERE a.message_id = m.id) AS files \
    FROM messages m LEFT JOIN voice_notes v ON v.message_id = m.id WHERE m.channel_id = ?1";

fn last_json(l: &Last) -> Value {
    let kind = match (l.walkie, l.voicemail) {
        (Some(true), _) => "walkie",
        (_, Some(true)) => "voicemail",
        (Some(_), _) => "voice",
        _ if l.content.is_empty() && l.files > 0 => "file",
        _ => "text",
    };
    json!({ "id": l.id, "author_id": l.author_id, "text": l.content, "at": l.created_at, "type": kind, "duration_ms": l.duration_ms })
}

/// GET /api/talk/inbox — every DM and party with something in it.
pub async fn inbox(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT c.id FROM channels c JOIN dm_members d ON d.channel_id = c.id WHERE d.user_id = ? AND c.kind IN ('dm','party')").bind(&auth.id).fetch_all(&state.db).await?;
    let walkie = crate::walkie::on();
    let calls = crate::features::now().calls();
    let mut out = vec![];
    for cid in ids {
        let ch = load_channel(&state.db, &cid).await?;
        if !crate::perms::sees_space(&state.db, &ch, &auth.id).await {
            continue;
        }
        let mut row = serde_json::Map::new();
        // the newest of anything, and the newest of each kind of recording
        for (key, only, shown) in [
            ("last", "", true),
            ("walkie", " AND v.walkie = 1", walkie),
            ("voicemail", " AND v.voicemail = 1 AND NOT EXISTS (SELECT 1 FROM voicemail_removed r WHERE r.message_id = m.id AND r.user_id = ?2)", calls),
            ("voice", " AND v.message_id IS NOT NULL AND v.voicemail = 0 AND COALESCE(v.walkie, 0) = 0", true),
        ] {
            if !shown {
                continue;
            }
            // what's turned off isn't listed, not even as the newest thing
            let hide = match (walkie, calls) {
                (true, true) => "",
                (false, true) => " AND COALESCE(v.walkie, 0) = 0",
                (true, false) => " AND COALESCE(v.voicemail, 0) = 0",
                (false, false) => " AND COALESCE(v.walkie, 0) = 0 AND COALESCE(v.voicemail, 0) = 0",
            };
            let sql = format!("{LAST}{only}{hide} ORDER BY m.id DESC LIMIT 1");
            let mut q = sqlx::query_as::<_, Last>(&sql).bind(&cid);
            if only.contains("?2") {
                q = q.bind(&auth.id);
            }
            if let Some(l) = q.fetch_optional(&state.db).await? {
                if crate::restrict::sees_message(&state.db, &ch, &auth.id, &l.id).await {
                    row.insert(key.into(), last_json(&l));
                }
            }
        }
        if !row.contains_key("last") {
            continue;
        }
        let new_walkie: i64 = if walkie {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM walkie_to w JOIN messages m ON m.id = w.message_id WHERE m.channel_id = ?1 AND w.user_id = ?2 AND w.state != 'heard' \
                 AND NOT EXISTS (SELECT 1 FROM voice_acks a WHERE a.message_id = w.message_id AND a.user_id = ?2) AND NOT EXISTS (SELECT 1 FROM voicemail_removed r WHERE r.message_id = w.message_id AND r.user_id = ?2)",
            )
            .bind(&cid)
            .bind(&auth.id)
            .fetch_one(&state.db)
            .await?
        } else {
            0
        };
        let new_voicemail: i64 = if calls {
            sqlx::query_scalar(
                "SELECT COUNT(*) FROM voice_notes v JOIN messages m ON m.id = v.message_id WHERE m.channel_id = ?1 AND v.voicemail = 1 AND m.author_id != ?2 \
                 AND NOT EXISTS (SELECT 1 FROM voice_acks a WHERE a.message_id = v.message_id AND a.user_id = ?2) AND NOT EXISTS (SELECT 1 FROM voicemail_removed r WHERE r.message_id = v.message_id AND r.user_id = ?2)",
            )
            .bind(&cid)
            .bind(&auth.id)
            .fetch_one(&state.db)
            .await?
        } else {
            0
        };
        row.insert("channel_id".into(), json!(cid));
        row.insert("new_walkie".into(), json!(new_walkie));
        row.insert("new_voicemail".into(), json!(new_voicemail));
        out.push(Value::Object(row));
    }
    Ok(Json(json!({ "inbox": out })))
}

// ------------------------------------------------------------------ the Walkie screen

/// who has which chat's Walkie screen open, and until when that still counts
static OPEN: LazyLock<Mutex<HashMap<(String, String), i64>>> = LazyLock::new(Default::default);
/// the screen asks every 8 seconds
const OPEN_MS: i64 = 20_000;

#[derive(Deserialize)]
pub struct Screen {
    /// I'm looking at it right now
    #[serde(default)]
    pub open: bool,
}

/// GET /api/talk/walkie/{cid} — the last things said here, and how many of the others have
/// this screen open. Nothing about who silenced whom.
pub async fn screen(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Query(q): Query<Screen>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await.map_err(|_| AppError::not_found())?;
    let members: Vec<String> = sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ?").bind(&cid).fetch_all(&state.db).await?;
    if !crate::walkie::on() || !["dm", "party"].contains(&ch.kind.as_str()) || !members.iter().any(|m| *m == auth.id) || !crate::perms::sees_space(&state.db, &ch, &auth.id).await {
        return Err(AppError::not_found());
    }
    let mut others = vec![];
    for m in members.iter().filter(|m| **m != auth.id) {
        if !crate::api::safety::blocked_either(&state, &auth.id, m).await {
            others.push(m.clone());
        }
    }
    let here: Vec<String> = {
        let now = now_ms();
        let mut open = OPEN.lock().unwrap();
        open.retain(|_, until| *until > now);
        if q.open {
            open.insert((auth.id.clone(), cid.clone()), now + OPEN_MS);
        }
        others.into_iter().filter(|m| open.contains_key(&(m.clone(), cid.clone()))).collect()
    };
    let cols = MSG_COLS.split(", ").collect::<Vec<_>>().join(", ");
    let rows = sqlx::query_as::<_, MessageRow>(&format!("SELECT {cols} FROM messages WHERE channel_id = ? AND id IN (SELECT message_id FROM voice_notes WHERE walkie = 1) ORDER BY id DESC LIMIT 20")).bind(&cid).fetch_all(&state.db).await?;
    let mut seen = vec![];
    for r in rows.into_iter().rev() {
        if crate::restrict::sees_message(&state.db, &ch, &auth.id, &r.id).await {
            seen.push(r);
        }
    }
    let history = crate::models::hydrate_messages(&state.db, seen).await?;
    let heard: Vec<String> = sqlx::query_scalar("SELECT a.message_id FROM voice_acks a JOIN messages m ON m.id = a.message_id WHERE m.channel_id = ? AND a.user_id = ?").bind(&cid).bind(&auth.id).fetch_all(&state.db).await?;
    Ok(Json(json!({ "history": history, "here": here, "heard": heard, "me": auth.id })))
}
