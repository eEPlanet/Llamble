//! Games module: installed game packages (.llgame), licenses and seats, the game files the
//! apps load, and lobbies (lobby.rs) whose games run in the package's referee (referee.rs).
//!
//! Off by default. Instance staff turn it on by linking a Llamble Store account (store.rs),
//! then add games from the store with one click. Members link their own accounts (account.rs)
//! to bring the games and seat packs they own. The store signs every package it lists, and
//! this server checks that signature (the store's key, learned when linking) before anything
//! is unpacked. Nobody here ever handles a publisher's key.

pub mod account;
pub mod blobs;
pub mod hosting;
pub mod hostlink;
pub mod lobby;
pub mod referee;
pub mod rt;
pub mod stats;
pub mod store;
pub mod tournament;
pub mod voice;

use crate::error::{now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine;
use dashmap::DashMap;
use ed25519_dalek::{Signature, Verifier};
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS game_packages (
    id TEXT NOT NULL,
    version TEXT NOT NULL,
    manifest TEXT NOT NULL,
    publisher TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    installed_at INTEGER NOT NULL,
    installed_by TEXT,
    PRIMARY KEY (id, version)
);
CREATE TABLE IF NOT EXISTS game_licenses (
    id TEXT PRIMARY KEY,           -- the store's license id
    package_id TEXT NOT NULL,
    owner_kind TEXT NOT NULL,      -- instance | user
    owner_id TEXT,                 -- the user, for personal licenses
    seats INTEGER NOT NULL,
    lent_to TEXT,                  -- 'instance' while a personal license is lent here
    data TEXT NOT NULL,
    added_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_game_licenses ON game_licenses(package_id);
CREATE TABLE IF NOT EXISTS game_store (
    k TEXT PRIMARY KEY,
    v TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS game_suggestions (
    id TEXT PRIMARY KEY,
    slug TEXT NOT NULL,
    title TEXT NOT NULL,
    user_id TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
"#,
    )
    .execute(&state.db)
    .await;
    let _ = sqlx::query("ALTER TABLE game_licenses ADD COLUMN min_seats INTEGER NOT NULL DEFAULT 1").execute(&state.db).await;
    account::init(state).await;
    stats::init(state).await;
    rt::init(state).await;
    blobs::init(state).await;
    hosting::init(state).await;
    voice::init(state);
    lobby::start_ticker(state.clone());
}

pub fn enabled(state: &Shared) -> bool {
    state.s().games_enabled
}

pub(crate) fn require_enabled(state: &Shared) -> ApiResult<()> {
    if enabled(state) {
        Ok(())
    } else {
        Err(AppError::forbidden_msg("Games are turned off on this instance"))
    }
}

pub fn platform_key() -> &'static str {
    if cfg!(windows) {
        "windows-x64"
    } else {
        "linux-x64"
    }
}

fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !s.starts_with('.')
}

pub fn package_dir(state: &Shared, id: &str, version: &str) -> PathBuf {
    state.cfg.data_dir.join("games").join(id).join(version)
}

static MANIFESTS: Lazy<DashMap<String, Value>> = Lazy::new(Default::default);

pub async fn manifest_of(state: &Shared, id: &str, version: &str) -> Option<Value> {
    let k = referee::key(id, version);
    if let Some(m) = MANIFESTS.get(&k) {
        return Some(m.clone());
    }
    let raw: Option<String> = sqlx::query_scalar("SELECT manifest FROM game_packages WHERE id = ? AND version = ?").bind(id).bind(version).fetch_optional(&state.db).await.ok().flatten();
    let m: Value = serde_json::from_str(&raw?).ok()?;
    MANIFESTS.insert(k, m.clone());
    Some(m)
}

/// The version people start new lobbies with.
pub async fn active(state: &Shared, id: &str) -> Option<(String, Value)> {
    let v: Option<String> = sqlx::query_scalar("SELECT version FROM game_packages WHERE id = ? AND active = 1 ORDER BY installed_at DESC LIMIT 1").bind(id).fetch_optional(&state.db).await.ok().flatten();
    let v = v?;
    let m = manifest_of(state, id, &v).await?;
    Some((v, m))
}

/// A free package needs no seats. Paid ones say "license": "paid" in the manifest.
pub fn is_free(m: &Value) -> bool {
    m["license"].as_str() != Some("paid")
}

pub fn game_of<'a>(m: &'a Value, game: &str) -> Option<&'a Value> {
    m["games"].as_array()?.iter().find(|g| g["id"].as_str() == Some(game))
}

