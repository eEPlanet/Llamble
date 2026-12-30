//! Llamble Play: a Llamble that eE Planet runs for people who don't belong to any Llamble.
//! Games and voice only, the first part of the stranger network.
//!
//! It's an ordinary Llamble server started with `LLAMBLE_PLAY=1`. Then, for everyone who isn't
//! one of its admins (our staff):
//! - Sign-up needs no invite, but the person must say they are 18 or over. Kids' accounts don't
//!   exist here (the family routes are closed).
//! - Only games, lobbies, voice, friends (invites only, no messages), block and report are open.
//!   Servers, DMs, text chat (lobby chat included), files, pictures, forums, shows, apps and
//!   the AI are closed. It's an allow-list (`allowed`), so anything added to Llamble later
//!   stays closed here until someone opens it on purpose.
//! - Every player counts as a stranger-network account: player-hosted matches always go
//!   through our relay, so nobody sees anyone's home IP address (games/hosting.rs).
//! - Names go through a filter (`name_ok`). No profile pictures.
//! - At most `LLAMBLE_PLAY_SIGNUPS_PER_DAY` (default 3) new accounts per address a day.
//! - Staff can ban an account. A ban signs it out everywhere, stops it signing in, and stops new
//!   sign-ups from its sign-up address for `LLAMBLE_PLAY_IP_BAN_DAYS` (default 30). The ban
//!   follows the account ID, so renaming doesn't help.
//!
//! The Master Admin sets the site up as usual (first-run setup), links it to the store and adds
//! the games. Admins see the normal Llamble app; players see the Play app.

use crate::error::{now_ms, sha256_hex, ApiResult, AppError};
use crate::state::{auth_token, token_from_parts, AuthUser, Shared};
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::OnceLock;

pub const CLOSED: &str = "Llamble Play has games and voice only";

/// This Llamble is Llamble Play.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LLAMBLE_PLAY").map(|v| v == "1").unwrap_or(false))
}

fn env_num(name: &str, default: i64) -> i64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS play_signups (
    user_id TEXT PRIMARY KEY,
    ip_hash TEXT NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS play_signups_ip ON play_signups (ip_hash, at);
CREATE TABLE IF NOT EXISTS play_bans (
    user_id TEXT PRIMARY KEY,
    reason TEXT NOT NULL DEFAULT '',
    by_id TEXT NOT NULL,
    at INTEGER NOT NULL
);
-- accounts made by signing in with a Llamble (store) account: the store's member ID for it
CREATE TABLE IF NOT EXISTS play_store_members (
    member TEXT PRIMARY KEY,
    user_id TEXT NOT NULL
);
-- the store keeps the first member ID an account was offered, even when we then turned the person
-- away (no invite yet): the account made when they come back has to have the same ID
CREATE TABLE IF NOT EXISTS play_store_offers (
    member TEXT PRIMARY KEY,
    user_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS play_ip_bans (
    ip_hash TEXT PRIMARY KEY,
    until INTEGER NOT NULL
);
"#,
    )
    .execute(&state.db)
    .await;
}

pub fn ip_hash(ip: &str) -> String {
    sha256_hex(format!("llamble-play:{ip}").as_bytes())
}

// ---------------------------------------------------------------- what's open

