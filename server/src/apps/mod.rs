//! Apps (add-on kind `app`, protocol `llamble-app/1`, Llamble-SDK docs/APP_PROTOCOL.md).
//!
//! An app is a package with its own server process and its own data: Llamble installs it from
//! the store like a game (the store signs it), starts its server (runtime.rs: an empty
//! environment, `--llamble-app`, its own data folder, no network), and stands between the
//! app's screens and its server. The screens run in Llamble's sandboxed frame (bridge.rs) or in
//! the app's own phone app, through the app gateway (gateway.rs). Llamble says who is asking
//! and where (places.rs), answers the app's service calls (services.rs), enforces the
//! manifest's permissions, kid rules, ratings and licenses, and runs storage (storage.rs).
//!
//! Words: a **place** is where people meet and share: an app space in a server, a DM or a
//! party. An app space (a space of kind `app`) exists only while its app is installed.

pub mod bridge;
pub mod gateway;
pub mod lobbies;
pub mod places;
pub mod qr;
pub mod running;
pub mod runtime;
pub mod services;
pub mod storage;

use crate::error::{now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post, put};
use axum::{Json, Router};
use base64::Engine;
use dashmap::DashMap;
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const PROTOCOL: &str = "llamble-app/1";
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;
/// How long an uninstalled app's data (and its files, for Restore) is kept.
pub const KEEP_REMOVED_MS: i64 = 30 * 24 * 3600 * 1000;

pub const DOORS: [&str; 5] = ["home", "space", "shortcut", "standalone", "lobby"];

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS app_packages (
    id TEXT NOT NULL,
    version TEXT NOT NULL,
    manifest TEXT NOT NULL,
    publisher TEXT NOT NULL DEFAULT '',
    active INTEGER NOT NULL DEFAULT 1,
    installed_at INTEGER NOT NULL,
    installed_by TEXT,
    PRIMARY KEY (id, version)
);
CREATE TABLE IF NOT EXISTS app_removed (
    id TEXT PRIMARY KEY,           -- an uninstalled app whose data (and files) are kept a while
    name TEXT NOT NULL,
    removed_at INTEGER NOT NULL,
    delete_after INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS app_settings (
    app TEXT PRIMARY KEY,
    value TEXT NOT NULL            -- JSON: AppSettings
);
CREATE TABLE IF NOT EXISTS app_keep (
    app TEXT NOT NULL,
    kind TEXT NOT NULL,            -- a storage kind, or '_kept' for the Kept store
    keep TEXT NOT NULL,            -- 30d | 6m | 2y | forever
    PRIMARY KEY (app, kind)
);
CREATE TABLE IF NOT EXISTS app_people (
    app TEXT NOT NULL,             -- people who used an app (person_removed when they go)
    user_id TEXT NOT NULL,
    first_at INTEGER NOT NULL,
    last_at INTEGER NOT NULL,
    PRIMARY KEY (app, user_id)
);
CREATE TABLE IF NOT EXISTS app_person_seats (
    app TEXT NOT NULL,             -- an app sold by people ("counts": "people"): who holds a seat
    user_id TEXT NOT NULL,
    taken_at INTEGER NOT NULL,
    last_at INTEGER NOT NULL,
    PRIMARY KEY (app, user_id)
);
CREATE TABLE IF NOT EXISTS app_person_removed (
    app TEXT NOT NULL,
    user_id TEXT NOT NULL,
    delete_after INTEGER NOT NULL,
    PRIMARY KEY (app, user_id)
);
CREATE TABLE IF NOT EXISTS app_places (
    app TEXT NOT NULL,             -- places an app knows about, with who was in them
    place TEXT NOT NULL,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    members TEXT NOT NULL,         -- JSON array of person ids
    closed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (app, place)
);
CREATE TABLE IF NOT EXISTS app_devices (
    id TEXT PRIMARY KEY,           -- a phone app signed in to one app as one person
    app TEXT NOT NULL,
    user_id TEXT NOT NULL,
    device TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    last_used INTEGER NOT NULL,
    approved_by TEXT               -- code sign-in: who approved it
);
CREATE INDEX IF NOT EXISTS idx_app_devices_user ON app_devices(user_id);
CREATE TABLE IF NOT EXISTS app_bookmarks (
    user_id TEXT NOT NULL,
    kind TEXT NOT NULL,            -- app | space | shortcut
    app TEXT NOT NULL,
    target TEXT NOT NULL DEFAULT '',   -- space: the space's id; shortcut: the shortcut's id
    position INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, kind, app, target)
);
"#,
    )
    .execute(&state.db)
    .await;
    lobbies::init(state).await;
    lobbies::start(state.clone());
    places::start(state.clone());
    storage::start(state.clone());
    // apps start when someone opens them (or Llamble has something for them); only always-on
    // apps start now. Idle ones stop (runtime.rs).
    let st = state.clone();
    tokio::spawn(async move {
        let ids: Vec<String> = sqlx::query_scalar("SELECT DISTINCT id FROM app_packages WHERE active = 1").fetch_all(&st.db).await.unwrap_or_default();
        for id in ids {
            let Some((_, m)) = active(&st, &id).await else { continue };
            if !runtime::keep_of(&m, &storage::settings(&st, &id).await).kept {
                continue;
            }
            if let Err(e) = runtime::ensure(&st, &id).await {
                tracing::warn!("app {id} didn't start: {e}");
            }
        }
    });
    runtime::start_idle_stops(state.clone());
    running::start(state.clone());
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/apps", get(list))
        .route("/api/apps/store", get(store_browse))
        .route("/api/apps/bookmarks", get(bookmarks).put(set_bookmarks))
        .route("/api/apps/my-data", get(storage::my_data))
        .route("/api/apps/devices", get(gateway::devices))
        .route("/api/apps/devices/approve", post(gateway::approve))
        .route("/api/apps/devices/{id}", delete(gateway::remove_device))
        .route("/api/apps/admin", get(storage::admin_get).put(storage::admin_put))
        .route("/api/apps/spaces", get(places::spaces_mine))
        .route("/api/apps/lobbies", get(lobbies::list))
        .route("/api/apps/lobbies/{id}/join", post(lobbies::join))
        .route("/api/apps/lobbies/{id}/pin", post(lobbies::pin))
        .route("/api/apps/lobbies/{id}/pin/{guild}", delete(lobbies::unpin))
        .route("/api/apps/running", get(running::list))
        .route("/api/apps/running/stop", post(running::stop))
        .route("/api/apps/{id}", delete(uninstall))
        .route("/api/apps/{id}/restore", post(restore))
        .route("/api/apps/{id}/forget", post(forget_now))
        .route("/api/apps/{id}/restart", post(restart))
        .route("/api/apps/{id}/log", get(app_log))
        .route("/api/apps/{id}/icon", get(icon))
        .route("/api/apps/{id}/phone-qr.svg", get(phone_qr))
        .route("/api/apps/{id}/open", post(bridge::open))
        .route("/api/apps/{id}/here", post(bridge::here))
        .route("/api/apps/{id}/context", post(bridge::context))
        .route("/api/apps/{id}/call", post(bridge::call).layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024)))
        .route("/api/apps/{id}/upload", post(bridge::upload).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)))
        .route("/api/apps/{id}/places", get(bridge::my_places))
        .route("/api/apps/{id}/storage", get(storage::usage))
        .route("/api/apps/{id}/storage/keep", put(storage::set_keep))
        .route("/api/apps/{id}/storage/purge", post(storage::purge))
        .route("/api/apps/{id}/storage/erase-now", post(storage::erase_now))
        .route("/api/apps/{id}/my-data/export", post(storage::export))
        .route("/api/apps/{id}/my-data/export/{name}", get(storage::export_file))
        .route("/api/apps/{id}/my-data/delete", post(storage::delete_mine))
        .route("/apps/files/{token}/{*path}", get(serve))
}