/// Age ratings, lowest first: Everyone, Everyone 10+, Teen, Mature 17+, Adults only. Rated by
/// the publisher (manifest `rating`, per game or for the whole package).
pub const RATINGS: [&str; 5] = ["e", "e10", "t", "m", "ao"];

fn rating_rank(r: &str) -> usize {
    RATINGS.iter().position(|x| *x == r).unwrap_or(2)
}

/// A game's rating: its own, else the package's (the store copies it into each game). A game
/// without one counts as Everyone if it says it's for kids (`kids_ok`), otherwise as Teen.
pub fn rating_of(g: &Value) -> &'static str {
    match g["rating"].as_str().and_then(|r| RATINGS.iter().find(|x| **x == r)) {
        Some(r) => r,
        None if g["kids_ok"].as_bool().unwrap_or(false) => "e",
        None => "t",
    }
}

/// May this person see and play this game: at or under the Master Admin's highest rating, and
/// for a kid also under their guardian's.
pub async fn rating_allowed(state: &Shared, uid: &str, g: &Value) -> bool {
    let r = rating_rank(rating_of(g));
    if r > rating_rank(&crate::settings::get(state).await.games_max_rating) {
        return false;
    }
    if crate::kids::is_kid(state, uid).await {
        return r <= rating_rank(&crate::kids::settings(state, uid).await.games_max_rating);
    }
    true
}

/// The client platforms a package can have a build for.
pub const CLIENT_PLATFORMS: [&str; 4] = ["web", "windows-x64", "macos", "linux-x64"];

/// A package's build for one platform: (entry, folder). The store writes every build into the
/// signed manifest's `client_builds` with its files' hashes. Older packages only have `client`
/// ({"web": path} or a bare path): their web build still works; native builds need the hashes.
pub fn client_build(m: &Value, platform: &str) -> Option<(String, String)> {
    let b = &m["client_builds"][platform];
    if let (Some(entry), Some(dir)) = (b["entry"].as_str(), b["dir"].as_str()) {
        return Some((entry.to_string(), dir.to_string()));
    }
    if platform != "web" {
        return None;
    }
    let entry = m["client"]["web"].as_str().or(m["client"].as_str())?;
    let dir = entry.rfind('/').map(|i| entry[..=i].to_string()).unwrap_or_default();
    Some((entry.to_string(), dir))
}

/// The platforms this package has a client build for (web first).
pub fn client_platforms(m: &Value) -> Vec<&'static str> {
    CLIENT_PLATFORMS.into_iter().filter(|p| client_build(m, p).is_some()).collect()
}

/// May a token for `platform` read `path`: only that build's own folder (and never a file that
/// sits in another platform's folder, for older packages whose web folder is client/ itself).
fn build_allows(m: &Value, platform: &str, path: &str) -> bool {
    let Some((_, dir)) = client_build(m, platform) else { return false };
    if !path.starts_with("client/") || !path.starts_with(&dir) {
        return false;
    }
    !CLIENT_PLATFORMS.iter().filter(|p| **p != platform).filter_map(|p| client_build(m, p)).any(|(_, d)| d.len() > dir.len() && path.starts_with(&d))
}

// ---------------------------------------------------------------- packages

/// A 32-byte key written as hex or base64.
pub fn decode_key(k: &str) -> Option<[u8; 32]> {
    let k = k.trim();
    let b = hex::decode(k).ok().or_else(|| base64::engine::general_purpose::STANDARD.decode(k).ok())?;
    b.try_into().ok()
}

fn sha_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// Opens a .llgame: checks the publisher's signature and every file's hash.
/// (Encrypted packages need the instance's key: not yet.)
/// Returns the manifest, its publisher, the files, and the signed manifest's bytes and signature
/// (kept beside the files, so the desktop apps can check a native build for themselves).
async fn open_package(state: &Shared, bytes: &[u8]) -> Result<(Value, String, BTreeMap<String, Vec<u8>>, Vec<u8>, Vec<u8>), String> {
    let store_key = store::key(state).await.ok_or("Link this Llamble to your Llamble account first")?;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| "That isn't a game package (.llgame)".to_string())?;
    let mut manifest = None;
    let mut sig = None;
    let mut files = BTreeMap::new();
    for i in 0..z.len() {
        let mut entry = z.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().to_string();
        if name.contains("..") || name.starts_with('/') || name.contains('\\') {
            return Err(format!("unsafe path in package: {name}"));
        }
        if entry.is_dir() {
            continue;
        }
        let mut buf = vec![];
        entry.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        if name == "llamble-game.json" {
            manifest = Some(buf);
        } else if name == "llamble-game.sig" {
            sig = Some(hex::decode(String::from_utf8_lossy(&buf).trim()).map_err(|_| "bad signature file".to_string())?);
        } else if let Some(n) = name.strip_prefix("files/") {
            files.insert(n.to_string(), buf);
        }
    }
    let manifest = manifest.ok_or("the package has no manifest")?;
    let sig_bytes = sig.ok_or("the package isn't signed")?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| "bad signature".to_string())?;
    store_key.verify(&manifest, &sig).map_err(|_| "The package isn't signed by the Llamble Store".to_string())?;
    let m: Value = serde_json::from_slice(&manifest).map_err(|_| "bad manifest".to_string())?;
    if m["encrypted"].as_bool().unwrap_or(false) {
        return Err("Encrypted packages aren't supported yet".into());
    }
    let listing = m["files"].as_object().ok_or("the manifest lists no files")?;
    for (name, info) in listing {
        let data = files.get(name).ok_or(format!("missing file {name}"))?;
        if sha_hex(data) != info["sha256"].as_str().unwrap_or("") {
            return Err(format!("file {name} was changed"));
        }
    }
    if listing.len() != files.len() {
        return Err("the package has files that aren't in its manifest".into());
    }
    let publisher = m["publisher"].as_str().unwrap_or("").to_string();
    Ok((m, publisher, files, manifest, sig_bytes))
}