/// Paths a player may use. Everything else under /api/ (and the apps gateway) is closed.
pub fn allowed(method: &axum::http::Method, path: &str) -> bool {
    use axum::http::Method;
    if path.starts_with("/apps/") {
        return false;
    }
    if !path.starts_with("/api/") {
        // the web app itself, voice (/livekit), game files (/games/play/...)
        return true;
    }
    let get = method == Method::GET || method == Method::HEAD;
    const OPEN: [&str; 21] = [
        "/api/health",
        "/api/info",
        "/api/instance",
        "/api/https-info",
        "/api/setup",
        "/api/auth/",
        "/api/me/recovery-code",
        "/api/me/email",
        "/api/friends",
        "/api/blocks",
        "/api/games/",
        "/api/gateway",
        "/api/notifications",
        "/api/notify/stream",
        "/api/voice/",
        // your own apps that run on your device: only the store's link passes through here,
        // nothing of the app or its data is kept on Llamble Play
        "/api/own/",
        "/api/play/",
        // Help: contact support, report a bug (its /server list checks for admins)
        "/api/support",
        // moving the instance and downloading a backup (each checks its own code or link)
        "/api/move/",
        "/api/backups/",
        "/api/bugs",
    ];
    if OPEN.iter().any(|p| path == p.trim_end_matches('/') || path.starts_with(p)) {
        // game managing stays with staff (the handlers check too)
        return !path.starts_with("/api/games/admin");
    }
    match path {
        // your own account: name changes (filtered, no picture), sessions, game voices. Not the
        // profile (free text), DMs or the voice greeting.
        "/api/users/@me" | "/api/users/@me/sessions" | "/api/users/@me/tutorial" | "/api/users/@me/game-voices" => true,
        p if p.starts_with("/api/users/@me") => false,
        // someone's public profile
        p if p.starts_with("/api/users/") => get,
        // report a player (staff read the list)
        "/api/reports" => method == Method::POST,
        // is this invite code good? (the sign-up page asks)
        p if p.starts_with("/api/invites/") => get,
        "/api/news" | "/api/news/llamble" => get,
        _ => false,
    }
}

/// Closes everything but games and voice for players. Staff (admins) pass.
pub async fn guard(State(state): State<Shared>, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    if !on() || allowed(req.method(), req.uri().path()) {
        return next.run(req).await;
    }
    let (parts, body) = req.into_parts();
    if let Some(t) = token_from_parts(&parts) {
        if let Ok(a) = auth_token(&state, &t).await {
            if a.is_admin {
                return next.run(axum::extract::Request::from_parts(parts, body)).await;
            }
        }
    }
    (axum::http::StatusCode::FORBIDDEN, Json(json!({ "error": CLOSED, "code": "play_only" }))).into_response()
}

// ---------------------------------------------------------------- names

/// Folds look-alike characters so "h4te" and "h.a.t.e" read the same.
pub fn fold(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        let c = match c {
            '0' => 'o',
            '1' | '!' | '|' => 'i',
            '3' => 'e',
            '4' | '@' => 'a',
            '5' | '$' => 's',
            '7' => 't',
            '8' => 'b',
            '9' => 'g',
            'à' | 'á' | 'â' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            c => c,
        };
        if c.is_ascii_lowercase() && !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// Words a name may not contain (folded, repeats squeezed). Slurs, sexual words, and ways to
/// take someone somewhere else (contact apps), plus names that pretend to be staff.
const BLOCKED: &[&str] = &[
    // pretending to be us
    "admin", "moderator", "staf", "lamble", "eplanet", "official", "suport",
    // contact elsewhere ("www" and "kkk" fold to one letter, so they're spelled longer)
    "snapchat", "snapme", "discord", "telegram", "whatsap", "kik", "onlyfans", "instagram", "tiktok", "http", "dotcom",
    // sexual
    "sex", "porn", "nude", "naked", "dick", "cock", "pusy", "horny", "milf", "rape", "pedo", "loli", "incest", "anal", "tits", "slut", "whore",
    // slurs and hate
    "niger", "niga", "fag", "retard", "kike", "chink", "spic", "tranny", "nazi", "hitler", "kukluxklan", "wetback",
];

/// A few ordinary words that contain a blocked word (folded): they're allowed.
const ALLOWED: &[&str] = &["spice", "spicy", "conspicuous", "scunthorpe", "sexton", "essex", "sussex", "analys", "analog", "canal", "banal", "stafford", "titsworth", "cockatoo", "cockpit", "peacock", "hancock", "babcock", "dickens", "dickson", "snapdragon", "grape", "drape", "scrape", "trapeze", "torpedo", "lollipop", "nigeria"];

/// None when a name is fine, else why not.
pub fn name_ok(name: &str) -> Option<&'static str> {
    let mut f = fold(name);
    for a in ALLOWED {
        f = f.replace(&fold(a), "");
    }
    if BLOCKED.iter().any(|b| f.contains(&fold(b))) {
        return Some("That name isn't allowed on Llamble Play. Pick another one.");
    }
    None
}

// ---------------------------------------------------------------- sign-up and bans

