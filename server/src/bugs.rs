//! "Report a bug" and "Suggest an idea": the person writes it in any Llamble app (web, Windows,
//! Android), sees exactly what will be sent, and this Llamble sends it to the Llamble Store,
//! signed with this Llamble's own key (identity.rs). That works whether or not this Llamble is
//! linked to the store: the store checks the key, routes the report (eE Planet's queue, or a
//! game's studio) and sends back updates ("Received", "Being worked on", "Fixed in 1.4").
//!
//!   GET  /api/bugs/context   what the form needs: this Llamble's version, its games, areas
//!   POST /api/bugs/preview   {draft} -> {body}: the exact report that would be sent
//!   POST /api/bugs           {draft} -> {number}: send it
//!   GET  /api/bugs/mine      the person's reports with the store's latest update
//!   GET  /api/bugs/server    (admins) reports about "This Llamble server", from anyone here
//!
//! A draft: {kind: bug|idea, about: {kind: app|server|game|store, area?, game?: package id},
//!   title, what, expected?, steps?, client?: {app, platform, device}, logs?}
//! The server adds its own version and the game's version, and names the person only by an
//! opaque ID (a hash of this Llamble's ID and theirs), never their name or account.
//! The store's limit is 20 an hour per Llamble; here each person may send 5 an hour.

use crate::error::{new_id, now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const PER_HOUR: i64 = 5;

/// The areas of the Llamble app a report can be about (shown in the form, in this order).
pub const AREAS: [(&str, &str); 10] = [
    ("chat", "Chat and messages"),
    ("voice", "Voice and video calls"),
    ("shows", "Shows and streaming"),
    ("watch", "Watch parties"),
    ("games", "Game screens and lobbies"),
    ("apps", "Apps"),
    ("forums", "Forums"),
    ("settings", "Settings and account"),
    ("install", "Installing and updating the app"),
    ("other", "Something else"),
];

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS bug_reports (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    number INTEGER,                -- the store's report number
    kind TEXT NOT NULL,            -- bug | idea
    about TEXT NOT NULL,           -- app | server | game | store
    title TEXT NOT NULL,
    body TEXT NOT NULL,            -- exactly what was sent
    status TEXT NOT NULL DEFAULT 'new',
    update_text TEXT NOT NULL DEFAULT 'Received',
    fixed_in TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_bug_reports_user ON bug_reports(user_id, created_at);
"#,
    )
    .execute(&state.db)
    .await;
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/bugs", post(send))
        .route("/api/bugs/context", get(context))
        .route("/api/bugs/preview", post(preview))
        .route("/api/bugs/mine", get(mine))
        .route("/api/bugs/server", get(server_reports))
}

fn clip(s: &str, n: usize) -> String {
    s.trim().chars().take(n).collect()
}

/// The store only knows the person by this: stable for them on this Llamble, says nothing else.
pub(crate) fn reporter_id(llamble: &str, user: &str) -> String {
    let h = hex::encode(Sha256::digest(format!("llamble-reporter\n{llamble}\n{user}").as_bytes()));
    format!("r-{}", &h[..20])
}

/// This Llamble's games: package id, name, version, and its store slug if the store told us.
async fn games(state: &Shared) -> Vec<Value> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT id, version FROM game_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await.unwrap_or_default();
    let mut out = vec![];
    for (id, version) in rows {
        let Some(m) = crate::games::manifest_of(state, &id, &version).await else { continue };
        if crate::spaces::is_space(&m) {
            continue;
        }
        let name = m["store"]["title"].as_str().or(m["name"].as_str()).or(m["games"][0]["name"].as_str()).unwrap_or(&id).to_string();
        let slug: Option<String> = sqlx::query_scalar("SELECT slug FROM game_store_info WHERE package = ?").bind(&id).fetch_optional(&state.db).await.ok().flatten().filter(|s: &String| !s.is_empty());
        out.push(json!({ "package": id, "name": name, "version": version, "slug": slug }));
    }
    out
}

async fn context(State(state): State<Shared>, _auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!({
        "server_version": crate::config::server_version(),
        "linked": crate::games::store::linked(&state).await.is_some(),
        "games": games(&state).await,
        "areas": AREAS.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
        "per_hour": PER_HOUR,
    })))
}

#[derive(Deserialize, Default)]
pub struct About {
    pub kind: String,
    #[serde(default)]
    pub area: String,
    #[serde(default)]
    pub game: String,
}

#[derive(Deserialize, Default)]
pub struct Client {
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub device: String,
}

#[derive(Deserialize)]
pub struct Draft {
    pub kind: String,
    pub about: About,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub what: String,
    #[serde(default)]
    pub expected: String,
    #[serde(default)]
    pub steps: String,
    #[serde(default)]
    pub client: Client,
    #[serde(default)]
    pub logs: String,
}