/// Can this person manage games here: the Master Admin, and the admins and named managers the
/// Master Admin allows.
pub fn manager(state: &Shared, auth: &AuthUser) -> bool {
    let s = state.s();
    auth.is_master || (auth.is_admin && s.games_admins_manage) || s.game_managers.iter().any(|u| *u == auth.id)
}

/// Can this person approve (or decline) seat packs members lend to this Llamble: the Master
/// Admin; admins if allowed to manage games; named managers if also allowed to approve.
pub fn approver(state: &Shared, auth: &AuthUser) -> bool {
    let s = state.s();
    auth.is_master || (auth.is_admin && s.games_admins_manage) || (s.games_managers_approve && s.game_managers.iter().any(|u| *u == auth.id))
}

/// Install a package from a file (the store-signed .llgame is the request body).
pub async fn install(State(state): State<Shared>, auth: AuthUser, body: Bytes) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    Ok(Json(install_bytes(&state, &auth.id, &body).await?))
}

pub async fn install_bytes(state: &Shared, by: &str, body: &[u8]) -> ApiResult<Value> {
    let state = state.clone();
    let (m, publisher, files, signed_manifest, sig) = open_package(&state, body).await.map_err(AppError::bad)?;
    let id = m["id"].as_str().unwrap_or("").to_string();
    let version = m["version"].as_str().unwrap_or("").to_string();
    if !safe(&id) || !safe(&version) {
        return Err(AppError::bad("The package's id or version isn't valid"));
    }
    let dir = package_dir(&state, &id, &version);
    let _ = tokio::fs::remove_dir_all(&dir).await;
    for (name, data) in &files {
        let path = dir.join("files").join(name);
        if !path.starts_with(dir.join("files")) {
            return Err(AppError::bad("unsafe path in package"));
        }
        if let Some(p) = path.parent() {
            tokio::fs::create_dir_all(p).await.map_err(|_| AppError::bad("couldn't save the game"))?;
        }
        tokio::fs::write(&path, data).await.map_err(|_| AppError::bad("couldn't save the game"))?;
    }
    // the store's signed manifest, exactly as signed (the desktop apps check native builds with it)
    tokio::fs::write(dir.join("llamble-game.json"), &signed_manifest).await.map_err(|_| AppError::bad("couldn't save the game"))?;
    tokio::fs::write(dir.join("llamble-game.sig"), hex::encode(&sig)).await.map_err(|_| AppError::bad("couldn't save the game"))?;
    #[cfg(unix)]
    for builds in [&m["server"]["builds"], &m["server"]["dedicated"]["builds"]] {
        if let Some(rel) = builds[platform_key()].as_str() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir.join("files").join(rel), std::fs::Permissions::from_mode(0o755));
        }
    }
    let now = now_ms();
    sqlx::query("UPDATE game_packages SET active = 0 WHERE id = ?").bind(&id).execute(&state.db).await?;
    sqlx::query("INSERT OR REPLACE INTO game_packages (id, version, manifest, publisher, active, installed_at, installed_by) VALUES (?, ?, ?, ?, 1, ?, ?)")
        .bind(&id)
        .bind(&version)
        .bind(m.to_string())
        .bind(&publisher)
        .bind(now)
        .bind(by)
        .execute(&state.db)
        .await?;
    MANIFESTS.remove(&referee::key(&id, &version));
    announce(&state).await;
    Ok(json!({ "id": id, "version": version, "name": m["name"], "publisher": publisher }))
}