/// Before a sign-up: refused when its address is banned or made too many accounts today.
pub async fn signup_check(state: &Shared, ip: &str) -> ApiResult<()> {
    let h = ip_hash(ip);
    let banned: Option<i64> = sqlx::query_scalar("SELECT 1 FROM play_ip_bans WHERE ip_hash = ? AND until > ?").bind(&h).bind(now_ms()).fetch_optional(&state.db).await?;
    if banned.is_some() {
        return Err(AppError::forbidden_msg("New accounts can't be made from here right now."));
    }
    let today: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM play_signups WHERE ip_hash = ? AND at > ?").bind(&h).bind(now_ms() - 86_400_000).fetch_one(&state.db).await?;
    if today >= env_num("LLAMBLE_PLAY_SIGNUPS_PER_DAY", 3) {
        return Err(AppError(axum::http::StatusCode::TOO_MANY_REQUESTS, "Too many new accounts from here today. Try again tomorrow.".into()));
    }
    Ok(())
}

pub async fn signed_up(state: &Shared, uid: &str, ip: &str) {
    let _ = sqlx::query("INSERT OR REPLACE INTO play_signups (user_id, ip_hash, at) VALUES (?, ?, ?)").bind(uid).bind(ip_hash(ip)).bind(now_ms()).execute(&state.db).await;
}

pub async fn banned(state: &Shared, uid: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM play_bans WHERE user_id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten().is_some()
}

#[derive(Deserialize)]
pub struct BanReq {
    #[serde(default)]
    pub reason: String,
}

/// Staff: ban a player (POST /api/play/bans/{uid}).
pub async fn ban(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>, Json(r): Json<BanReq>) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    let target: Option<(bool, String)> = sqlx::query_as("SELECT is_admin, instance_role FROM users WHERE id = ?").bind(&uid).fetch_optional(&state.db).await?;
    let (is_admin, _) = target.ok_or_else(AppError::not_found)?;
    if is_admin || uid == auth.id {
        return Err(AppError::bad("Staff accounts can't be banned"));
    }
    let reason: String = r.reason.trim().chars().filter(|c| !c.is_control()).take(500).collect();
    sqlx::query("INSERT OR REPLACE INTO play_bans (user_id, reason, by_id, at) VALUES (?, ?, ?, ?)").bind(&uid).bind(&reason).bind(&auth.id).bind(now_ms()).execute(&state.db).await?;
    let ip: Option<String> = sqlx::query_scalar("SELECT ip_hash FROM play_signups WHERE user_id = ?").bind(&uid).fetch_optional(&state.db).await?;
    if let Some(h) = ip {
        let until = now_ms() + env_num("LLAMBLE_PLAY_IP_BAN_DAYS", 30) * 86_400_000;
        sqlx::query("INSERT OR REPLACE INTO play_ip_bans (ip_hash, until) VALUES (?, ?)").bind(&h).bind(until).execute(&state.db).await?;
    }
    // signed out everywhere, out of every lobby (the lobby sees them drop)
    sqlx::query("DELETE FROM sessions WHERE user_id = ?").bind(&uid).execute(&state.db).await?;
    state.hub.kick_user(&uid);
    crate::games::lobby::leave_everything(&state, &uid).await;
    Ok(Json(json!({ "ok": true })))
}

/// Staff: lift a ban (DELETE /api/play/bans/{uid}). The address ban stays until it runs out.
pub async fn unban(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    sqlx::query("DELETE FROM play_bans WHERE user_id = ?").bind(&uid).execute(&state.db).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Staff: the banned list (GET /api/play/bans).
pub async fn bans(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    let rows: Vec<(String, String, String, i64, String)> = sqlx::query_as(
        "SELECT b.user_id, u.username, b.reason, b.at, u.display_name FROM play_bans b JOIN users u ON u.id = b.user_id ORDER BY b.at DESC LIMIT 500",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "bans": rows.into_iter().map(|(id, username, reason, at, name)| json!({ "user_id": id, "username": username, "display_name": name, "reason": reason, "at": at })).collect::<Vec<_>>() })))
}

// ---------------------------------------------------------------- sign in with a Llamble account

/// state nonce -> (the new account's ID if one gets made, the invite, when)
static PENDING: once_cell::sync::Lazy<dashmap::DashMap<String, Pending>> = once_cell::sync::Lazy::new(Default::default);

/// How long a sign-in may take from start to finish.
const SIGNIN_MS: i64 = 30 * 60 * 1000;

