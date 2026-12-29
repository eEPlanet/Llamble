//! Help → Contact support: eE Planet's official help desk, in every Llamble and on Llamble Play.
//! The person writes to it here and this Llamble passes it to the Llamble Store, signed with its
//! own key like a bug report (bugs.rs), whether or not it's linked. Answers come back the same way.
//!
//!   GET  /api/support              {items: the person's conversations, topics, help_url, linked}
//!   POST /api/support              {topic, subject, text, client, nonce} -> the conversation
//!   GET  /api/support/{n}          one conversation with its messages
//!   POST /api/support/{n}          {text, nonce}: write again (opens it again if closed)
//!   POST /api/support/{n}/close
//!
//! The store gets: what they wrote, the app's and server's versions, the opaque reporter ID, and,
//! only if they linked their own store account here, that link (so the help desk can look at the
//! right purchases). No words are kept on this server, but they do pass through it: the form says
//! so, and gives the store's own Help page for private things. Kid accounts can't use it.
//!
//! Every few minutes, while someone waits for an answer, this server asks the store which
//! conversations were answered, and tells the person in their notifications.

use crate::error::{ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

/// (id, name): the store's topics (its tickets.rs).
const TOPICS: [(&str, &str); 6] = [
    ("signin", "Signing in or my Llamble account"),
    ("purchase", "A purchase, refund, key or gift"),
    ("seats", "Seats and lending"),
    ("item", "A game, app or space I got"),
    ("llamble", "Setting up or using Llamble"),
    ("other", "Something else"),
];

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS support_tickets (
    number INTEGER PRIMARY KEY,    -- the store's ticket number (its words stay there)
    user_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    answered_at INTEGER NOT NULL DEFAULT 0
);
"#,
    )
    .execute(&state.db)
    .await;
    let state = state.clone();
    let every = std::env::var("LLAMBLE_SUPPORT_POLL_S").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|n| *n >= 1).unwrap_or(300);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(every));
        loop {
            tick.tick().await;
            poll(&state).await;
        }
    });
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/support", get(list).post(open))
        .route("/api/support/{n}", get(view).post(reply))
        .route("/api/support/{n}/close", post(close))
}

/// One signed request to the store's help desk.
async fn ask(state: &Shared, member: Option<String>, mut body: Value) -> ApiResult<Value> {
    let gone = || AppError(StatusCode::BAD_GATEWAY, "Couldn't reach the help desk. Check this Llamble instance's internet connection and try again.".into());
    let me = crate::identity::get(state).await;
    body["at"] = json!(crate::error::now_ms() / 1000);
    let bytes = serde_json::to_vec(&body).map_err(|_| AppError::bad("Couldn't write the message"))?;
    let mut req = crate::games::store::http().post(format!("{}/api/llamble/support", crate::games::store::store_url())).header("Content-Type", "application/json").timeout(std::time::Duration::from_secs(20));
    for (k, v) in crate::bugs::signed(me, "llamble-support", &bytes) {
        req = req.header(k, v);
    }
    if let Some(t) = member {
        req = req.bearer_auth(t);
    }
    let res = req.body(bytes).send().await.map_err(|_| gone())?;
    let code = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if code.is_success() && v.is_object() {
        return Ok(v);
    }
    match (v["error"].as_str(), code) {
        // the store's own words for things the person can act on (never its 401: that would
        // look like being signed out here)
        (Some(e), StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::TOO_MANY_REQUESTS) => Err(AppError(code, e.into())),
        (Some(e), _) => Err(AppError(StatusCode::BAD_GATEWAY, e.into())),
        _ => Err(gone()),
    }
}

/// The person, as the store knows them. Kid accounts are turned away.
async fn reporter(state: &Shared, auth: &AuthUser) -> ApiResult<String> {
    if auth.is_kid {
        return Err(AppError(StatusCode::FORBIDDEN, "Ask your parent to write to the help desk for you".into()));
    }
    Ok(crate::bugs::reporter_id(&crate::identity::get(state).await.id, &auth.id))
}

/// Keeps the number and where it stands, and marks the answer as seen.
async fn seen(state: &Shared, auth: &AuthUser, t: &Value) {
    let Some(n) = t["number"].as_i64() else { return };
    let _ = sqlx::query("INSERT INTO support_tickets (number, user_id, status, answered_at) VALUES (?, ?, ?, ?) ON CONFLICT(number) DO UPDATE SET status = excluded.status, answered_at = MAX(answered_at, excluded.answered_at) WHERE user_id = excluded.user_id")
        .bind(n)
        .bind(&auth.id)
        .bind(t["status"].as_str().unwrap_or("open"))
        .bind(t["answered_at"].as_i64().unwrap_or(0))
        .execute(&state.db)
        .await;
    crate::api::notifications::read_ref(state, &auth.id, &format!("support:{n}")).await;
}