/// Instance staff remove a package. Lobbies already playing it keep their files until they close.
pub async fn uninstall(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let versions: Vec<String> = sqlx::query_scalar("SELECT version FROM game_packages WHERE id = ?").bind(&id).fetch_all(&state.db).await?;
    sqlx::query("DELETE FROM game_packages WHERE id = ?").bind(&id).execute(&state.db).await?;
    lobby::close_package(&state, &id).await;
    rt::stop_package(&id);
    for v in versions {
        referee::stop(&id, &v);
        MANIFESTS.remove(&referee::key(&id, &v));
        let _ = tokio::fs::remove_dir_all(package_dir(&state, &id, &v)).await;
    }
    announce(&state).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn announce(state: &Shared) {
    let online = state.hub.online_users();
    state.hub.send_users(&online, "GAMES_UPDATE", &json!({}));
}

/// Home → Games and the side panel's game hubs: installed games and what's happening in them.
pub async fn list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !enabled(&state) {
        return Ok(Json(json!({ "enabled": false, "packages": [], "manager": manager(&state, &auth) })));
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT id, version, publisher FROM game_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await?;
    // games above the Master Admin's highest rating (or a kid's guardian's) don't show
    let mut max_rank = rating_rank(&crate::settings::get(&state).await.games_max_rating);
    if auth.is_kid {
        max_rank = max_rank.min(rating_rank(&crate::kids::settings(&state, &auth.id).await.games_max_rating));
    }
    let mut out = vec![];
    let hmode = state.s().games_hosting;
    for (id, version, publisher) in rows {
        let Some(m) = manifest_of(&state, &id, &version).await else { continue };
        let games: Vec<Value> = m["games"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|g| rating_rank(rating_of(g)) <= max_rank)
            .map(|g| {
                json!({
                    "id": g["id"], "name": g["name"], "blurb": g["blurb"], "slots": g["slots"], "options": g["options"], "bots": g["bots"], "rating": rating_of(&g), "genres": g["genres"],
                    "competitive": g["competitive"].as_bool().unwrap_or(false), "rotations": lobby::rotations(&g),
                    "spectate_modes": lobby::spectate_modes(&g), "stats": stats::stat_defs(&g),
                    "achievements": g["achievements"].as_array().map(|a| a.len()).unwrap_or(0), "levels": g["levels"].is_object(),
                    // how it's hosted here (Llamble-run, a player's PC, or not available here)
                    "hosting": hosting::library_state(&hmode, hosting::exception(&state, &id, g["id"].as_str().unwrap_or("")), &hosting::hosting_of(&m, g["id"].as_str().unwrap_or("")), false),
                })
            })
            .collect();
        if games.is_empty() {
            continue;
        }
        let seats = lobby::seat_summary(&state, &id, &m, &auth.id).await;
        let activity = lobby::activity(&id).await;
        // native builds need the store's signed manifest kept beside the files (installed by
        // an older Llamble: only the web build until it's added again)
        let signed = package_dir(&state, &id, &version).join("llamble-game.sig").exists();
        let builds: Vec<&str> = client_platforms(&m).into_iter().filter(|p| *p == "web" || signed).collect();
        out.push(json!({
            "id": id, "version": version, "name": m["name"], "studio": m["studio"], "publisher": publisher,
            "web": client_build(&m, "web").is_some(), "builds": builds, "games": games, "free": is_free(&m),
            "seats": seats, "playing": activity.0, "lobbies": activity.1,
        }));
    }
    Ok(Json(json!({ "enabled": true, "packages": out, "manager": manager(&state, &auth), "my_lobby": lobby::lobby_of(&auth.id).await })))
}

// ---------------------------------------------------------------- the game's files

type HmacSha256 = Hmac<Sha256>;

fn sign(state: &Shared, payload: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(&state.secret).expect("hmac key");
    mac.update(b"game-files:");
    mac.update(payload.as_bytes());
    B64.encode(mac.finalize().into_bytes())
}

#[derive(Deserialize, Default)]
pub struct PlayQ {
    /// web (the default) | windows-x64 | macos | linux-x64
    #[serde(default)]
    pub platform: Option<String>,
}

/// An address the app loads the game from. The token is in the path, so the game's own
/// relative loads (the .pck, the .wasm) carry it without cookies (the game frame can't see the
/// user's sign-in). A token is for one platform's build and reads only that build's files.
/// The desktop apps ask for their own platform (?platform=windows-x64): `base` is where its
/// files are, and `base` + llamble-game.json / llamble-game.sig is the store's signed manifest
/// they check every file against before running anything.
pub async fn play_url(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Query(q): Query<PlayQ>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let (version, m) = active(&state, &id).await.ok_or_else(AppError::not_found)?;
    let platform = q.platform.unwrap_or_else(|| "web".into());
    if !CLIENT_PLATFORMS.contains(&platform.as_str()) {
        return Err(AppError::bad("Unknown platform"));
    }
    let Some((entry, _)) = client_build(&m, &platform) else {
        return Err(AppError::bad(if platform == "web" { "This game has no web version" } else { "This game has no build for this computer" }));
    };
    if platform != "web" && !package_dir(&state, &id, &version).join("llamble-game.sig").exists() {
        // installed before Llamble kept the signed manifest: add it again from the store
        return Err(AppError::bad("This game has no build for this computer"));
    }
    let payload = format!("{}|{}|{}|{}|{}", auth.id, id, version, now_ms() + 12 * 3600 * 1000, platform);
    let token = format!("{}.{}", B64.encode(payload.as_bytes()), sign(&state, &payload));
    Ok(Json(json!({ "url": format!("/games/play/{token}/{entry}"), "base": format!("/games/play/{token}/"), "entry": entry, "version": version, "platform": platform })))
}

/// Where the host's app downloads the game's server build for its computer (player-hosted):
/// a signed address like the clients', for `server:<platform>` that reads only that server
/// build's folder (and the signed manifest to check it with). For the host only, 12 hours.
/// (Layers 3 and 6 of the protection plan, the build sealed per license and kept locked on the
/// host's PC, aren't wired yet: the build is checked against the store's signature only.)
pub fn host_build_base(state: &Shared, user: &str, id: &str, version: &str, platform: &str) -> String {
    let payload = format!("{}|{}|{}|{}|server:{}", user, id, version, now_ms() + 12 * 3600 * 1000, platform);
    format!("/games/play/{}.{}/", B64.encode(payload.as_bytes()), sign(state, &payload))
}

/// The folders a server build lives in for `platform` (the dedicated server's, the referee's).
fn server_dirs(m: &Value, platform: &str) -> Vec<String> {
    let mut out = vec![];
    for b in [&m["server"]["builds"], &m["server"]["dedicated"]["builds"]] {
        if let Some(rel) = b[platform].as_str() {
            let dir = rel.rfind('/').map(|i| rel[..=i].to_string()).unwrap_or_default();
            if dir.starts_with("server/") {
                out.push(dir);
            }
        }
    }
    out
}

/// The store's public key (the one game packages are checked with), for the desktop apps'
/// own check of a native build. Public: it's a public key.
pub async fn store_key(State(state): State<Shared>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let k = store::key(&state).await.ok_or_else(AppError::not_found)?;
    Ok(Json(json!({ "key": hex::encode(k.to_bytes()) })))
}

pub async fn serve(State(state): State<Shared>, Path((token, path)): Path<(String, String)>) -> Response {
    let bad = || (StatusCode::NOT_FOUND, "not found").into_response();
    let Some((p64, sig)) = token.split_once('.') else { return bad() };
    let Ok(pb) = B64.decode(p64) else { return bad() };
    let payload = String::from_utf8_lossy(&pb).to_string();
    let expect = sign(&state, &payload);
    if expect.len() != sig.len() || !subtle_eq(expect.as_bytes(), sig.as_bytes()) {
        return bad();
    }
    let parts: Vec<&str> = payload.split('|').collect();
    if !(parts.len() == 4 || parts.len() == 5) || parts[3].parse::<i64>().map(|t| t < now_ms()).unwrap_or(true) {
        return (StatusCode::GONE, "expired").into_response();
    }
    let (id, version) = (parts[1], parts[2]);
    // tokens from before per-platform builds are web tokens
    let platform = parts.get(4).copied().unwrap_or("web");
    if path.contains("..") || path.starts_with('/') || path.contains('\\') {
        return bad();
    }
    let dir = package_dir(&state, id, version);
    let file = if platform != "web" && (path == "llamble-game.json" || path == "llamble-game.sig") {
        // the store's signed manifest, for the desktop app's own check
        dir.join(&path)
    } else if let Some(sp) = platform.strip_prefix("server:") {
        // the host's app: only the server build for its computer
        let Some(m) = manifest_of(&state, id, version).await else { return bad() };
        if !server_dirs(&m, sp).iter().any(|d| path.starts_with(d.as_str())) {
            return bad();
        }
        dir.join("files").join(&path)
    } else {
        // only this platform's client files: never the referee, never another platform's build
        let Some(m) = manifest_of(&state, id, version).await else { return bad() };
        if !build_allows(&m, platform, &path) {
            return bad();
        }
        dir.join("files").join(&path)
    };
    let Ok(f) = tokio::fs::File::open(&file).await else { return bad() };
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let ct = match file.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        _ => "application/octet-stream",
    };
    // streamed: native builds can be large
    let mut r = Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(f)));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    // the game frame is sandboxed (its own origin), so its loads are cross-origin
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    r
}