/// The app gateway for phone apps (APP_PROTOCOL section 8). Kept outside Llamble's general CORS
/// layer: it answers its own preflights, naming Authorization (a `*` doesn't cover it).
pub fn gateway_routes() -> Router<Shared> {
    Router::new()
        .route("/apps/{id}/gw/{*path}", any(gateway::handle).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)))
        .layer(tower_http::trace::TraceLayer::new_for_http())
}

// ---------------------------------------------------------------- manifests

/// `"30d"`, `"6m"`, `"2y"` -> milliseconds; `"forever"` (or anything else) -> None.
pub fn parse_keep(keep: &str) -> Option<i64> {
    let k = keep.trim();
    let unit = k.chars().last()?;
    let n: i64 = k[..k.len() - unit.len_utf8()].parse().ok()?;
    if n <= 0 || n > 100_000 {
        return None;
    }
    let days = match unit {
        'd' => 1,
        'm' => 30,
        'y' => 365,
        _ => return None,
    };
    Some(n * days * 24 * 3600 * 1000)
}

/// A keep time people may set: a number of days, months or years, or forever.
pub fn valid_keep(keep: &str) -> bool {
    keep == "forever" || parse_keep(keep).is_some()
}

fn safe_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !s.starts_with('.')
}

fn safe_kind(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') && !s.starts_with('_')
}

/// Is an app manifest one Llamble can run? (`kind: app`, the protocol, a server build for this
/// computer, the web screens, and the mandatory storage kinds.)
pub fn check_manifest(m: &Value, platform: &str) -> Result<(), String> {
    if m["kind"].as_str() != Some("app") {
        return Err("This isn't an app".into());
    }
    if m["type"].as_str() == Some("addon") {
        return Err("Add-ons for apps aren't supported yet".into());
    }
    if m["server"].as_str() == Some("none") {
        return Err("This app runs on each person's own device, so there's nothing to add here. People get it from its store page".into());
    }
    if !safe_id(m["id"].as_str().unwrap_or("")) || !safe_id(m["version"].as_str().unwrap_or("")) {
        return Err("The app's id or version isn't valid".into());
    }
    if m["protocol"].as_str() != Some(PROTOCOL) {
        return Err(format!("This app needs a newer Llamble (it speaks {})", m["protocol"].as_str().unwrap_or("an unknown protocol")));
    }
    let storage = m["storage"].as_array().filter(|a| !a.is_empty()).ok_or("The app doesn't list what it stores (storage)")?;
    let mut seen = std::collections::HashSet::new();
    for k in storage {
        let kind = k["kind"].as_str().unwrap_or("");
        if !safe_kind(kind) || !seen.insert(kind.to_string()) {
            return Err(format!("The app's storage kind {kind:?} isn't valid"));
        }
        if !valid_keep(k["keep"].as_str().unwrap_or("forever")) {
            return Err(format!("The storage kind {kind:?} has a keep time that isn't valid"));
        }
    }
    if m["server"]["builds"][platform].as_str().filter(|p| p.starts_with("server/")).is_none() {
        return Err("This app has no server for this computer".into());
    }
    if m["client"]["web"].as_str().filter(|p| p.starts_with("client/") && !p.contains("..")).is_none() {
        return Err("This app has no screens (client.web)".into());
    }
    lobbies::check_manifest(m)?;
    Ok(())
}

pub fn has_perm(m: &Value, p: &str) -> bool {
    m["permissions"].as_array().map(|a| a.iter().any(|x| x.as_str() == Some(p))).unwrap_or(false)
}

pub fn has_surface(m: &Value, s: &str) -> bool {
    m["surfaces"].as_array().map(|a| a.iter().any(|x| x.as_str() == Some(s))).unwrap_or(false)
}

/// The app's storage kinds and their keep times from the manifest.
pub fn storage_kinds(m: &Value) -> Vec<(String, String)> {
    m["storage"].as_array().map(|a| a.iter().map(|k| (k["kind"].as_str().unwrap_or("").to_string(), k["keep"].as_str().unwrap_or("forever").to_string())).collect()).unwrap_or_default()
}