struct Pending {
    uid: String,
    invite: String,
    at: i64,
    /// started in an app (not this site's own page): the secret the app asks with, and the
    /// number it shows
    app: Option<(String, String)>,
}

/// Sign-ins started in an app, by the app's secret. The app can't read the browser the person
/// signs in with, so it asks here until they said yes in that browser.
static APP_WAITS: once_cell::sync::Lazy<dashmap::DashMap<String, (AppWait, i64)>> = once_cell::sync::Lazy::new(Default::default);

enum AppWait {
    Waiting,
    Failed(String),
    Ready(String),
}

/// Signed in, waiting for "Yes, sign in the app" on the last page: page secret -> (app secret, user, at).
static CONFIRMS: once_cell::sync::Lazy<dashmap::DashMap<String, (String, String, i64)>> = once_cell::sync::Lazy::new(Default::default);

#[derive(Deserialize)]
pub struct SigninReq {
    /// "Log in" (not "Register a new account")
    #[serde(default)]
    pub login: bool,
    /// this site's address as the browser reaches it
    pub server: String,
    #[serde(default)]
    pub adult: bool,
    /// needed for a new account while sign-ups are closed
    #[serde(default)]
    pub invite: String,
    /// started in the Llamble app: it gets its sign-in from /api/play/signin/poll
    #[serde(default)]
    pub app: bool,
}

/// "Sign in with your Llamble account" (POST /api/play/signin/start): where to send the browser.
/// The store signs them in (or they make an account there), they confirm, and the store sends
/// them back to /api/play/signin/done. Someone who signed in before gets the same account here.
pub async fn signin_start(State(state): State<Shared>, Json(r): Json<SigninReq>) -> ApiResult<Json<Value>> {
    use crate::games::store;
    if !on() {
        return Err(AppError::not_found());
    }
    // logging in with an existing account: the store only makes accounts for people 18 and over
    if !r.adult && !r.login {
        return Err(AppError::bad("Llamble Play is for people 18 and over"));
    }
    if store::linked(&state).await.is_none() {
        return Err(AppError::bad("Signing in with a Llamble account isn't set up here yet"));
    }
    let server = r.server.trim().trim_end_matches('/');
    if !(server.starts_with("https://") || server.starts_with("http://")) || server.len() > 200 {
        return Err(AppError::bad("bad server address"));
    }
    let invite: String = r.invite.trim().chars().take(64).collect();
    let nonce = crate::error::random_token(18);
    let uid = crate::error::new_id();
    let now = now_ms();
    PENDING.retain(|_, p| now - p.at < SIGNIN_MS);
    APP_WAITS.retain(|_, (_, t)| now - *t < SIGNIN_MS);
    CONFIRMS.retain(|_, (_, _, t)| now - *t < SIGNIN_MS);
    let app = r.app.then(|| (crate::error::random_token(24), format!("{:04}", rand::random::<u32>() % 10_000)));
    if let Some((poll, _)) = &app {
        APP_WAITS.insert(poll.clone(), (AppWait::Waiting, now));
    }
    PENDING.insert(nonce.clone(), Pending { uid: uid.clone(), invite, at: now, app: app.clone() });
    let me = crate::identity::get(&state).await;
    let member = crate::games::account::member_id(&state, &uid);
    let ret = format!("{server}/api/play/signin/done");
    let sig = me.sign(&format!("llamble-play-signin\n{}\n{member}\n{ret}\n{nonce}", me.id));
    let enc = store::percent_encode;
    Ok(Json(json!({
        "url": format!("{}/link/signin?id={}&member={}&sig={}&return={}&state={}", store::store_url(), enc(&me.id), enc(&member), enc(&sig), enc(&ret), enc(&nonce)),
        "poll": app.as_ref().map(|a| &a.0),
        "code": app.as_ref().map(|a| &a.1),
    })))
}

#[derive(Deserialize)]
pub struct SigninPoll {
    pub poll: String,
}