/// Pictures a package's manifest points at (achievement pictures, store art in "media"), for
/// Llamble's own screens: only image files the manifest names, from the active version.
pub async fn media(State(state): State<Shared>, _auth: AuthUser, Path((package, path)): Path<(String, String)>) -> Response {
    let bad = || (StatusCode::NOT_FOUND, "not found").into_response();
    if path.contains("..") || path.starts_with('/') || path.contains('\\') {
        return bad();
    }
    let Some((version, m)) = active(&state, &package).await else { return bad() };
    if !media_paths(&m).iter().any(|p| p == &path) {
        return bad();
    }
    let ct = match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => return bad(),
    };
    let file = package_dir(&state, &package, &version).join("files").join(&path);
    let Ok(bytes) = tokio::fs::read(&file).await else { return bad() };
    if bytes.len() > 8 * 1024 * 1024 {
        return bad();
    }
    let mut r = Response::new(Body::from(bytes));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    // a picture, never a page: no scripts even if someone opens an SVG directly
    h.insert("content-security-policy", HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"));
    r
}

/// Every picture path a manifest names: each game's achievement pictures, and "media" lists
/// (package-level and per game) for art.
pub fn media_paths(m: &Value) -> Vec<String> {
    let mut out = vec![];
    let mut take = |v: &Value| {
        if let Some(s) = v.as_str() {
            out.push(s.trim_start_matches("./").to_string());
        }
    };
    for x in m["media"].as_array().into_iter().flatten() {
        take(x);
    }
    for g in m["games"].as_array().into_iter().flatten() {
        for a in g["achievements"].as_array().into_iter().flatten() {
            take(&a["picture"]);
        }
        for x in g["media"].as_array().into_iter().flatten() {
            take(x);
        }
    }
    out
}

