//! The app gateway for standalone phone apps (APP_PROTOCOL section 8), at
//! `/apps/<app id>/gw/`. A phone app runs the same screens in its own web view; Llamble itself
//! never opens on the phone. The person signs in once (password for adults, or a code someone
//! approves in My Settings → Devices: themselves, or a guardian for their kid), and the phone
//! keeps a device token. Tokens are per device and per app: they only work on that app's
//! gateway (never Llamble's own API), are stored hashed, show in Devices (guardians see their
//! kids'), and stop working the moment they're removed (401 `signed_out`). Every call is checked
//! again (still a member, kid rules, rating, license) and goes to the app exactly like a call
//! from the frame, with `door: "standalone"`. All replies carry CORS headers; plain http works
//! (a Llamble on a home network may have no HTTPS).

use super::{access, bridge, places};
use crate::error::{new_id, now_ms, random_token, sha256_hex, ApiResult, AppError};
use crate::state::{AuthUser, ClientIp, Shared};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

/// How long a sign-in code works.
pub const CODE_SECS: i64 = 600;
const CODE_CHARS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

fn code_secs() -> i64 {
    std::env::var("LLAMBLE_APP_CODE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(CODE_SECS)
}

#[derive(Clone)]
struct Code {
    app: String,
    poll_hash: String,
    device: String,
    status: &'static str,
    person: Option<String>,
    approved_by: Option<String>,
    at: i64,
}

/// sign-in codes waiting (code -> its sign-in); short-lived, single use
static CODES: Lazy<DashMap<String, Code>> = Lazy::new(Default::default);

/// Open event streams: (app, person) -> (stream, device, sender; None ends the stream)
type Listener = (u64, String, UnboundedSender<Option<String>>);
static LISTENERS: Lazy<DashMap<(String, String), Vec<Listener>>> = Lazy::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Counts per key in a sliding window (sign-in codes started, wrong codes typed).
struct Limiter {
    hits: DashMap<String, Vec<i64>>,
}

impl Limiter {
    fn new() -> Self {
        Limiter { hits: DashMap::new() }
    }
    /// Count one more; false when there were already `max` in the window.
    fn hit(&self, key: &str, max: usize, window_ms: i64) -> bool {
        let now = now_ms();
        let mut v = self.hits.entry(key.to_string()).or_default();
        v.retain(|t| now - *t < window_ms);
        if v.len() >= max {
            return false;
        }
        v.push(now);
        true
    }
    fn blocked(&self, key: &str, max: usize, window_ms: i64) -> bool {
        let now = now_ms();
        self.hits.get(key).map(|v| v.iter().filter(|t| now - **t < window_ms).count() >= max).unwrap_or(false)
    }
}

static STARTS: Lazy<Limiter> = Lazy::new(Limiter::new);
static WRONG_CODES: Lazy<Limiter> = Lazy::new(Limiter::new);
static POLLS: Lazy<Limiter> = Lazy::new(Limiter::new);

pub fn new_code() -> String {
    use rand::Rng;
    let mut r = rand::thread_rng();
    (0..6).map(|_| CODE_CHARS[r.gen_range(0..CODE_CHARS.len())] as char).collect()
}

/// A code as people type it: letters and digits only, upper case.
pub fn clean_code(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).take(12).collect()
}

fn cors(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Authorization, Content-Type"));
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn reply(code: StatusCode, v: Value) -> Response {
    cors((code, Json(v)).into_response())
}

fn refused(code: StatusCode, err: &str, msg: &str) -> Response {
    reply(code, json!({ "ok": false, "error": { "code": err, "message": msg } }))
}

fn signed_out() -> Response {
    refused(StatusCode::UNAUTHORIZED, "signed_out", "Sign in again.")
}

fn bearer(headers: &HeaderMap, q: &HashMap<String, String>) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(|t| t.trim().to_string())
        .or_else(|| q.get("token").cloned())
        .filter(|t| !t.is_empty())
}