/// The app asks whether its sign-in is finished (POST /api/play/signin/poll). The session is
/// handed over once.
pub async fn signin_poll(Json(r): Json<SigninPoll>) -> ApiResult<Json<Value>> {
    let waiting = match APP_WAITS.get(&r.poll) {
        None => return Err(AppError::bad("That took too long. Start again.")),
        Some(w) if now_ms() - w.1 > SIGNIN_MS => return Err(AppError::bad("That took too long. Start again.")),
        Some(w) => matches!(w.0, AppWait::Waiting),
    };
    if waiting {
        return Ok(Json(json!({ "waiting": true })));
    }
    match APP_WAITS.remove(&r.poll) {
        Some((_, (AppWait::Ready(token), _))) => Ok(Json(json!({ "token": token }))),
        Some((_, (AppWait::Failed(why), _))) => Err(AppError::bad(&why)),
        _ => Ok(Json(json!({ "waiting": true }))),
    }
}

#[derive(Deserialize)]
pub struct SigninConfirm {
    pub confirm: String,
}

/// "Yes, sign in the app" on the last page: only now does the app get a session, so a sign-in
/// link someone else sent you signs nobody in by itself.
pub async fn signin_confirm(State(state): State<Shared>, axum::extract::Form(r): axum::extract::Form<SigninConfirm>) -> axum::response::Html<String> {
    use crate::games::store::done_page;
    let Some((_, (poll, uid, at))) = CONFIRMS.remove(&r.confirm) else {
        return done_page("That didn't work", "This page is old or was already used. Start again in the app.");
    };
    if now_ms() - at > SIGNIN_MS || !APP_WAITS.contains_key(&poll) {
        return done_page("That took too long", "Start again in the app.");
    }
    if banned(&state, &uid).await {
        return done_page("Banned", "This account is banned from Llamble Play.");
    }
    let Ok(session) = crate::api::auth::create_session(&state, &uid, "Llamble app (signed in with a Llamble account)").await else {
        return done_page("That didn't work", "Try again.");
    };
    APP_WAITS.insert(poll, (AppWait::Ready(session), now_ms()));
    done_page("You're signed in", "Go back to the Llamble app. You can close this page.")
}

#[derive(Deserialize)]
pub struct SigninDone {
    pub code: String,
    pub state: String,
}