async fn list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let r = reporter(&state, &auth).await?;
    // nothing asked yet: no need to bother the store
    let any: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM support_tickets WHERE user_id = ?").bind(&auth.id).fetch_one(&state.db).await?;
    let (items, error) = if any == 0 {
        (json!([]), None)
    } else {
        match ask(&state, None, json!({ "op": "list", "reporter": r })).await {
            Ok(v) => (v["items"].clone(), None),
            Err(e) => (json!([]), Some(e.1)),
        }
    };
    Ok(Json(json!({
        "items": items, "error": error,
        "topics": TOPICS.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
        "help_url": format!("{}/help", crate::games::store::store_url()),
        "linked": crate::games::account::member_token(&state, &auth.id).await.is_some(),
    })))
}

#[derive(Deserialize)]
struct NewReq {
    topic: String,
    subject: String,
    text: String,
    #[serde(default)]
    client: crate::bugs::Client,
    #[serde(default)]
    nonce: String,
}

fn clip(s: &str, n: usize) -> String {
    s.trim().chars().take(n).collect()
}

async fn open(State(state): State<Shared>, auth: AuthUser, Json(q): Json<NewReq>) -> ApiResult<Json<Value>> {
    let r = reporter(&state, &auth).await?;
    let mut versions = json!({ "server": crate::config::server_version(), "app": clip(&q.client.app, 40), "platform": clip(&q.client.platform, 40) });
    if crate::play::on() {
        versions["on"] = json!("Llamble Play");
    }
    let member = crate::games::account::member_token(&state, &auth.id).await;
    let t = ask(&state, member, json!({ "op": "open", "reporter": r, "topic": q.topic, "subject": q.subject, "text": q.text, "versions": versions, "nonce": clip(&q.nonce, 80) })).await?;
    seen(&state, &auth, &t).await;
    Ok(Json(t))
}

async fn view(State(state): State<Shared>, auth: AuthUser, Path(n): Path<i64>) -> ApiResult<Json<Value>> {
    let r = reporter(&state, &auth).await?;
    let t = ask(&state, None, json!({ "op": "view", "reporter": r, "number": n })).await?;
    seen(&state, &auth, &t).await;
    Ok(Json(t))
}

#[derive(Deserialize)]
struct ReplyReq {
    text: String,
    #[serde(default)]
    nonce: String,
}

async fn reply(State(state): State<Shared>, auth: AuthUser, Path(n): Path<i64>, Json(q): Json<ReplyReq>) -> ApiResult<Json<Value>> {
    let r = reporter(&state, &auth).await?;
    let t = ask(&state, None, json!({ "op": "reply", "reporter": r, "number": n, "text": q.text, "nonce": clip(&q.nonce, 80) })).await?;
    seen(&state, &auth, &t).await;
    Ok(Json(t))
}

async fn close(State(state): State<Shared>, auth: AuthUser, Path(n): Path<i64>) -> ApiResult<Json<Value>> {
    let r = reporter(&state, &auth).await?;
    let t = ask(&state, None, json!({ "op": "close", "reporter": r, "number": n })).await?;
    seen(&state, &auth, &t).await;
    Ok(Json(t))
}

/// Which conversations were answered since we last looked; tells each person once per answer.
async fn poll(state: &Shared) {
    let open: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM support_tickets WHERE status != 'closed'").fetch_one(&state.db).await.unwrap_or(0);
    if open == 0 {
        return;
    }
    let Ok(v) = ask(state, None, json!({ "op": "updates" })).await else { return };
    for it in v["items"].as_array().into_iter().flatten() {
        let (Some(n), at) = (it["number"].as_i64(), it["answered_at"].as_i64().unwrap_or(0)) else { continue };
        let row: Option<(String, i64)> = sqlx::query_as("SELECT user_id, answered_at FROM support_tickets WHERE number = ?").bind(n).fetch_optional(&state.db).await.ok().flatten();
        let Some((user, had)) = row else { continue };
        let _ = sqlx::query("UPDATE support_tickets SET status = ?, answered_at = MAX(answered_at, ?) WHERE number = ?").bind(it["status"].as_str().unwrap_or("open")).bind(at).bind(n).execute(&state.db).await;
        if at > had {
            crate::api::notifications::notify_once(state, &user, "support_answer", &format!("support:{n}"), json!({ "number": n })).await;
        }
    }
}