/// The report exactly as the store gets it.
async fn build(state: &Shared, auth: &AuthUser, d: &Draft) -> ApiResult<Value> {
    if !matches!(d.kind.as_str(), "bug" | "idea") {
        return Err(AppError::bad("Pick a bug or an idea"));
    }
    if !matches!(d.about.kind.as_str(), "app" | "server" | "game" | "store") {
        return Err(AppError::bad("Pick what it's about"));
    }
    let (title, what) = (clip(&d.title, 200), clip(&d.what, 8000));
    if title.is_empty() || what.is_empty() {
        return Err(AppError::bad(if d.kind == "idea" { "Give your idea a title and say what it is" } else { "Give it a title and say what happened" }));
    }
    let mut about = json!({ "kind": d.about.kind });
    if d.about.kind == "app" {
        let area = AREAS.iter().find(|(id, _)| *id == d.about.area.trim()).map(|(id, _)| *id).unwrap_or("other");
        about["area"] = json!(area);
    }
    let mut versions = json!({
        "server": crate::config::server_version(),
        "app": clip(&d.client.app, 40),
        "platform": clip(&d.client.platform, 40),
        "device": clip(&d.client.device, 200),
    });
    if d.about.kind == "game" {
        let g = games(state).await.into_iter().find(|g| g["package"].as_str() == Some(d.about.game.trim()));
        let Some(g) = g else { return Err(AppError::bad("Pick one of this Llamble's games")) };
        about["game"] = g["slug"].as_str().map(|s| json!(s)).unwrap_or_else(|| g["package"].clone());
        about["game_version"] = g["version"].clone();
        about["game_name"] = g["name"].clone();
        versions["game"] = g["version"].clone();
    }
    let me = crate::identity::get(state).await;
    let mut body = json!({
        "kind": d.kind,
        "about": about,
        "title": title,
        "what": what,
        "versions": versions,
        "reporter": reporter_id(&me.id, &auth.id),
    });
    if d.kind == "bug" {
        body["expected"] = json!(clip(&d.expected, 4000));
        body["steps"] = json!(clip(&d.steps, 4000));
        let logs = clip(&d.logs, 65536);
        if !logs.is_empty() {
            body["logs"] = json!(logs);
        }
    }
    Ok(body)
}

async fn preview(State(state): State<Shared>, auth: AuthUser, Json(d): Json<Draft>) -> ApiResult<Json<Value>> {
    let body = build(&state, &auth, &d).await?;
    Ok(Json(json!({ "body": body, "to": crate::games::store::store_url() })))
}