/// The store sends the browser back with a one-time code: find (or make) their account here,
/// sign them in, and open the app.
pub async fn signin_done(State(state): State<Shared>, crate::state::ClientIp(ip): crate::state::ClientIp, axum::extract::Query(q): axum::extract::Query<SigninDone>) -> axum::response::Html<String> {
    use crate::games::store::{self, done_page};
    let Some((_, Pending { uid: new_uid, invite, at, app })) = PENDING.remove(&q.state) else {
        return done_page("That didn't work", "This sign-in link is old or was already used. Start again.");
    };
    // the app that's waiting hears what went wrong too
    let poll = app.as_ref().map(|a| a.0.clone());
    let done_page = |title: &str, text: &str| {
        if let Some(p) = &poll {
            APP_WAITS.insert(p.clone(), (AppWait::Failed(text.to_string()), now_ms()));
        }
        done_page(title, text)
    };
    if now_ms() - at > SIGNIN_MS {
        return done_page("That took too long", "Start again.");
    }
    let Ok(t) = store::token(&state).await else { return done_page("That didn't work", "Signing in with a Llamble account isn't set up here right now.") };
    let r = store::http().post(format!("{}/api/member/exchange", store::store_url())).bearer_auth(t).json(&json!({ "code": q.code })).send().await;
    let Ok(r) = r else { return done_page("Couldn't reach the store", "Try again in a moment.") };
    let Ok(v) = r.json::<Value>().await else { return done_page("That didn't work", "Try again.") };
    let (Some(token), Some(member)) = (v["token"].as_str(), v["member"].as_str()) else {
        return done_page("That didn't work", v["error"].as_str().unwrap_or("The store refused the sign-in. Try again."));
    };
    let known: Option<String> = sqlx::query_scalar("SELECT user_id FROM play_store_members WHERE member = ?").bind(member).fetch_optional(&state.db).await.ok().flatten();
    let known = match known {
        Some(uid) => Some(uid),
        None => linked_player(&state, member).await,
    };
    // staff accounts always need their password here
    if let Some(uid) = &known {
        let staff: Option<bool> = sqlx::query_scalar("SELECT is_admin OR instance_role != 'user' FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
        if staff == Some(true) {
            return done_page("Use your password", "This Llamble account is linked to a staff account here. Sign in with your name and password instead.");
        }
    }
    let uid = match known {
        Some(uid) => uid,
        None => {
            // a new player: the member ID is the one made for this sign-in, or for an earlier one
            // that ended without an account
            let offered: Option<String> = sqlx::query_scalar("SELECT user_id FROM play_store_offers WHERE member = ?").bind(member).fetch_optional(&state.db).await.ok().flatten();
            let new_uid = offered.unwrap_or(new_uid);
            if member != crate::games::account::member_id(&state, &new_uid) {
                return done_page("That didn't work", "Your Llamble account is still connected to an older sign-in here. On the Llamble Store, open My account and disconnect Llamble Play, then sign in again.");
            }
            let _ = sqlx::query("INSERT OR REPLACE INTO play_store_offers (member, user_id) VALUES (?, ?)").bind(member).bind(&new_uid).execute(&state.db).await;
            if let Err(e) = new_store_player(&state, &new_uid, &invite, &ip).await {
                return done_page("Not yet", &e.1);
            }
            let _ = sqlx::query("INSERT OR REPLACE INTO play_store_members (member, user_id) VALUES (?, ?)").bind(member).bind(&new_uid).execute(&state.db).await;
            let _ = sqlx::query("DELETE FROM play_store_offers WHERE member = ?").bind(member).execute(&state.db).await;
            new_uid
        }
    };
    if banned(&state, &uid).await {
        return done_page("Banned", "This account is banned from Llamble Play.");
    }
    // their games come with them (the same link a member makes in My Settings); the store's
    // account name stays with the store, nobody here sees it
    let _ = sqlx::query("INSERT OR REPLACE INTO game_member_links (user_id, token, account, linked_at) VALUES (?, ?, '', ?)").bind(&uid).bind(token).bind(now_ms()).execute(&state.db).await;
    let _ = crate::games::account::sync(&state, &uid).await;
    if let Some((poll, code)) = app {
        let confirm = crate::error::random_token(24);
        CONFIRMS.insert(confirm.clone(), (poll, uid, now_ms()));
        return axum::response::Html(format!(
            r#"<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width"><title>Sign in the Llamble app?</title><body style="font:17px system-ui;background:#192233;color:#eef1f7;display:grid;place-items:center;min-height:90vh"><form method="post" action="/api/play/signin/confirm" style="max-width:440px;text-align:center"><h1>Sign in the Llamble app?</h1><p>The app that asked shows this number:</p><p style="font-size:40px;font-weight:700;letter-spacing:.15em;margin:8px 0">{code}</p><p>Only say yes if you just started this yourself and your app shows the same number. If someone sent you this link, close this page.</p><input type="hidden" name="confirm" value="{confirm}"><button style="font:inherit;font-weight:700;padding:12px 22px;border:0;border-radius:8px;background:#a6d05a;color:#0f1626;cursor:pointer">Yes, sign in the app</button></form>"#
        ));
    }
    let Ok(session) = crate::api::auth::create_session(&state, &uid, "Llamble Play (signed in with a Llamble account)").await else {
        return done_page("That didn't work", "Try again.");
    };
    // into the app: the web app reads its sign-in from local storage
    axum::response::Html(format!(
        r#"<!doctype html><meta charset=utf-8><title>Signing in…</title><body style="font:17px system-ui;background:#192233;color:#eef1f7">Signing in…<script>localStorage.setItem("llamble.server", location.origin);localStorage.setItem("llamble.token", {tok});location.replace("/");</script>"#,
        tok = serde_json::to_string(&session).unwrap_or_default()
    ))
}

/// Someone with a name and password here who linked their Llamble account in My Settings: signing
/// in with that Llamble account is the same person.
async fn linked_player(state: &Shared, member: &str) -> Option<String> {
    let links: Vec<String> = sqlx::query_scalar("SELECT l.user_id FROM game_member_links l JOIN users u ON u.id = l.user_id").fetch_all(&state.db).await.unwrap_or_default();
    links.into_iter().find(|u| crate::games::account::member_id(state, u) == member)
}

/// A player account made by signing in with a Llamble account: no password here (they sign in
/// through the store), a plain player name they can change, the same sign-up rules as everyone.
async fn new_store_player(state: &Shared, uid: &str, invite: &str, ip: &str) -> Result<(), AppError> {
    let invited = !invite.is_empty() && crate::api::auth::check_invite(state, invite).await.is_ok();
    if !state.s().play_signups_open && !invited {
        return Err(AppError::forbidden_msg("This Llamble account hasn't been used on Llamble Play yet, and it's invite only while we test it. Once you have an invite code, paste it in and press Register a new account: your Llamble account works there too."));
    }
    signup_check(state, ip).await?;
    let mut username = String::new();
    for _ in 0..20 {
        let n = format!("player{:06}", rand::random::<u32>() % 1_000_000);
        let taken: Option<i64> = sqlx::query_scalar("SELECT 1 FROM users WHERE username = ?").bind(&n).fetch_optional(&state.db).await?;
        if taken.is_none() {
            username = n;
            break;
        }
    }
    if username.is_empty() {
        return Err(AppError::bad("Try again"));
    }
    let display = format!("Player {}", &username[6..]);
    sqlx::query("INSERT INTO users (id, username, display_name, password_hash, is_admin, created_at) VALUES (?,?,?,'!',0,?)")
        .bind(uid)
        .bind(&username)
        .bind(&display)
        .bind(now_ms())
        .execute(&state.db)
        .await?;
    signed_up(state, uid, ip).await;
    if invited {
        let _ = crate::api::auth::consume_invite(state, invite).await;
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct PlaySettings {
    pub signups_open: Option<bool>,
}

/// Staff: Llamble Play's own settings (GET/PUT /api/play/settings).
pub async fn get_settings(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    Ok(Json(json!({ "play": on(), "signups_open": state.s().play_signups_open })))
}

pub async fn put_settings(State(state): State<Shared>, auth: AuthUser, Json(r): Json<PlaySettings>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden_msg("Only the Master Admin changes who can sign up"));
    }
    let mut s = state.s();
    let before = json!(s);
    if let Some(v) = r.signups_open {
        s.play_signups_open = v;
    }
    crate::settings::save(&state, &s).await?;
    crate::stafflog::settings_changed(&state, &auth.id, &before, &json!(s)).await;
    Ok(Json(json!({ "play": on(), "signups_open": s.play_signups_open })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Method;

    #[test]
    fn names() {
        assert!(name_ok("bran").is_none());
        assert!(name_ok("wren").is_none());
        assert!(name_ok("Bob the Kid").is_none());
        assert!(name_ok("Connor").is_none());
        assert!(name_ok("Grape Ape").is_none());
        assert!(name_ok("Document Kim").is_none());
        assert!(name_ok("Spicy Taco").is_none());
        assert!(name_ok("H4TE_N4Z1").is_some());
        assert!(name_ok("add me on d1sc0rd").is_some());
        assert!(name_ok("Llamble Staff").is_some());
        assert!(name_ok("s.e.x").is_some());
    }

    #[test]
    fn allow_list() {
        assert!(allowed(&Method::GET, "/"));
        assert!(allowed(&Method::GET, "/livekit/rtc"));
        assert!(allowed(&Method::POST, "/api/auth/register"));
        assert!(allowed(&Method::GET, "/api/games/lobbies"));
        assert!(allowed(&Method::POST, "/api/reports"));
        assert!(allowed(&Method::GET, "/api/users/abc"));
        assert!(!allowed(&Method::PATCH, "/api/users/abc"));
        assert!(!allowed(&Method::GET, "/api/reports"));
        assert!(!allowed(&Method::POST, "/api/guilds"));
        assert!(!allowed(&Method::POST, "/api/files"));
        assert!(!allowed(&Method::POST, "/api/parties"));
        assert!(!allowed(&Method::GET, "/api/channels/x/messages"));
        assert!(!allowed(&Method::POST, "/api/kids"));
        assert!(!allowed(&Method::POST, "/api/games/admin/space"));
        assert!(!allowed(&Method::GET, "/apps/x/gw/y"));
        assert!(!allowed(&Method::POST, "/api/bot/dm"));
        assert!(allowed(&Method::PATCH, "/api/users/@me"));
        assert!(!allowed(&Method::POST, "/api/users/@me/channels"));
        assert!(!allowed(&Method::PATCH, "/api/users/@me/profile"));
    }
}