/// The device behind a token, for this app only: (device id, person).
async fn token_owner(state: &Shared, app: &str, token: &str) -> Option<(String, String)> {
    let r: Option<(String, String, i64)> = sqlx::query_as("SELECT id, user_id, last_used FROM app_devices WHERE token_hash = ? AND app = ?").bind(sha256_hex(token.as_bytes())).bind(app).fetch_optional(&state.db).await.ok().flatten();
    let (id, uid, last) = r?;
    let now = now_ms();
    if now - last > 60_000 {
        let _ = sqlx::query("UPDATE app_devices SET last_used = ? WHERE id = ?").bind(now).bind(&id).execute(&state.db).await;
    }
    Some((id, uid))
}

async fn new_token(state: &Shared, app: &str, uid: &str, device: &str, approved_by: Option<&str>) -> Result<String, sqlx::Error> {
    let token = format!("lla_{}", random_token(32));
    let now = now_ms();
    let device: String = device.chars().filter(|c| !c.is_control()).take(64).collect();
    sqlx::query("INSERT INTO app_devices (id, app, user_id, device, token_hash, created_at, last_used, approved_by) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(new_id())
        .bind(app)
        .bind(uid)
        .bind(if device.trim().is_empty() { "Phone".to_string() } else { device })
        .bind(sha256_hex(token.as_bytes()))
        .bind(now)
        .bind(now)
        .bind(approved_by)
        .execute(&state.db)
        .await?;
    // their Devices list changed (and their guardians')
    let mut who = vec![uid.to_string()];
    who.extend(crate::kids::guardians_of(state, uid).await);
    state.hub.send_users(&who, "APP_DEVICES", &json!({}));
    Ok(token)
}

#[derive(Deserialize, Default)]
struct SignIn {
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    device: String,
    #[serde(default)]
    poll: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    place: Option<String>,
}

/// Everything under `/apps/<app id>/gw/`. Like the SDK's fake host, refusals are `{ok: false,
/// error}` with 200; only a missing or removed token is 401 `signed_out`.
pub async fn handle(State(state): State<Shared>, ClientIp(ip): ClientIp, Path((app, path)): Path<(String, String)>, method: Method, headers: HeaderMap, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    if method == Method::OPTIONS {
        return cors(StatusCode::NO_CONTENT.into_response());
    }
    let Some((_, m)) = super::active(&state, &app).await else { return refused(StatusCode::NOT_FOUND, "not_found", "This app isn't on this Llamble.") };
    let path = path.trim_matches('/').to_string();
    if path == "upload" {
        if method != Method::POST {
            return refused(StatusCode::METHOD_NOT_ALLOWED, "bad_request", "POST");
        }
        let Some((_, uid)) = signed_in(&state, &app, &headers, &q).await else { return signed_out() };
        if let Err(r) = check(&state, &app, &m, &uid).await {
            return r;
        }
        return match bridge::save_upload(&state, &app, &uid, q.get("name").map(String::as_str).unwrap_or("upload"), q.get("mime").map(String::as_str).unwrap_or(""), &body).await {
            Ok(u) => reply(StatusCode::OK, json!({ "ok": true, "upload": u })),
            Err((code, msg)) => reply(StatusCode::OK, json!({ "ok": false, "error": { "code": code, "message": msg } })),
        };
    }
    if path == "events" {
        let Some((dev, uid)) = signed_in(&state, &app, &headers, &q).await else { return signed_out() };
        if let Err(r) = check(&state, &app, &m, &uid).await {
            return r;
        }
        return events(state, app, uid, dev).await;
    }
    if method != Method::POST {
        return refused(StatusCode::METHOD_NOT_ALLOWED, "bad_request", "POST");
    }
    let b: SignIn = if body.is_empty() { SignIn::default() } else { serde_json::from_slice(&body).unwrap_or_default() };
    match path.as_str() {
        "signin/password" => {
            if let Some(mins) = state.login_guard.blocked(&ip, &b.username) {
                return refused(StatusCode::TOO_MANY_REQUESTS, "limit", &format!("Too many wrong passwords. Try again in {mins} minute{}.", if mins == 1 { "" } else { "s" }));
            }
            let row: Option<(String, String, bool, bool)> = sqlx::query_as("SELECT id, password_hash, is_kid, is_bot FROM users WHERE username = ?").bind(b.username.trim()).fetch_optional(&state.db).await.ok().flatten();
            let (id, hash, kid, bot) = row.unwrap_or_else(|| (String::new(), "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$5Y1ZBvM6eN0m3e5dqK9H2bJm2w5u5bK5O6YqYV6m1sQ".into(), false, false));
            if !crate::api::auth::verify_password(b.password.clone(), hash).await || id.is_empty() || bot {
                state.login_guard.fail(&ip, &b.username);
                tracing::info!("failed app sign-in ({app}) for {:?} from {ip}", b.username.trim());
                return refused(StatusCode::OK, "refused", "Wrong username or password.");
            }
            state.login_guard.success(&ip, &b.username);
            if kid {
                return refused(StatusCode::OK, "refused", "Kids sign in with a code that a grown-up approves.");
            }
            if let Err((code, msg)) = access(&state, &app, &m, &id).await {
                return refused(StatusCode::OK, &code, &msg);
            }
            match new_token(&state, &app, &id, &b.device, None).await {
                Ok(t) => reply(StatusCode::OK, json!({ "ok": true, "token": t, "me": places::person(&state, &id).await })),
                Err(_) => refused(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Couldn't sign in. Try again."),
            }
        }
        "signin/code/start" => {
            if !STARTS.hit(&format!("{ip}"), 20, 10 * 60_000) {
                return refused(StatusCode::TOO_MANY_REQUESTS, "limit", "Too many codes. Wait a few minutes and try again.");
            }
            let now = now_ms();
            CODES.retain(|_, c| now - c.at < code_secs() * 1000 * 2);
            let mut code = new_code();
            while CODES.contains_key(&code) {
                code = new_code();
            }
            let poll = random_token(24);
            let device: String = b.device.chars().filter(|c| !c.is_control()).take(64).collect();
            CODES.insert(code.clone(), Code { app: app.clone(), poll_hash: sha256_hex(poll.as_bytes()), device: if device.trim().is_empty() { "Phone".into() } else { device }, status: "waiting", person: None, approved_by: None, at: now });
            reply(StatusCode::OK, json!({ "ok": true, "code": code, "poll": poll, "expires_in": code_secs() }))
        }
        "signin/code/poll" => {
            if !POLLS.hit(&format!("{ip}"), 600, 60_000) {
                return refused(StatusCode::TOO_MANY_REQUESTS, "limit", "Too many tries. Wait a moment.");
            }
            let h = sha256_hex(b.poll.as_bytes());
            let found = CODES.iter().find(|c| c.poll_hash == h && c.app == app).map(|c| (c.key().clone(), c.value().clone()));
            let Some((code, c)) = found else { return reply(StatusCode::OK, json!({ "ok": true, "status": "expired" })) };
            if now_ms() - c.at > code_secs() * 1000 {
                CODES.remove(&code);
                return reply(StatusCode::OK, json!({ "ok": true, "status": "expired" }));
            }
            if c.status != "approved" {
                return reply(StatusCode::OK, json!({ "ok": true, "status": "waiting" }));
            }
            // single use: the code is gone once its token is handed out
            if CODES.remove(&code).is_none() {
                return reply(StatusCode::OK, json!({ "ok": true, "status": "expired" }));
            }
            let uid = c.person.unwrap_or_default();
            if let Err((code, msg)) = access(&state, &app, &m, &uid).await {
                return refused(StatusCode::OK, &code, &msg);
            }
            match new_token(&state, &app, &uid, &c.device, c.approved_by.as_deref()).await {
                Ok(t) => reply(StatusCode::OK, json!({ "ok": true, "status": "approved", "token": t, "me": places::person(&state, &uid).await })),
                Err(_) => refused(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Couldn't sign in. Try again."),
            }
        }
        "hello" | "call" | "signout" => {
            let Some(tok) = bearer(&headers, &q) else { return signed_out() };
            let Some((dev, uid)) = token_owner(&state, &app, &tok).await else { return signed_out() };
            if path == "signout" {
                remove(&state, &dev).await;
                return reply(StatusCode::OK, json!({ "ok": true }));
            }
            if let Err(r) = check(&state, &app, &m, &uid).await {
                return r;
            }
            if path == "hello" {
                let mut ctx = bridge::context_for(&state, &app, &m, &uid, "standalone", None, None).await;
                ctx["ok"] = json!(true);
                ctx["llamble"] = super::llamble_info(&state).await;
                return reply(StatusCode::OK, ctx);
            }
            let params = if b.params.is_null() { json!({}) } else { b.params };
            reply(StatusCode::OK, bridge::request(&state, &app, &uid, "standalone", b.place.as_deref(), &b.method, params).await)
        }
        _ => refused(StatusCode::NOT_FOUND, "not_found", "no such gateway call"),
    }
}

async fn signed_in(state: &Shared, app: &str, headers: &HeaderMap, q: &HashMap<String, String>) -> Option<(String, String)> {
    let tok = bearer(headers, q)?;
    token_owner(state, app, &tok).await
}

/// Is the person still allowed in (checked on every call): a removed account signs out.
async fn check(state: &Shared, app: &str, m: &Value, uid: &str) -> Result<(), Response> {
    match access(state, app, m, uid).await {
        Ok(()) => {
            super::take_person_seat(state, app, m, uid).await;
            Ok(())
        }
        Err((code, msg)) if code == "forbidden" && msg == "Unknown person" => Err(signed_out()),
        Err((code, msg)) => Err(refused(StatusCode::OK, &code, &msg)),
    }
}

/// Server-sent events: the app's pushes (`{op: "event"}`) and new place lists (`{op: "places"}`).
async fn events(state: Shared, app: String, uid: String, dev: String) -> Response {
    let (tx, rx) = unbounded_channel::<Option<String>>();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    LISTENERS.entry((app.clone(), uid.clone())).or_default().push((n, dev.clone(), tx));
    struct Leave(String, String, u64);
    impl Drop for Leave {
        fn drop(&mut self) {
            let k = (self.0.clone(), self.1.clone());
            if let Some(mut v) = LISTENERS.get_mut(&k) {
                v.retain(|l| l.0 != self.2);
            }
            LISTENERS.remove_if(&k, |_, v| v.is_empty());
        }
    }
    let guard = Leave(app, uid, n);
    let stopping = crate::gateway::SHUTDOWN.subscribe();
    // a stream starts with when to try again if it drops: a random 1-5 s, so the phone apps
    // (a browser's EventSource) don't all come back in the same second
    let first = {
        use rand::Rng;
        Event::default().retry(Duration::from_millis(rand::thread_rng().gen_range(1_000..5_000))).comment("hello")
    };
    let hello = futures::stream::once(async move { Ok::<Event, Infallible>(first) });
    let stream = futures::stream::unfold((rx, guard, stopping, state, dev, false), |(mut rx, guard, mut stopping, state, dev, done)| async move {
        if done {
            return None;
        }
        loop {
            let got = tokio::select! {
                m = rx.recv() => m,
                _ = async { let _ = stopping.wait_for(|s| *s).await; } => {
                    // the server is stopping: at this stream's own random moment, say when to
                    // come back (`retry:` for EventSource, the message for apps that read it) and end
                    let retry = crate::gateway::shutdown_turn().await;
                    let bye = Event::default().retry(Duration::from_millis(retry)).data(json!({ "op": "restarting", "retry_in_ms": retry }).to_string());
                    return Some((Ok(bye), (rx, guard, stopping, state, dev, true)));
                },
                _ = tokio::time::sleep(Duration::from_secs(15)) => {
                    // still signed in? (a removed device's stream ends)
                    let ok: Option<i64> = sqlx::query_scalar("SELECT 1 FROM app_devices WHERE id = ?").bind(&dev).fetch_optional(&state.db).await.ok().flatten();
                    if ok.is_none() { None } else { Some(Some(String::new())) }
                }
            };
            match got {
                Some(Some(s)) if s.is_empty() => return Some((Ok::<Event, Infallible>(Event::default().comment("ping")), (rx, guard, stopping, state, dev, false))),
                Some(Some(s)) => return Some((Ok(Event::default().data(s)), (rx, guard, stopping, state, dev, false))),
                _ => return None,
            }
        }
    });
    use futures::StreamExt;
    let mut r = Sse::new(hello.chain(stream)).keep_alive(KeepAlive::new().interval(Duration::from_secs(30))).into_response();
    r.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
    cors(r)
}

/// The people with this app's phone app open (listening for its events).
pub fn listening(app: &str) -> Vec<String> {
    LISTENERS.iter().filter(|e| e.key().0 == app && !e.value().is_empty()).map(|e| e.key().1.clone()).collect()
}

/// A message to one person's phone apps of this app.
pub fn emit(app: &str, uid: &str, msg: &Value) {
    if let Some(v) = LISTENERS.get(&(app.to_string(), uid.to_string())) {
        let s = msg.to_string();
        for (_, _, tx) in v.iter() {
            let _ = tx.send(Some(s.clone()));
        }
    }
}

fn close_device(dev: &str) {
    for e in LISTENERS.iter() {
        for (_, d, tx) in e.value() {
            if d == dev {
                let _ = tx.send(None);
            }
        }
    }
}

/// The app was removed: its phone apps' streams end.
pub fn drop_app(app: &str) {
    for e in LISTENERS.iter().filter(|e| e.key().0 == app) {
        for (_, _, tx) in e.value() {
            let _ = tx.send(None);
        }
    }
    CODES.retain(|_, c| c.app != app);
}

async fn remove(state: &Shared, dev: &str) {
    let uid: Option<String> = sqlx::query_scalar("SELECT user_id FROM app_devices WHERE id = ?").bind(dev).fetch_optional(&state.db).await.ok().flatten();
    let _ = sqlx::query("DELETE FROM app_devices WHERE id = ?").bind(dev).execute(&state.db).await;
    close_device(dev);
    if let Some(u) = uid {
        let mut who = vec![u.clone()];
        who.extend(crate::kids::guardians_of(state, &u).await);
        state.hub.send_users(&who, "APP_DEVICES", &json!({}));
    }
}

// ---------------------------------------------------------------- My Settings → Devices

/// Phone apps signed in as you, and as your kids.
pub async fn devices(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let kids: Vec<String> = sqlx::query_scalar("SELECT kid_id FROM guardians WHERE guardian_id = ?").bind(&auth.id).fetch_all(&state.db).await?;
    let mut out = vec![];
    for (who, mine) in std::iter::once((auth.id.clone(), true)).chain(kids.into_iter().map(|k| (k, false))) {
        let rows: Vec<(String, String, String, i64, i64)> = sqlx::query_as("SELECT id, app, device, created_at, last_used FROM app_devices WHERE user_id = ? ORDER BY last_used DESC").bind(&who).fetch_all(&state.db).await?;
        let name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = ?").bind(&who).fetch_optional(&state.db).await?.unwrap_or_default();
        for (id, app, device, created, last) in rows {
            let app_name = super::active(&state, &app).await.and_then(|(_, m)| m["name"].as_str().map(str::to_string)).unwrap_or_else(|| app.clone());
            out.push(json!({ "id": id, "app": app, "app_name": app_name, "device": device, "created_at": created, "last_used": last, "user": { "id": who, "name": name }, "mine": mine }));
        }
    }
    Ok(Json(json!({ "devices": out })))
}

/// Remove a phone app's sign-in (yours, or your kid's): it's signed out at once.
pub async fn remove_device(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let owner: Option<String> = sqlx::query_scalar("SELECT user_id FROM app_devices WHERE id = ?").bind(&id).fetch_optional(&state.db).await?;
    let Some(owner) = owner else { return Err(AppError::not_found()) };
    if owner != auth.id && !crate::kids::is_guardian(&state, &owner, &auth.id).await {
        return Err(AppError::not_found());
    }
    remove(&state, &id).await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ApproveReq {
    pub code: String,
    /// who the phone signs in as: you (left out), or one of your kids
    #[serde(default, rename = "for")]
    pub for_: Option<String>,
}

/// Approve a device: the code a phone app shows. The phone signs in as you, or as one of your
/// kids (guardians only). Kids can't approve devices.
pub async fn approve(State(state): State<Shared>, auth: AuthUser, ClientIp(ip): ClientIp, Json(r): Json<ApproveReq>) -> ApiResult<Json<Value>> {
    if auth.is_kid {
        return Err(AppError::forbidden_msg("A grown-up approves devices for kids."));
    }
    let key = format!("{}|{ip}", auth.id);
    if WRONG_CODES.blocked(&key, 10, 10 * 60_000) {
        return Err(AppError(StatusCode::TOO_MANY_REQUESTS, "Too many wrong codes. Wait a few minutes and try again.".into()));
    }
    let code = clean_code(&r.code);
    let target = r.for_.clone().filter(|f| !f.is_empty()).unwrap_or_else(|| auth.id.clone());
    if target != auth.id && !crate::kids::is_guardian(&state, &target, &auth.id).await {
        return Err(AppError::forbidden_msg("You can only approve a device for yourself or your kids."));
    }
    let now = now_ms();
    let found = CODES.get(&code).map(|c| c.clone()).filter(|c| c.status == "waiting" && now - c.at <= code_secs() * 1000);
    let Some(c) = found else {
        WRONG_CODES.hit(&key, usize::MAX, 10 * 60_000);
        return Err(AppError::bad("That code isn't waiting. Check it and try again."));
    };
    let Some((_, m)) = super::active(&state, &c.app).await else { return Err(AppError::bad("That code isn't waiting. Check it and try again.")) };
    if let Err((_, msg)) = access(&state, &c.app, &m, &target).await {
        return Err(AppError::forbidden_msg(msg));
    }
    if let Some(mut e) = CODES.get_mut(&code) {
        if e.status != "waiting" {
            return Err(AppError::bad("That code isn't waiting. Check it and try again."));
        }
        e.status = "approved";
        e.person = Some(target.clone());
        e.approved_by = Some(auth.id.clone());
    }
    tracing::info!("app device approved: {} for {} ({}, {})", auth.id, target, c.app, c.device);
    let name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = ?").bind(&target).fetch_optional(&state.db).await?.unwrap_or_default();
    Ok(Json(json!({ "ok": true, "approved": code, "for": { "id": target, "name": name }, "app": c.app, "app_name": m["name"], "device": c.device })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        for _ in 0..200 {
            let c = new_code();
            assert_eq!(c.len(), 6);
            // no look-alikes (0/O, 1/I/L)
            assert!(c.bytes().all(|b| CODE_CHARS.contains(&b)));
            assert!(!c.contains('O') && !c.contains('0') && !c.contains('I') && !c.contains('1') && !c.contains('L'));
        }
        assert_eq!(clean_code(" ab-3d 9k "), "AB3D9K");
    }

    #[test]
    fn limiter_counts_in_a_window() {
        let l = Limiter::new();
        for _ in 0..3 {
            assert!(l.hit("k", 3, 60_000));
        }
        assert!(!l.hit("k", 3, 60_000));
        assert!(l.blocked("k", 3, 60_000));
        assert!(!l.blocked("other", 3, 60_000));
        // with no window, old hits don't count
        assert!(l.hit("k", 3, 0));
    }

    #[test]
    fn bearer_from_header_or_query() {
        let mut h = HeaderMap::new();
        let mut q = HashMap::new();
        assert_eq!(bearer(&h, &q), None);
        q.insert("token".to_string(), "lla_q".to_string());
        assert_eq!(bearer(&h, &q).as_deref(), Some("lla_q"));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer lla_h"));
        assert_eq!(bearer(&h, &q).as_deref(), Some("lla_h"));
    }

    #[test]
    fn replies_carry_cors() {
        let r = refused(StatusCode::UNAUTHORIZED, "signed_out", "Sign in again.");
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(r.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert_eq!(r.headers()[header::ACCESS_CONTROL_ALLOW_HEADERS], "Authorization, Content-Type");
    }
}