pub fn package_dir(state: &Shared, id: &str, version: &str) -> PathBuf {
    abs(&state.cfg.data_dir).join("apps").join(id).join(version)
}

/// The app's own data folder (its database and files; kept through updates).
pub fn data_dir(state: &Shared, id: &str) -> PathBuf {
    abs(&state.cfg.data_dir).join("app-data").join(id)
}

pub fn abs(p: &std::path::Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf()))
}

static MANIFESTS: Lazy<DashMap<String, (String, Value)>> = Lazy::new(Default::default);

/// The installed (active) version of an app and its manifest.
pub async fn active(state: &Shared, id: &str) -> Option<(String, Value)> {
    if let Some(m) = MANIFESTS.get(id) {
        return Some(m.clone());
    }
    let r: Option<(String, String)> = sqlx::query_as("SELECT version, manifest FROM app_packages WHERE id = ? AND active = 1 ORDER BY installed_at DESC LIMIT 1").bind(id).fetch_optional(&state.db).await.ok().flatten();
    let (v, raw) = r?;
    let m: Value = serde_json::from_str(&raw).ok()?;
    MANIFESTS.insert(id.to_string(), (v.clone(), m.clone()));
    Some((v, m))
}

pub async fn installed_ids(state: &Shared) -> Vec<String> {
    sqlx::query_scalar("SELECT DISTINCT id FROM app_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await.unwrap_or_default()
}

/// The app, or "not found" (also for an app someone may not see).
pub async fn app_or_404(state: &Shared, id: &str) -> ApiResult<(String, Value)> {
    active(state, id).await.ok_or_else(AppError::not_found)
}

// ---------------------------------------------------------------- who may use an app

/// Why someone can't use an app: (error code, words for people).
pub type Refusal = (String, String);

pub fn refuse(code: &str, msg: &str) -> Refusal {
    (code.to_string(), msg.to_string())
}

/// May this person use this app right now: a real account (not removed), kids only for apps
/// with `kids`, under their rating limit, and covered by a license when the app is paid. Checked
/// on every call (frame and gateway).
pub async fn access(state: &Shared, id: &str, m: &Value, uid: &str) -> Result<(), Refusal> {
    if let Some(why) = crate::features::kind_off("app") {
        return Err(refuse("forbidden", why));
    }
    let row: Option<(bool, bool, String)> = sqlx::query_as("SELECT is_kid, is_bot, username FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    let Some((kid, bot, username)) = row else { return Err(refuse("forbidden", "Unknown person")) };
    // (the phone apps' own sign-ins come through here too, so a paused account is out of them)
    if let Some(why) = crate::restrict::locked(uid) {
        return Err(refuse("forbidden", why));
    }
    if crate::restrict::of(uid).map(|r| !r.limits.apps).unwrap_or(false) {
        return Err(refuse("forbidden", "Apps are turned off for your account."));
    }
    if bot || username.starts_with("deleted-") {
        return Err(refuse("forbidden", "Unknown person"));
    }
    if kid && !has_perm(m, "kids") {
        return Err(refuse("kid_blocked", "This app isn't available for kids."));
    }
    if !crate::games::rating_allowed(state, uid, m).await {
        return Err(refuse("forbidden", "This app is above your rating limit."));
    }
    if !crate::games::is_free(m) {
        if counts_people(m) {
            if !people_covered(state, id, uid).await {
                return Err(refuse("no_seats", "All the seats for this app are in use here. Someone who owns a people pack can lend more, or you can get your own copy."));
            }
        } else if !covered(state, id, uid).await {
            return Err(refuse("forbidden", "You need your own copy of this app, or a space of it in a server you're in."));
        }
    }
    Ok(())
}

/// What a paid app's packs count (the store's `seats_are`, from the package's "counts"):
/// people when it says so, servers otherwise.
pub fn counts_people(m: &Value) -> bool {
    m["counts"].as_str() == Some("people")
}

/// Paid apps that count servers (store contract apps-store.md: `seats_are: "servers"`): using
/// the app privately needs your own copy; each space of the app added to a server uses one
/// server seat from the seats members lent here. Without a copy, people use the app through its
/// spaces that hold a seat (the oldest spaces hold the seats; spaces past the seats lent here wait).
async fn covered(state: &Shared, id: &str, uid: &str) -> bool {
    if crate::games::licenses::owns(state, id, uid).await {
        return true;
    }
    for s in seated_spaces(state, id).await {
        if places::in_place(state, id, &s, uid).await {
            return true;
        }
    }
    false
}

/// How long someone keeps a person seat without opening the app: the admin's setting in days
/// (30 unless changed). LLAMBLE_APP_SEAT_DAY_MS shortens a day for tests.
async fn seat_keep_ms(state: &Shared, id: &str) -> i64 {
    static DAY: Lazy<i64> = Lazy::new(|| std::env::var("LLAMBLE_APP_SEAT_DAY_MS").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(86_400_000));
    storage::settings(state, id).await.seat_keep_days.max(1) as i64 * *DAY
}

/// Who holds a person seat now, out of `rows` (user, taken_at, last_at): seats not opened for
/// `keep_ms` are free again, and the people who took theirs first hold the `pool` seats.
fn seat_holders(mut rows: Vec<(String, i64, i64)>, pool: i64, now: i64, keep_ms: i64) -> Vec<String> {
    rows.retain(|r| now - r.2 < keep_ms);
    rows.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    rows.into_iter().take(pool.max(0) as usize).map(|r| r.0).collect()
}

/// (who holds a seat, seats lent here) for an app that counts people. Seats nobody opened for
/// the admin's days (30 unless changed), and those of people who left or now have their own copy, are freed first.
pub async fn person_seats(state: &Shared, id: &str) -> (Vec<String>, i64) {
    let now = now_ms();
    let keep = seat_keep_ms(state, id).await;
    let _ = sqlx::query("DELETE FROM app_person_seats WHERE app = ? AND (last_at <= ? OR user_id NOT IN (SELECT id FROM users WHERE username NOT LIKE 'deleted-%'))")
        .bind(id)
        .bind(now - keep)
        .execute(&state.db)
        .await;
    let rows: Vec<(String, i64, i64)> = sqlx::query_as("SELECT user_id, taken_at, last_at FROM app_person_seats WHERE app = ?").bind(id).fetch_all(&state.db).await.unwrap_or_default();
    let pool = server_seats(state, id).await;
    (seat_holders(rows, pool, now, keep), pool)
}

/// An app that counts people: your own copy, a seat you hold, or a seat that's free (taken when
/// you really use the app: `take_person_seat`). Being in one of its spaces isn't enough.
async fn people_covered(state: &Shared, id: &str, uid: &str) -> bool {
    if crate::games::licenses::owns(state, id, uid).await {
        return true;
    }
    let (holders, pool) = person_seats(state, id).await;
    holders.iter().any(|h| h == uid) || (holders.len() as i64) < pool
}

/// Someone used an app that counts people: they take a seat (or keep theirs fresh). People with
/// their own copy never take one. Called after `access` let them in.
pub async fn take_person_seat(state: &Shared, id: &str, m: &Value, uid: &str) {
    if crate::games::is_free(m) || !counts_people(m) {
        return;
    }
    if crate::games::licenses::owns(state, id, uid).await {
        let _ = sqlx::query("DELETE FROM app_person_seats WHERE app = ? AND user_id = ?").bind(id).bind(uid).execute(&state.db).await;
        return;
    }
    let now = now_ms();
    let _ = sqlx::query("INSERT INTO app_person_seats (app, user_id, taken_at, last_at) VALUES (?, ?, ?, ?) ON CONFLICT(app, user_id) DO UPDATE SET last_at = excluded.last_at")
        .bind(id)
        .bind(uid)
        .bind(now)
        .bind(now)
        .execute(&state.db)
        .await;
}

/// Seats lent here for a paid app (unlimited: a very large number): server seats, or people
/// seats for an app that counts people.
pub async fn server_seats(state: &Shared, id: &str) -> i64 {
    crate::games::licenses::addon_pool(state, id).await
}

/// The app spaces that hold a server seat now, oldest first.
pub async fn seated_spaces(state: &Shared, id: &str) -> Vec<String> {
    let n = server_seats(state, id).await.max(0);
    sqlx::query_scalar("SELECT id FROM channels WHERE kind = 'app' AND app_id = ? ORDER BY created_at, id LIMIT ?").bind(id).bind(n).fetch_all(&state.db).await.unwrap_or_default()
}

/// May one more space of this app be added to a server here (free apps always; an app that
/// counts people too: its spaces use no seats, the people in them do).
pub async fn seat_for_new_space(state: &Shared, id: &str, m: &Value) -> Result<(), String> {
    if crate::games::is_free(m) || counts_people(m) {
        return Ok(());
    }
    let used: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM channels WHERE kind = 'app' AND app_id = ?").bind(id).fetch_one(&state.db).await.unwrap_or(0);
    if used < server_seats(state, id).await {
        Ok(())
    } else {
        Err("No server seats left for this app here. Someone who owns a server pack can lend more.".into())
    }
}

/// Remember who used an app (so it hears `person_removed` when they leave the Llamble).
pub async fn note_person(state: &Shared, app: &str, uid: &str) {
    static SEEN: Lazy<DashMap<String, i64>> = Lazy::new(Default::default);
    let k = format!("{app}|{uid}");
    let now = now_ms();
    if SEEN.get(&k).map(|t| now - *t < 3_600_000).unwrap_or(false) {
        return;
    }
    SEEN.insert(k, now);
    let _ = sqlx::query("INSERT INTO app_people (app, user_id, first_at, last_at) VALUES (?, ?, ?, ?) ON CONFLICT(app, user_id) DO UPDATE SET last_at = excluded.last_at")
        .bind(app)
        .bind(uid)
        .bind(now)
        .bind(now)
        .execute(&state.db)
        .await;
}

/// Requests per person per app per minute (the admin's setting), counted here.
pub fn rate_ok(app: &str, uid: &str, per_min: u32) -> bool {
    static WIN: Lazy<DashMap<String, (i64, u32)>> = Lazy::new(Default::default);
    let now = now_ms();
    let mut e = WIN.entry(format!("{app}|{uid}")).or_insert((now, 0));
    if now - e.0 >= 60_000 {
        *e = (now, 0);
    }
    e.1 += 1;
    e.1 <= per_min
}

/// Can this person manage apps here (install, remove, storage): the Master Admin and the
/// admins and managers who manage games.
pub fn manager(state: &Shared, auth: &AuthUser) -> bool {
    auth.is_admin || crate::games::manager(state, auth)
}

// ---------------------------------------------------------------- install and remove

/// Install an opened, store-signed package whose manifest says `kind: "app"` (games/mod.rs
/// sends apps here). A new version shuts the old one's server down first (`shutdown`), then
/// starts the new one on the same data.
pub async fn install_package(state: &Shared, by: &str, m: Value, publisher: String, files: &BTreeMap<String, Vec<u8>>, signed_manifest: &[u8], sig: &[u8]) -> ApiResult<Value> {
    check_manifest(&m, crate::games::platform_key()).map_err(AppError::bad)?;
    let id = m["id"].as_str().unwrap_or("").to_string();
    let version = m["version"].as_str().unwrap_or("").to_string();
    let dir = package_dir(state, &id, &version);
    let _ = tokio::fs::remove_dir_all(&dir).await;
    let files_dir = dir.join("files");
    for (name, data) in files {
        if name.contains("..") || name.starts_with('/') {
            return Err(AppError::bad("unsafe path in package"));
        }
        let path = files_dir.join(name);
        if let Some(p) = path.parent() {
            tokio::fs::create_dir_all(p).await.map_err(|_| AppError::bad("couldn't save the app"))?;
        }
        tokio::fs::write(&path, data).await.map_err(|_| AppError::bad("couldn't save the app"))?;
    }
    tokio::fs::write(dir.join("llamble-app.json"), signed_manifest).await.map_err(|_| AppError::bad("couldn't save the app"))?;
    tokio::fs::write(dir.join("llamble-app.sig"), hex::encode(sig)).await.map_err(|_| AppError::bad("couldn't save the app"))?;
    #[cfg(unix)]
    if let Some(rel) = m["server"]["builds"][crate::games::platform_key()].as_str() {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(files_dir.join(rel), std::fs::Permissions::from_mode(0o755));
    }
    // the old version's server finishes its writes and exits (shutdown) before the new one starts
    runtime::stop(&id).await;
    let old: Vec<String> = sqlx::query_scalar("SELECT version FROM app_packages WHERE id = ? AND version <> ?").bind(&id).bind(&version).fetch_all(&state.db).await.unwrap_or_default();
    sqlx::query("DELETE FROM app_packages WHERE id = ? AND version <> ?").bind(&id).bind(&version).execute(&state.db).await?;
    sqlx::query("INSERT OR REPLACE INTO app_packages (id, version, manifest, publisher, active, installed_at, installed_by) VALUES (?, ?, ?, ?, 1, ?, ?)")
        .bind(&id)
        .bind(&version)
        .bind(m.to_string())
        .bind(&publisher)
        .bind(now_ms())
        .bind(by)
        .execute(&state.db)
        .await?;
    sqlx::query("DELETE FROM app_removed WHERE id = ?").bind(&id).execute(&state.db).await?;
    MANIFESTS.remove(&id);
    for v in old {
        let _ = tokio::fs::remove_dir_all(package_dir(state, &id, &v)).await;
    }
    let started = runtime::ensure(state, &id).await;
    announce(state).await;
    Ok(json!({ "id": id, "version": version, "name": m["name"], "publisher": publisher, "kind": "app", "running": started.is_ok(), "error": started.err() }))
}

/// Remove an app. Its server is shut down and its app spaces go (they exist only while the app
/// is installed); its data and files are kept for 30 days ("waiting to be deleted", Restore).
pub async fn uninstall(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let (_, m) = app_or_404(&state, &id).await?;
    // its spaces close first, so the app hears place_closed
    places::remove_app_spaces(&state, &id).await;
    runtime::stop(&id).await;
    sqlx::query("UPDATE app_packages SET active = 0 WHERE id = ?").bind(&id).execute(&state.db).await?;
    let now = now_ms();
    sqlx::query("INSERT OR REPLACE INTO app_removed (id, name, removed_at, delete_after) VALUES (?, ?, ?, ?)")
        .bind(&id)
        .bind(m["name"].as_str().unwrap_or(&id))
        .bind(now)
        .bind(now + KEEP_REMOVED_MS)
        .execute(&state.db)
        .await?;
    // phone apps signed in to it are signed out
    sqlx::query("DELETE FROM app_devices WHERE app = ?").bind(&id).execute(&state.db).await?;
    gateway::drop_app(&id);
    MANIFESTS.remove(&id);
    announce(&state).await;
    Ok(Json(json!({ "ok": true, "delete_after": now + KEEP_REMOVED_MS })))
}

/// Bring back an app removed less than 30 days ago (its files and data are still here).
pub async fn restore(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let v: Option<String> = sqlx::query_scalar("SELECT version FROM app_packages WHERE id = ? ORDER BY installed_at DESC LIMIT 1").bind(&id).fetch_optional(&state.db).await?;
    let Some(v) = v else { return Err(AppError::not_found()) };
    if !package_dir(&state, &id, &v).exists() {
        return Err(AppError::bad("Its files are gone. Add it again from the store."));
    }
    sqlx::query("UPDATE app_packages SET active = 1 WHERE id = ? AND version = ?").bind(&id).bind(&v).execute(&state.db).await?;
    sqlx::query("DELETE FROM app_removed WHERE id = ?").bind(&id).execute(&state.db).await?;
    MANIFESTS.remove(&id);
    let started = runtime::ensure(&state, &id).await;
    announce(&state).await;
    Ok(Json(json!({ "ok": true, "running": started.is_ok(), "error": started.err() })))
}

/// Delete a removed app's data now (instead of waiting the 30 days).
pub async fn forget_now(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let removed: Option<i64> = sqlx::query_scalar("SELECT 1 FROM app_removed WHERE id = ?").bind(&id).fetch_optional(&state.db).await?;
    if removed.is_none() {
        return Err(AppError::bad("Remove the app first"));
    }
    forget(&state, &id).await;
    Ok(Json(json!({ "ok": true })))
}

/// An uninstalled app's time is up: its files, data and records go.
pub async fn forget(state: &Shared, id: &str) {
    runtime::stop(id).await;
    lobbies::remove_app(state, id).await;
    for q in [
        "DELETE FROM app_packages WHERE id = ?",
        "DELETE FROM app_removed WHERE id = ?",
        "DELETE FROM app_settings WHERE app = ?",
        "DELETE FROM app_keep WHERE app = ?",
        "DELETE FROM app_people WHERE app = ?",
        "DELETE FROM app_person_seats WHERE app = ?",
        "DELETE FROM app_person_removed WHERE app = ?",
        "DELETE FROM app_places WHERE app = ?",
        "DELETE FROM app_devices WHERE app = ?",
        "DELETE FROM app_bookmarks WHERE app = ?",
    ] {
        let _ = sqlx::query(q).bind(id).execute(&state.db).await;
    }
    MANIFESTS.remove(id);
    let _ = tokio::fs::remove_dir_all(abs(&state.cfg.data_dir).join("apps").join(id)).await;
    let _ = tokio::fs::remove_dir_all(data_dir(state, id)).await;
    bridge::drop_uploads(state, id).await;
    tracing::info!("app {id}: removed for good (files and data)");
}

pub async fn restart(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    app_or_404(&state, &id).await?;
    runtime::stop(&id).await;
    runtime::release(&id);
    let r = runtime::ensure(&state, &id).await;
    Ok(Json(json!({ "ok": r.is_ok(), "error": r.err() })))
}

pub async fn app_log(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    Ok(Json(json!({ "lines": runtime::log_lines(&id), "status": runtime::status(&id) })))
}

pub async fn announce(state: &Shared) {
    let online = state.hub.online_users();
    state.hub.send_users(&online, "APPS_UPDATE", &json!({}));
}

// ---------------------------------------------------------------- the Apps library

/// The phone app's link for an app: `<scheme>://connect?llamble=<this Llamble's address>`.
/// The scheme is the manifest's `phone.scheme`, else the last part of the app's id.
pub fn phone_scheme(m: &Value) -> Option<String> {
    let has_phone = m["phone"].is_object() || has_surface(m, "shortcut");
    if !has_phone {
        return None;
    }
    let s = m["phone"]["scheme"].as_str().map(str::to_string).unwrap_or_else(|| m["id"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("").to_string()).to_ascii_lowercase();
    (!s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '+' || c == '.') && s.starts_with(|c: char| c.is_ascii_lowercase())).then_some(s)
}

pub fn phone_link(state: &Shared, m: &Value) -> Option<String> {
    let scheme = phone_scheme(m)?;
    let addr = state.cfg.public_url.trim_end_matches('/').to_string();
    let enc: String = url::form_urlencoded::byte_serialize(addr.as_bytes()).collect();
    Some(format!("{scheme}://connect?llamble={enc}"))
}

/// One app as people see it in the library.
pub async fn app_json(state: &Shared, id: &str, version: &str, m: &Value, uid: &str) -> Value {
    let ok = access(state, id, m, uid).await;
    json!({
        "id": id, "version": version, "name": m["name"], "blurb": m["blurb"], "studio": m["studio"], "category": m["category"],
        "rating": crate::games::rating_of(m), "surfaces": m["surfaces"], "shortcuts": m["shortcuts"], "permissions": m["permissions"],
        "kids": has_perm(m, "kids"), "free": crate::games::is_free(m),
        "icon": m["icon"].as_str().map(|_| format!("/api/apps/{id}/icon?v={version}")),
        "phone": phone_link(state, m).map(|l| json!({ "link": l, "qr": format!("/api/apps/{id}/phone-qr.svg") })),
        "can_use": ok.is_ok(), "why": ok.err().map(|e| e.1),
        "status": runtime::status(id), "always_on": runtime::always_on(m),
    })
}

/// Home → Apps: installed apps this person may see (kids only see apps with `kids`; nobody
/// sees apps above their rating). Managers also see apps waiting to be deleted.
pub async fn list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let mut out = vec![];
    for id in installed_ids(&state).await {
        let Some((v, m)) = active(&state, &id).await else { continue };
        if auth.is_kid && !has_perm(&m, "kids") {
            continue;
        }
        if !crate::games::rating_allowed(&state, &auth.id, &m).await {
            continue;
        }
        out.push(app_json(&state, &id, &v, &m, &auth.id).await);
    }
    let is_manager = manager(&state, &auth);
    let removed: Vec<Value> = if is_manager {
        let rows: Vec<(String, String, i64, i64)> = sqlx::query_as("SELECT id, name, removed_at, delete_after FROM app_removed ORDER BY removed_at DESC").fetch_all(&state.db).await?;
        rows.into_iter().map(|(id, name, at, after)| json!({ "id": id, "name": name, "removed_at": at, "delete_after": after })).collect()
    } else {
        vec![]
    };
    Ok(Json(json!({ "apps": out, "manager": is_manager, "removed": removed, "store": crate::games::store::linked(&state).await.is_some() })))
}

/// The store's apps (for the people who add them): what's here already.
pub async fn store_browse(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    if crate::games::store::linked(&state).await.is_none() {
        return Ok(Json(json!({ "linked": false, "items": [] })));
    }
    let url = format!("{}/api/catalog", crate::games::store::store_url());
    let cat: Value = reqwest::Client::new().get(url).timeout(std::time::Duration::from_secs(20)).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?.json().await.map_err(|_| AppError::bad("The store's answer wasn't readable"))?;
    let installed = installed_ids(&state).await;
    let items: Vec<Value> = cat["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i["kind"] == "app")
        .map(|mut i| {
            i["installed"] = json!(i["package"].as_str().map(|p| installed.iter().any(|x| x == p)).unwrap_or(false));
            i
        })
        .collect();
    Ok(Json(json!({ "linked": true, "items": items })))
}

/// The app's icon (a picture its manifest names).
pub async fn icon(State(state): State<Shared>, _auth: AuthUser, Path(id): Path<String>) -> Response {
    let Some((v, m)) = active(&state, &id).await else { return StatusCode::NOT_FOUND.into_response() };
    let Some(rel) = m["icon"].as_str().filter(|p| !p.contains("..") && !p.starts_with('/')) else { return StatusCode::NOT_FOUND.into_response() };
    file_response(package_dir(&state, &id, &v).join("files").join(rel)).await
}

/// A QR code of the app's phone link (to scan with the phone).
pub async fn phone_qr(State(state): State<Shared>, _auth: AuthUser, Path(id): Path<String>) -> Response {
    let Some((_, m)) = active(&state, &id).await else { return StatusCode::NOT_FOUND.into_response() };
    let Some(link) = phone_link(&state, &m) else { return StatusCode::NOT_FOUND.into_response() };
    let Some(svg) = qr::svg(link.as_bytes()) else { return StatusCode::NOT_FOUND.into_response() };
    ([(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "private, max-age=3600")], svg).into_response()
}

// ---------------------------------------------------------------- bookmarks

#[derive(Deserialize)]
pub struct Bookmark {
    pub kind: String,
    pub app: String,
    #[serde(default)]
    pub target: String,
}

/// Your bookmarks on the left rail: apps, app spaces and launch shortcuts (synced across devices).
pub async fn bookmarks(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT kind, app, target FROM app_bookmarks WHERE user_id = ? ORDER BY position, created_at").bind(&auth.id).fetch_all(&state.db).await?;
    let mut out = vec![];
    for (kind, app, target) in rows {
        let Some((v, m)) = active(&state, &app).await else { continue };
        if auth.is_kid && !has_perm(&m, "kids") {
            continue;
        }
        let mut b = json!({ "kind": kind, "app": app, "target": target, "name": m["name"], "icon": m["icon"].as_str().map(|_| format!("/api/apps/{app}/icon?v={v}")) });
        if kind == "space" {
            let ch: Option<(String, Option<String>)> = sqlx::query_as("SELECT name, guild_id FROM channels WHERE id = ? AND kind = 'app'").bind(&target).fetch_optional(&state.db).await?;
            let Some((name, gid)) = ch else { continue };
            b["space"] = json!({ "id": target, "name": name, "guild_id": gid });
        }
        if kind == "lobby" {
            // a lobby you are no longer one of the people of isn't shown (or named)
            let Some(l) = lobbies::bookmark_json(&state, &target, &auth.id).await else { continue };
            b["lobby"] = l;
        }
        if kind == "shortcut" {
            let Some(s) = m["shortcuts"].as_array().and_then(|a| a.iter().find(|s| s["id"].as_str() == Some(target.as_str()))) else { continue };
            b["shortcut"] = s.clone();
        }
        out.push(b);
    }
    Ok(Json(json!({ "bookmarks": out })))
}

#[derive(Deserialize)]
pub struct SetBookmarks {
    pub bookmarks: Vec<Bookmark>,
}

pub async fn set_bookmarks(State(state): State<Shared>, auth: AuthUser, Json(r): Json<SetBookmarks>) -> ApiResult<Json<Value>> {
    if r.bookmarks.len() > 50 {
        return Err(AppError::bad("That's a lot of bookmarks. Remove some first."));
    }
    for b in &r.bookmarks {
        if !["app", "space", "shortcut", "lobby"].contains(&b.kind.as_str()) || !safe_id(&b.app) || b.target.len() > 80 {
            return Err(AppError::bad("bad bookmark"));
        }
        if b.kind == "lobby" && (!lobbies::valid_bookmark(&state, &b.app, &b.target).await || !lobbies::people_of(&state, &b.target).await.contains(&auth.id)) {
            return Err(AppError::bad("bad bookmark"));
        }
    }
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM app_bookmarks WHERE user_id = ?").bind(&auth.id).execute(&mut *tx).await?;
    let now = now_ms();
    for (i, b) in r.bookmarks.iter().enumerate() {
        sqlx::query("INSERT OR IGNORE INTO app_bookmarks (user_id, kind, app, target, position, created_at) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(&auth.id)
            .bind(&b.kind)
            .bind(&b.app)
            .bind(&b.target)
            .bind(i as i64)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    state.hub.send_user(&auth.id, "APP_BOOKMARKS", &json!({}));
    bookmarks(State(state), auth).await
}

// ---------------------------------------------------------------- the screens' files

type HmacSha256 = Hmac<Sha256>;

fn sign(state: &Shared, payload: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(&state.secret).expect("hmac key");
    mac.update(b"app-files:");
    mac.update(payload.as_bytes());
    B64.encode(mac.finalize().into_bytes())
}

/// A signed address the frame loads the app's screens from (the token is in the path, so the
/// screens' own relative loads carry it; the sandboxed frame never sees anyone's sign-in).
/// For one person, one app version, 12 hours.
pub fn files_base(state: &Shared, uid: &str, id: &str, version: &str) -> String {
    let payload = format!("{}|{}|{}|{}", uid, id, version, now_ms() + 12 * 3600 * 1000);
    format!("/apps/files/{}.{}/", B64.encode(payload.as_bytes()), sign(state, &payload))
}

/// The app's screens: only files in its web build's folder.
pub async fn serve(State(state): State<Shared>, Path((token, path)): Path<(String, String)>) -> Response {
    let bad = || (StatusCode::NOT_FOUND, "not found").into_response();
    let Some((p64, sig)) = token.split_once('.') else { return bad() };
    let Ok(pb) = B64.decode(p64) else { return bad() };
    let payload = String::from_utf8_lossy(&pb).to_string();
    let expect = sign(&state, &payload);
    if expect.len() != sig.len() || !crate::games::subtle_eq(expect.as_bytes(), sig.as_bytes()) {
        return bad();
    }
    let parts: Vec<&str> = payload.split('|').collect();
    if parts.len() != 4 || parts[3].parse::<i64>().map(|t| t < now_ms()).unwrap_or(true) {
        return (StatusCode::GONE, "expired").into_response();
    }
    let (id, version) = (parts[1], parts[2]);
    if path.contains("..") || path.starts_with('/') || path.contains('\\') {
        return bad();
    }
    let Some((v, m)) = active(&state, id).await else { return bad() };
    if v != version {
        return bad();
    }
    let entry = m["client"]["web"].as_str().unwrap_or("");
    let dir = entry.rfind('/').map(|i| &entry[..=i]).unwrap_or("");
    if dir.is_empty() || !path.starts_with(dir) {
        return bad();
    }
    file_response(package_dir(&state, id, version).join("files").join(&path)).await
}

pub fn content_type(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A file for the app's frame: CORS for everyone (the sandboxed frame's origin is "null", and
/// module scripts and fonts are CORS loads), never sniffed.
pub async fn file_response(file: PathBuf) -> Response {
    let Ok(f) = tokio::fs::File::open(&file).await else { return (StatusCode::NOT_FOUND, "not found").into_response() };
    let meta = f.metadata().await.ok();
    if meta.as_ref().map(|m| !m.is_file()).unwrap_or(true) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let len = meta.map(|m| m.len()).unwrap_or(0);
    let mut r = Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(f)));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(&file)));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    r
}

/// This Llamble as apps see it: {id, name} (the name is its address without the scheme).
pub async fn llamble_info(state: &Shared) -> Value {
    json!({ "id": crate::identity::get(state).await.id, "name": crate::identity::default_name(&state.cfg.public_url) })
}

/// ISO time with milliseconds (the protocol's times: "left at" and "created at" in the same
/// second must still sort).
pub fn iso(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms).map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn person_seats_go_to_who_came_first_and_free_up_when_unused() {
        let day = 86_400_000;
        let rows = || vec![("c".to_string(), 30, 40 * day), ("a".to_string(), 10, 40 * day), ("b".to_string(), 20, 5 * day)];
        // two seats, everyone recent: the first two who took one
        assert_eq!(seat_holders(rows(), 2, 20 * day, 30 * day), ["a", "b"]);
        // b hasn't opened it for 30 days: the seat is free again, c holds it
        assert_eq!(seat_holders(rows(), 2, 36 * day, 30 * day), ["a", "c"]);
        assert!(seat_holders(rows(), 0, 20 * day, 30 * day).is_empty());
        assert_eq!(seat_holders(rows(), 1_000_000, 20 * day, 30 * day).len(), 3);
        assert!(counts_people(&serde_json::json!({ "counts": "people" })) && !counts_people(&serde_json::json!({ "counts": "servers" })) && !counts_people(&serde_json::json!({})));
    }

    fn manifest() -> Value {
        json!({
            "id": "test.notes", "kind": "app", "version": "1.0.0", "protocol": PROTOCOL, "name": "Notes",
            "storage": [{"kind": "notes", "name": "Notes", "keep": "forever"}, {"kind": "photos", "name": "Photos", "keep": "1y"}],
            "client": {"web": "client/web/index.html"},
            "server": {"builds": {"linux-x64": "server/linux/notes", "windows-x64": "server/windows/notes.exe"}},
            "permissions": ["uploads", "kids"], "surfaces": ["library", "space", "shortcut"],
        })
    }

    #[test]
    fn keep_times() {
        assert_eq!(parse_keep("30d"), Some(30 * 86_400_000));
        assert_eq!(parse_keep("6m"), Some(180 * 86_400_000));
        assert_eq!(parse_keep("2y"), Some(730 * 86_400_000));
        assert_eq!(parse_keep("forever"), None);
        assert_eq!(parse_keep("0d"), None);
        assert_eq!(parse_keep("d"), None);
        assert_eq!(parse_keep("3w"), None);
        assert!(valid_keep("forever") && valid_keep("1y") && !valid_keep("soon") && !valid_keep(""));
    }

    #[test]
    fn manifests() {
        let m = manifest();
        assert!(check_manifest(&m, "linux-x64").is_ok());
        assert!(check_manifest(&m, "macos").unwrap_err().contains("no server"));
        let mut no_storage = m.clone();
        no_storage.as_object_mut().unwrap().remove("storage");
        assert!(check_manifest(&no_storage, "linux-x64").unwrap_err().contains("storage"));
        let mut empty = m.clone();
        empty["storage"] = json!([]);
        assert!(check_manifest(&empty, "linux-x64").is_err());
        let mut twice = m.clone();
        twice["storage"] = json!([{"kind": "a", "keep": "1y"}, {"kind": "a", "keep": "1y"}]);
        assert!(check_manifest(&twice, "linux-x64").is_err());
        let mut bad_keep = m.clone();
        bad_keep["storage"][0]["keep"] = json!("a while");
        assert!(check_manifest(&bad_keep, "linux-x64").is_err());
        let mut reserved = m.clone();
        reserved["storage"][0]["kind"] = json!("_kept");
        assert!(check_manifest(&reserved, "linux-x64").is_err());
        let mut game = m.clone();
        game["kind"] = json!("game");
        assert!(check_manifest(&game, "linux-x64").is_err());
        let mut proto = m.clone();
        proto["protocol"] = json!("llamble-app/2");
        assert!(check_manifest(&proto, "linux-x64").unwrap_err().contains("newer Llamble"));
        let mut escape = m.clone();
        escape["client"]["web"] = json!("client/../../etc/passwd");
        assert!(check_manifest(&escape, "linux-x64").is_err());
        assert!(has_perm(&m, "kids") && !has_perm(&m, "web_lookups"));
        assert!(has_surface(&m, "space") && !has_surface(&m, "desk"));
        assert_eq!(storage_kinds(&m), vec![("notes".to_string(), "forever".to_string()), ("photos".to_string(), "1y".to_string())]);
    }

    #[test]
    fn phone_links() {
        let mut m = manifest();
        assert_eq!(phone_scheme(&m).as_deref(), Some("notes"));
        m["phone"] = json!({"scheme": "NotesApp"});
        assert_eq!(phone_scheme(&m).as_deref(), Some("notesapp"));
        m["phone"] = json!({"scheme": "bad scheme"});
        assert_eq!(phone_scheme(&m), None);
        let mut none = manifest();
        none["surfaces"] = json!(["library"]);
        assert_eq!(phone_scheme(&none), None);
    }

    #[test]
    fn rates() {
        for _ in 0..5 {
            assert!(rate_ok("t.app", "u_rate", 5));
        }
        assert!(!rate_ok("t.app", "u_rate", 5));
        assert!(rate_ok("t.app", "u_other", 5));
    }

    #[test]
    fn times_have_milliseconds() {
        assert_eq!(iso(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type(std::path::Path::new("a/index-x.css")), "text/css; charset=utf-8");
        assert_eq!(content_type(std::path::Path::new("a/b.JS")), "text/javascript; charset=utf-8");
        assert_eq!(content_type(std::path::Path::new("a/b")), "application/octet-stream");
    }
}