fn subtle_eq(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------------------------------------------------------------- lobby calls

#[derive(Deserialize)]
pub struct CallReq {
    pub package: String,
    pub msg: Value,
}

/// Every lobby call from a game (relayed by the app). Answers come back as GAME events;
/// this response only says whether the call was accepted.
pub async fn call(State(state): State<Shared>, auth: AuthUser, Json(req): Json<CallReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    match lobby::call(&state, &auth, &req.package, req.msg).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err((code, message)) => {
            lobby::send(&state, &auth.id, &req.package, json!({ "op": "error", "code": code, "message": message }));
            Ok(Json(json!({ "ok": false, "code": code, "message": message })))
        }
    }
}

#[derive(Deserialize)]
pub struct InviteReq {
    pub lobby: String,
    pub users: Vec<String>,
}

/// Invite people to a lobby (from Llamble's own invite picker; games never see friend lists).
pub async fn invite(State(state): State<Shared>, auth: AuthUser, Json(req): Json<InviteReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    lobby::invite(&state, &auth.id, &req.lobby, &req.users).await.map_err(|(_, m)| AppError::bad(m))?;
    Ok(Json(json!({ "ok": true })))
}

/// The lobby space in the app (outside the game): the same lobby.
pub async fn get_lobby(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let l = lobby::lobby_for(&state, &id, &auth).await.ok_or_else(AppError::not_found)?;
    Ok(Json(l))
}

#[derive(Deserialize)]
pub struct LobbiesQ {
    pub channel: Option<String>,
    /// show Adults only games' lobbies (off unless they turned it on)
    #[serde(default)]
    pub adult: bool,
}

/// Lobbies on this Llamble, in every game here (see `lobby::visible`); `?channel=` only those
/// started from that call, chat or voice room (its Join buttons).
pub async fn lobbies(State(state): State<Shared>, auth: AuthUser, Query(q): Query<LobbiesQ>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    Ok(Json(json!({ "lobbies": lobby::lobbies_for(&state, &auth, q.channel.as_deref(), q.adult).await })))
}

// ---------------------------------------------------------------- licenses

/// A license's payload, if the store signed it.
pub async fn verify_license(state: &Shared, lic: &Value) -> ApiResult<Value> {
    let (Some(payload), Some(sig)) = (lic["payload"].as_str(), lic["sig"].as_str()) else {
        return Err(AppError::bad("That isn't a license file"));
    };
    let sb = base64::engine::general_purpose::STANDARD.decode(sig).map_err(|_| AppError::bad("bad license signature"))?;
    let sig = Signature::from_slice(&sb).map_err(|_| AppError::bad("bad license signature"))?;
    let key = store::key(state).await.ok_or_else(|| AppError::bad("Link this Llamble to your Llamble account first"))?;
    key.verify(payload.as_bytes(), &sig).map_err(|_| AppError::bad("The license isn't from the Llamble Store"))?;
    serde_json::from_str(payload).map_err(|_| AppError::bad("bad license"))
}