/// The headers that prove the request comes from this Llamble.
pub(crate) fn signed(me: &crate::identity::Identity, what: &str, bytes: &[u8]) -> [(&'static str, String); 3] {
    let sig = me.sign(&format!("{what}\n{}\n{}", me.id, hex::encode(Sha256::digest(bytes))));
    [("X-Llamble-Id", me.id.clone()), ("X-Llamble-Key", me.public.clone()), ("X-Llamble-Signature", sig)]
}

async fn send(State(state): State<Shared>, auth: AuthUser, Json(d): Json<Draft>) -> ApiResult<Json<Value>> {
    let recent: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM bug_reports WHERE user_id = ? AND created_at > ?").bind(&auth.id).bind(now_ms() - 3_600_000).fetch_one(&state.db).await?;
    if recent >= PER_HOUR {
        return Err(AppError(axum::http::StatusCode::TOO_MANY_REQUESTS, format!("You've sent {PER_HOUR} reports in the last hour. Try again a bit later.")));
    }
    let body = build(&state, &auth, &d).await?;
    let bytes = serde_json::to_vec(&body).map_err(|_| AppError::bad("Couldn't write the report"))?;
    let me = crate::identity::get(&state).await;
    let mut req = crate::games::store::http().post(format!("{}/api/llamble/report", crate::games::store::store_url())).header("Content-Type", "application/json").timeout(std::time::Duration::from_secs(30));
    for (k, v) in signed(me, "llamble-report", &bytes) {
        req = req.header(k, v);
    }
    let res = req.body(bytes).send().await.map_err(|_| AppError(axum::http::StatusCode::BAD_GATEWAY, "Couldn't reach the Llamble Store. Check this Llamble's internet connection and try again.".into()))?;
    let code = res.status();
    let answer: Value = res.json().await.unwrap_or(Value::Null);
    if !code.is_success() {
        let msg = answer["error"].as_str().unwrap_or("The Llamble Store didn't take the report").to_string();
        let status = if code.as_u16() == 429 { axum::http::StatusCode::TOO_MANY_REQUESTS } else { axum::http::StatusCode::BAD_GATEWAY };
        let msg = if code.as_u16() == 404 && d.about.kind == "game" { "The Llamble Store doesn't know this game, so it can't pass the report on. Tell whoever made the game.".to_string() } else { msg };
        return Err(AppError(status, msg));
    }
    let number = answer["number"].as_i64();
    let t = now_ms();
    sqlx::query("INSERT INTO bug_reports (id, user_id, number, kind, about, title, body, status, update_text, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, 'new', ?, ?, ?)")
        .bind(new_id())
        .bind(&auth.id)
        .bind(number)
        .bind(&d.kind)
        .bind(&d.about.kind)
        .bind(body["title"].as_str().unwrap_or(""))
        .bind(body.to_string())
        .bind(answer["reporter_update"].as_str().unwrap_or("Received"))
        .bind(t)
        .bind(t)
        .execute(&state.db)
        .await?;
    if d.about.kind == "server" {
        let admins: Vec<String> = sqlx::query_scalar("SELECT id FROM users WHERE instance_role IN ('master', 'admin')").fetch_all(&state.db).await.unwrap_or_default();
        state.hub.send_users(&admins, "SERVER_BUG_REPORT", &json!({ "number": number, "title": body["title"] }));
    }
    Ok(Json(json!({ "number": number, "update": answer["reporter_update"].as_str().unwrap_or("Received") })))
}

/// Asks the store for the latest updates on this Llamble's reports (at most once a minute).
async fn refresh(state: &Shared) {
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let t = now_ms();
    if t - LAST.load(std::sync::atomic::Ordering::Relaxed) < 60_000 {
        return;
    }
    LAST.store(t, std::sync::atomic::Ordering::Relaxed);
    let me = crate::identity::get(state).await;
    let at = (t / 1000).to_string();
    let mut req = crate::games::store::http().get(format!("{}/api/llamble/reports", crate::games::store::store_url())).header("X-Llamble-Time", &at).timeout(std::time::Duration::from_secs(10));
    for (k, v) in signed(me, "llamble-reports", at.as_bytes()) {
        req = req.header(k, v);
    }
    let Ok(res) = req.send().await else { return };
    if !res.status().is_success() {
        return;
    }
    let Ok(v) = res.json::<Value>().await else { return };
    for it in v["items"].as_array().cloned().unwrap_or_default() {
        let Some(n) = it["number"].as_i64() else { continue };
        let _ = sqlx::query("UPDATE bug_reports SET status = ?, update_text = ?, fixed_in = ?, updated_at = ? WHERE number = ? AND (status != ? OR update_text != ?)")
            .bind(it["status"].as_str().unwrap_or("new"))
            .bind(it["update"].as_str().unwrap_or(""))
            .bind(it["fixed_in"].as_str())
            .bind(t)
            .bind(n)
            .bind(it["status"].as_str().unwrap_or("new"))
            .bind(it["update"].as_str().unwrap_or(""))
            .execute(&state.db)
            .await;
    }
}

fn row(r: (String, Option<i64>, String, String, String, String, String, Option<String>, i64, i64)) -> Value {
    let (id, number, kind, about, title, status, update, fixed_in, created, updated) = r;
    json!({ "id": id, "number": number, "kind": kind, "about": about, "title": title, "status": status, "update": update, "fixed_in": fixed_in, "created_at": created, "updated_at": updated })
}

async fn mine(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    refresh(&state).await;
    let rows: Vec<(String, Option<i64>, String, String, String, String, String, Option<String>, i64, i64)> = sqlx::query_as(
        "SELECT id, number, kind, about, title, status, update_text, fixed_in, created_at, updated_at FROM bug_reports WHERE user_id = ? ORDER BY created_at DESC LIMIT 100",
    )
    .bind(&auth.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "items": rows.into_iter().map(row).collect::<Vec<_>>() })))
}

/// Reports about this Llamble server itself, for its admins (they can often fix it here).
async fn server_reports(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    refresh(&state).await;
    let rows: Vec<(String, Option<i64>, String, String, String, String, String, Option<String>, i64, i64, String, String)> = sqlx::query_as(
        "SELECT b.id, b.number, b.kind, b.about, b.title, b.status, b.update_text, b.fixed_in, b.created_at, b.updated_at, b.body, COALESCE(u.display_name, 'Deleted User')
         FROM bug_reports b LEFT JOIN users u ON u.id = b.user_id WHERE b.about = 'server' ORDER BY b.created_at DESC LIMIT 100",
    )
    .fetch_all(&state.db)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, number, kind, about, title, status, update, fixed_in, created, updated, body, by)| {
            let b: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let mut v = row((id, number, kind, about, title, status, update, fixed_in, created, updated));
            v["by"] = json!(by);
            v["what"] = b["what"].clone();
            v["expected"] = b["expected"].clone();
            v["steps"] = b["steps"].clone();
            v
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reporter_is_opaque_and_stable() {
        let a = reporter_id("llamble1", "user1");
        assert_eq!(a, reporter_id("llamble1", "user1"));
        assert_ne!(a, reporter_id("llamble2", "user1"));
        assert!(a.starts_with("r-") && a.len() == 22 && !a.contains("user1"));
    }
}