/// owner None: the instance's own license (from the store, when adding a game).
pub async fn save_license(state: &Shared, lic: &Value, p: &Value, owner: Option<&str>) -> ApiResult<Value> {
    let lid = p["license"].as_str().unwrap_or("").to_string();
    let package = p["package"].as_str().or(p["product"].as_str()).unwrap_or("").to_string();
    if lid.is_empty() || package.is_empty() {
        return Err(AppError::bad("The license doesn't say what it's for"));
    }
    let min_seats = p["min_seats"].as_i64().unwrap_or(1).clamp(1, 1000);
    let seats = p["seats"].as_i64().unwrap_or(min_seats).clamp(min_seats, 100_000);
    let kind = if owner.is_none() { "instance" } else { "user" };
    let taken: Option<Option<String>> = sqlx::query_scalar("SELECT owner_id FROM game_licenses WHERE id = ?").bind(&lid).fetch_optional(&state.db).await?;
    if let Some(o) = taken {
        if o.as_deref() != owner {
            return Err(AppError::bad("That license is already added here by someone else"));
        }
    }
    sqlx::query("INSERT OR REPLACE INTO game_licenses (id, package_id, owner_kind, owner_id, seats, min_seats, lent_to, data, added_at, source) VALUES (?, ?, ?, ?, ?, ?, (SELECT lent_to FROM game_licenses WHERE id = ?), ?, ?, 'store')")
        .bind(&lid)
        .bind(&package)
        .bind(kind)
        .bind(owner)
        .bind(seats)
        .bind(min_seats)
        .bind(&lid)
        .bind(lic.to_string())
        .bind(now_ms())
        .execute(&state.db)
        .await?;
    lobby::seats_changed(state, &package).await;
    Ok(json!({ "id": lid, "package": package, "seats": seats, "min_seats": min_seats, "kind": kind }))
}

/// Your licenses, and (for staff) seats offered to the instance. "source": "account" (synced
/// from your linked Llamble account), "store" (this Llamble's own) or "file" (added by hand
/// before accounts could be linked: "legacy").
pub async fn licenses(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let rows: Vec<(String, String, String, Option<String>, i64, i64, Option<String>, String, i64, String)> =
        sqlx::query_as("SELECT id, package_id, owner_kind, owner_id, seats, min_seats, lent_to, source, elsewhere, data FROM game_licenses WHERE owner_id = ? OR (? AND (owner_kind = 'instance' OR lent_to IS NOT NULL)) ORDER BY added_at DESC")
            .bind(&auth.id)
            .bind(approver(&state, &auth))
            .fetch_all(&state.db)
            .await?;
    let mut out = vec![];
    for (id, package, kind, owner, seats, min_seats, lent, source, elsewhere, data) in rows {
        // a personal copy, a seat pack or unlimited seats (older licenses: by their seats)
        let payload = serde_json::from_str::<Value>(&data).ok().and_then(|l| l["payload"].as_str().and_then(|p| serde_json::from_str::<Value>(p).ok())).unwrap_or(Value::Null);
        let license_kind = payload["license_kind"].as_str().map(str::to_string).unwrap_or_else(|| if seats > 1 { "seats".into() } else { "personal".into() });
        let name = match &owner {
            Some(o) => sqlx::query_scalar::<_, String>("SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE id = ?").bind(o).fetch_optional(&state.db).await?.unwrap_or_default(),
            None => String::new(),
        };
        out.push(json!({
            "id": id, "package": package, "kind": kind, "mine": owner.as_deref() == Some(auth.id.as_str()), "owner_name": name, "seats": seats, "min_seats": min_seats,
            "license_kind": license_kind, "unlimited": license_kind == "unlimited", "lent": lent, "source": source, "legacy": source == "file", "lent_elsewhere": elsewhere != 0,
        }));
    }
    Ok(Json(json!({ "licenses": out })))
}

#[derive(Deserialize)]
pub struct LendReq {
    /// offer | take_back | accept | decline
    pub action: String,
}

/// Seat packs you own: offer them to this Llamble (approvers accept), or take them back. Until
/// they're accepted they work as your own license at the game's minimum seats. For packs from
/// a linked account the store records the lend when it's offered (one Llamble at a time) and
/// forgets it when it's taken back or declined. Taking back removes the seats for new games at
/// once; people already seated on them keep their seat until they leave the lobby.
pub async fn lend(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<LendReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let row: Option<(String, Option<String>, String, Option<String>, String, String, i64)> =
        sqlx::query_as("SELECT package_id, owner_id, owner_kind, lent_to, source, data, seats FROM game_licenses WHERE id = ?").bind(&id).fetch_optional(&state.db).await?;
    let (package, owner, kind, lent, source, data, seats) = row.ok_or_else(AppError::not_found)?;
    let mine = owner.as_deref() == Some(auth.id.as_str());
    let next = match r.action.as_str() {
        "offer" if mine && kind == "user" => Some("offered"),
        "take_back" if mine => None,
        "accept" if approver(&state, &auth) && kind == "user" && lent.is_some() => Some("instance"),
        "decline" if approver(&state, &auth) => None,
        _ => return Err(AppError::forbidden()),
    };
    if source == "account" {
        let payload = serde_json::from_str::<Value>(&data).ok().and_then(|l| l["payload"].as_str().and_then(|p| serde_json::from_str::<Value>(p).ok())).unwrap_or(Value::Null);
        let personal = match payload["license_kind"].as_str() {
            Some(k) => k == "personal",
            None => seats <= 1,
        };
        if r.action == "offer" && personal {
            return Err(AppError::bad("That's a copy for one person, not seats to lend"));
        }
        let slug = payload["product"].as_str().unwrap_or_default().to_string();
        let owner = owner.clone().unwrap_or_default();
        match r.action.as_str() {
            "offer" => account::store_lend(&state, &owner, &id, &slug, "lend").await?,
            "take_back" | "decline" => account::store_lend(&state, &owner, &id, &slug, "take-back").await?,
            _ => {}
        }
    }
    sqlx::query("UPDATE game_licenses SET lent_to = ?, elsewhere = 0 WHERE id = ?").bind(next).bind(&id).execute(&state.db).await?;
    if r.action == "offer" {
        let approvers = store::approver_ids(&state).await;
        state.hub.send_users(&approvers, "GAMES_UPDATE", &json!({ "offer": id }));
    }
    lobby::seats_changed(&state, &package).await;
    Ok(Json(json!({ "ok": true, "lent": next })))
}

// ---------------------------------------------------------------- running game servers

/// Settings → Games on this Llamble → Running game servers (staff who manage games).
pub async fn servers(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    Ok(Json(rt::servers(&state).await))
}

#[derive(Deserialize)]
pub struct ServerOnReq {
    pub on: bool,
}

/// The switch for a package's servers: off stops them (games in progress end) until it's on again.
pub async fn server_switch(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<ServerOnReq>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    rt::set_on(&state, &id, r.on).await;
    Ok(Json(json!({ "ok": true, "on": r.on })))
}

/// The live readout of every running real-time match (round trips, rates in and out, drops),
/// and this computer's CPUs and load.
pub async fn server_readout(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    Ok(Json(rt::readout()))
}

#[derive(Deserialize)]
pub struct RatesReq {
    pub game: String,
    /// null: the game's recommended tick rate
    #[serde(default)]
    pub tick_hz: Option<u32>,
    #[serde(default)]
    pub auto: bool,
}

/// A real-time game's tick rate here (within the game's range) and auto (step down when the
/// server keeps falling behind). New matches (and pre-game worlds at Start) use it.
pub async fn server_rates(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<RatesReq>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    rt::set_rates(&state, &id, &r.game, r.tick_hz, r.auto).await.map(Json).map_err(AppError::bad)
}

/// A package's game server log lines, for staff (kept 7 days).
pub async fn server_logs(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    Ok(Json(rt::logs(&state, &id).await))
}

#[derive(Deserialize)]
pub struct VoiceReq {
    pub lobby: String,
    /// which of your rooms (`voice_route`'s `rooms[].room`: lobby, team, spectators, dead);
    /// left out: your first one (the one you talk in, if any)
    #[serde(default)]
    pub room: Option<String>,
}

/// A token for a game voice room you belong in now ("Join race voice", or your team's room
/// during a game with team voice; a player who is out may have two: one to talk in, one to
/// only listen to).
pub async fn voice_token(State(state): State<Shared>, auth: AuthUser, headers: axum::http::HeaderMap, Json(r): Json<VoiceReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    match voice::token(&state, &auth, &r.lobby, r.room.as_deref(), &headers).await {
        Ok(v) => Ok(Json(v)),
        Err((403, m)) => Err(AppError::forbidden_msg(&m)),
        Err((404, _)) => Err(AppError::not_found()),
        Err((_, m)) => Err(AppError::bad(m)),
    }
}
