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
pub mod licenses;
pub mod lobby;
pub mod referee;
pub mod rt;
pub mod stats;
pub mod store;
pub mod tournament;
pub mod updates;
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
-- someone's own copy of a single-player game (played from the store on their device): only its
-- store-signed manifest is kept here, so their private lobby knows the game. Never its files.
CREATE TABLE IF NOT EXISTS game_own (
    user_id TEXT NOT NULL,
    package TEXT NOT NULL,
    version TEXT NOT NULL,
    slug TEXT NOT NULL,
    manifest TEXT NOT NULL,
    seen_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, package)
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
    let _ = sqlx::query("ALTER TABLE game_suggestions ADD COLUMN package TEXT NOT NULL DEFAULT ''").execute(&state.db).await;
    let _ = sqlx::query("ALTER TABLE game_suggestions ADD COLUMN declined INTEGER NOT NULL DEFAULT 0").execute(&state.db).await;
    let _ = sqlx::query("ALTER TABLE game_licenses ADD COLUMN min_seats INTEGER NOT NULL DEFAULT 1").execute(&state.db).await;
    account::init(state).await;
    licenses::init(state).await;
    stats::init(state).await;
    rt::init(state).await;
    blobs::init(state).await;
    hosting::init(state).await;
    voice::init(state);
    updates::init(state).await;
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

/// An own copy of a game with a solo mode (`"solo": "device"`, GAMES: "Where your game or app
/// runs"): nothing of it is installed here, so only that mode plays, as a one-player game with
/// nothing to run. Its online matches need the game added to an instance.
fn solo_only(m: &mut Value) {
    for g in m["games"].as_array_mut().into_iter().flatten() {
        if g["solo"].as_str() != Some("device") {
            continue;
        }
        g["server"] = json!("none");
        g["hosting"] = json!(["none"]);
        g["slots"] = json!({ "min": 1, "max": 1 });
        for k in ["bots", "teams", "competitive", "lobby_world", "always_on"] {
            g.as_object_mut().map(|o| o.remove(k));
        }
    }
}

pub async fn manifest_of(state: &Shared, id: &str, version: &str) -> Option<Value> {
    let k = referee::key(id, version);
    if let Some(m) = MANIFESTS.get(&k) {
        return Some(m.clone());
    }
    let raw: Option<String> = sqlx::query_scalar("SELECT manifest FROM game_packages WHERE id = ? AND version = ?").bind(id).bind(version).fetch_optional(&state.db).await.ok().flatten();
    // someone's own copy (not installed here): its signed manifest only
    let own_only = raw.is_none();
    let raw = match raw {
        Some(r) => Some(r),
        None => sqlx::query_scalar("SELECT manifest FROM game_own WHERE package = ? AND version = ? ORDER BY seen_at DESC LIMIT 1").bind(id).bind(version).fetch_optional(&state.db).await.ok().flatten(),
    };
    let mut m: Value = serde_json::from_str(&raw?).ok()?;
    if own_only {
        solo_only(&mut m);
    }
    // game add-ons bring whole games into their base: they're listed with the base's own,
    // marked with the add-on they come from (a lobby for one turns that add-on on)
    if !licenses::is_addon(&m) {
        let rows: Vec<String> = sqlx::query_scalar("SELECT manifest FROM game_packages WHERE active = 1").fetch_all(&state.db).await.unwrap_or_default();
        for r in rows {
            let Ok(am) = serde_json::from_str::<Value>(&r) else { continue };
            if !licenses::is_addon(&am) || am["for"].as_str() != Some(id) || !licenses::accepts(&m, &am) {
                continue;
            }
            for g in am["provides"]["games"].as_array().cloned().unwrap_or_default() {
                let gid = g["id"].as_str().unwrap_or("");
                if gid.is_empty() || game_of(&m, gid).is_some() {
                    continue;
                }
                let mut g = g.clone();
                g["addon"] = am["id"].clone();
                if let Some(a) = m["games"].as_array_mut() {
                    a.push(g);
                }
            }
        }
    }
    // the store's details (rating, description, pictures, game types) over the package's own
    updates::overlay(id, &mut m);
    MANIFESTS.insert(k, m.clone());
    Some(m)
}

/// Forget the cached manifests (an install, or the store's details changed).
pub fn refresh_manifests() {
    MANIFESTS.clear();
}

/// A tag that changes with every install of a package (a new version, or the same version
/// signed again): the apps add it to addresses they cache (pictures, the game's page).
pub async fn build_tag(state: &Shared, id: &str) -> String {
    let r: Option<(String, i64)> = sqlx::query_as("SELECT version, installed_at FROM game_packages WHERE id = ? AND active = 1 ORDER BY installed_at DESC LIMIT 1").bind(id).fetch_optional(&state.db).await.ok().flatten();
    r.map(|(v, at)| format!("{v}.{at}")).unwrap_or_default()
}

/// The version people start new lobbies with.
/// The version a person plays: installed here, else their own copy (or, to watch or join someone's
/// lobby for it, the copy someone here played last).
pub async fn active_for(state: &Shared, id: &str, uid: &str) -> Option<(String, Value)> {
    if let Some(x) = active(state, id).await {
        return Some(x);
    }
    let v: Option<String> = sqlx::query_scalar("SELECT version FROM game_own WHERE package = ? ORDER BY (user_id = ?) DESC, seen_at DESC LIMIT 1").bind(id).bind(uid).fetch_optional(&state.db).await.ok().flatten();
    let v = v?;
    let m = manifest_of(state, id, &v).await?;
    Some((v, m))
}

/// This person's own copy of a package (its store slug), if they played it here.
pub async fn own_copy(state: &Shared, id: &str, uid: &str) -> Option<String> {
    sqlx::query_scalar("SELECT slug FROM game_own WHERE package = ? AND user_id = ?").bind(id).bind(uid).fetch_optional(&state.db).await.ok().flatten()
}

pub async fn active(state: &Shared, id: &str) -> Option<(String, Value)> {
    let v: Option<String> = sqlx::query_scalar("SELECT version FROM game_packages WHERE id = ? AND active = 1 ORDER BY installed_at DESC LIMIT 1").bind(id).fetch_optional(&state.db).await.ok().flatten();
    let v = v?;
    let m = manifest_of(state, id, &v).await?;
    Some((v, m))
}

/// A game's add-ons for the library and game hub: installed here or owned by this person,
/// whether it comes with the game, their own copy, and the pool's seats here.
async fn addons_of(state: &Shared, base: &str, m: &Value, uid: &str) -> Vec<Value> {
    let inc = licenses::included(state, base, m).await;
    let mut out = vec![];
    let mut seen = vec![];
    for (id, v, am) in installed_addons(state, base).await {
        let pool = licenses::addon_pool(state, &id).await;
        let mine = licenses::owns(state, &id, uid).await;
        out.push(json!({
            "id": id, "version": v, "name": am["name"], "installed": true, "included": inc.contains(&id), "free": is_free(&am), "accepted": licenses::accepts(m, &am),
            "kind": if am["provides"]["games"].is_array() { "games" } else { "content" },
            "mine": mine, "pool": if pool >= licenses::UNLIMITED_SEATS { Value::Null } else { json!(pool) }, "unlimited": pool >= licenses::UNLIMITED_SEATS,
        }));
        seen.push(id);
    }
    // owned (or lent here) but not installed yet: staff add it from the store
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT package_id, data FROM game_licenses WHERE addon_of = ? AND (owner_id = ? OR lent_to IS NOT NULL)").bind(base).bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    for (id, data) in rows {
        if seen.contains(&id) {
            continue;
        }
        seen.push(id.clone());
        let p = licenses::payload(&data);
        out.push(json!({ "id": id, "name": p["title"].as_str().or(p["product"].as_str()).unwrap_or(&id), "installed": false, "included": inc.contains(&id), "mine": licenses::owns(state, &id, uid).await }));
    }
    for id in inc {
        if !seen.contains(&id) {
            out.push(json!({ "id": id, "name": id, "installed": false, "included": true, "mine": false }));
        }
    }
    out
}

/// Add-on packages installed for a base game (active versions): (id, version, manifest).
pub async fn installed_addons(state: &Shared, base: &str) -> Vec<(String, String, Value)> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT id, version FROM game_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await.unwrap_or_default();
    let mut out = vec![];
    for (id, v) in rows {
        if let Some(m) = manifest_of(state, &id, &v).await {
            if licenses::is_addon(&m) && m["for"].as_str() == Some(base) {
                out.push((id, v, m));
            }
        }
    }
    out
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

pub(crate) fn rating_rank(r: &str) -> usize {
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
    // (an admin OK'd this game's rating above the limit: game updates)
    if r > rating_rank(&crate::settings::get(state).await.games_max_rating) && !g["rating_ok"].as_bool().unwrap_or(false) {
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

/// Each client build's download size in bytes (from the signed manifest), for the game page's
/// Download button.
pub fn build_sizes(m: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for p in client_platforms(m) {
        if let Some((_, dir)) = client_build(m, p) {
            let n: u64 = m["files"].as_object().map(|f| f.iter().filter(|(k, _)| k.starts_with(&dir)).filter_map(|(_, v)| v["size"].as_u64()).sum()).unwrap_or(0);
            out.insert(p.to_string(), json!(n));
        }
    }
    Value::Object(out)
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
        // (apps: the store signs the same package, with the app's manifest)
        if name == "llamble-game.json" || name == "llamble-app.json" {
            manifest = Some(buf);
        } else if name == "llamble-game.sig" || name == "llamble-app.sig" {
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
        // a Llamble gets only its part of a game (the store leaves out client/): players
        // download their build from the store, checked against the same signed manifest
        let Some(data) = files.get(name) else {
            if name.starts_with("client/") && m["kind"].as_str() != Some("app") && !crate::spaces::is_space(&m) && !licenses::is_addon(&m) {
                continue;
            }
            return Err(format!("missing file {name}"));
        };
        if sha_hex(data) != info["sha256"].as_str().unwrap_or("") {
            return Err(format!("file {name} was changed"));
        }
    }
    if files.keys().any(|k| !listing.contains_key(k)) {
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
    install_bytes_as(state, by, body, None).await
}

/// `host_slug`: the game is added only to be hosted on players' PCs (its store address): the
/// signed manifest is kept and no file of it, so nothing of it can run here (Bran, Jan 2).
pub async fn install_bytes_as(state: &Shared, by: &str, body: &[u8], host_slug: Option<&str>) -> ApiResult<Value> {
    let state = state.clone();
    let (m, publisher, files, signed_manifest, sig) = open_package(&state, body).await.map_err(AppError::bad)?;
    // an app (kind "app"): its own server and data, installed with the apps
    let app = m["kind"].as_str() == Some("app");
    // (the store's key stays after unlinking, so the signature alone doesn't say it)
    if (app || crate::spaces::is_space(&m)) && store::linked(&state).await.is_none() {
        return Err(AppError::bad(crate::features::APPS_LINK));
    }
    if app {
        return crate::apps::install_package(&state, by, m, publisher, &files, &signed_manifest, &sig).await;
    }
    let id = m["id"].as_str().unwrap_or("").to_string();
    let version = m["version"].as_str().unwrap_or("").to_string();
    if !safe(&id) || !safe(&version) {
        return Err(AppError::bad("The package's id or version isn't valid"));
    }
    // an update of a hosted-only game (no person doing it) stays hosted-only
    let mut host_slug = host_slug.map(str::to_string);
    if host_slug.is_none() && by.is_empty() {
        host_slug = active(&state, &id).await.and_then(|(_, old)| old["hosted_slug"].as_str().map(str::to_string));
    }
    let mut kept = m.clone();
    if let Some(slug) = &host_slug {
        let hostable = !licenses::is_addon(&m)
            && !crate::spaces::is_space(&m)
            && m["games"].as_array().is_some_and(|g| !g.is_empty() && g.iter().all(|g| hosting::hosting_of(&m, g["id"].as_str().unwrap_or("")).iter().any(|h| h == "player_hosted")))
            && [&m["server"]["builds"], &m["server"]["dedicated"]["builds"]].iter().any(|b| b["windows-x64"].is_string());
        if !hostable {
            return Err(AppError::bad("This game can't be hosted on a player's PC. An admin adds its server."));
        }
        kept["hosted_only"] = json!(true);
        kept["hosted_slug"] = json!(slug);
    }
    let dir = package_dir(&state, &id, &version);
    let _ = tokio::fs::remove_dir_all(&dir).await;
    for (name, data) in files.iter().filter(|_| host_slug.is_none()) {
        let path = dir.join("files").join(name);
        if !path.starts_with(dir.join("files")) {
            return Err(AppError::bad("unsafe path in package"));
        }
        if let Some(p) = path.parent() {
            tokio::fs::create_dir_all(p).await.map_err(|_| AppError::bad("couldn't save the game"))?;
        }
        tokio::fs::write(&path, data).await.map_err(|_| AppError::bad("couldn't save the game"))?;
    }
    // (a game with nothing to run here, such as a one-player game, brings no files at all)
    tokio::fs::create_dir_all(dir.join("files")).await.map_err(|_| AppError::bad("couldn't save the game"))?;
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
        .bind(kept.to_string())
        .bind(&publisher)
        .bind(now)
        .bind(by)
        .execute(&state.db)
        .await?;
    // (an add-on changes its base's games)
    MANIFESTS.clear();
    // a game updated by hand (a file): what the store says about it is checked again later
    let _ = sqlx::query("UPDATE game_store_info SET status = '' WHERE package = ? AND version = ?").bind(&id).bind(&version).execute(&state.db).await;
    announce(&state).await;
    // speech: its other versions' shared voice lines go; its warm-up lines are made when idle
    {
        let (st, pkg) = (state.clone(), id.clone());
        tokio::spawn(async move { crate::tts::warm::package_changed(&st, &pkg).await });
    }
    Ok(json!({ "id": id, "version": version, "name": m["name"], "publisher": publisher, "addon_for": if licenses::is_addon(&m) { m["for"].clone() } else { Value::Null }, "kind": if crate::spaces::is_space(&m) { "space" } else { "game" } }))
}

/// Instance staff remove a package. Lobbies already playing it keep their files until they close.
pub async fn uninstall(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    remove_package(&state, &id).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Take a package (a game, an add-on, a space type) off this Llamble: every version's files.
pub async fn remove_package(state: &Shared, id: &str) -> ApiResult<()> {
    let versions: Vec<String> = sqlx::query_scalar("SELECT version FROM game_packages WHERE id = ?").bind(id).fetch_all(&state.db).await?;
    sqlx::query("DELETE FROM game_packages WHERE id = ?").bind(id).execute(&state.db).await?;
    updates::forget(state, id).await;
    lobby::close_package(state, id).await;
    rt::stop_package(id);
    MANIFESTS.clear();
    crate::tts::warm::package_removed(id).await;
    for v in versions {
        referee::stop(id, &v);
        let _ = tokio::fs::remove_dir_all(package_dir(state, id, &v)).await;
    }
    announce(state).await;
    Ok(())
}

pub async fn announce(state: &Shared) {
    let online = state.hub.online_users();
    state.hub.send_users(&online, "GAMES_UPDATE", &json!({}));
}

/// Home → Play and the side panel's game hubs: installed games and what's happening in them.
pub async fn list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !enabled(&state) {
        return Ok(Json(json!({ "enabled": false, "packages": [], "manager": manager(&state, &auth) })));
    }
    let mut rows: Vec<(String, String, String)> = sqlx::query_as("SELECT id, version, publisher FROM game_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await?;
    // your own copies you've played here (not installed: only their signed manifest is kept),
    // for you only: their lobby page, the game icon and Back to Llamble work like any game's
    let own: Vec<(String, String, String)> = sqlx::query_as("SELECT package, version, slug FROM game_own WHERE user_id = ? ORDER BY package").bind(&auth.id).fetch_all(&state.db).await?;
    let mut own_slug: std::collections::HashMap<String, String> = Default::default();
    for (p, v, slug) in own {
        if !rows.iter().any(|r| r.0 == p) {
            own_slug.insert(p.clone(), slug);
            rows.push((p, v, String::new()));
        }
    }
    // games above the Master Admin's highest rating (unless an admin OK'd the game's rating) or
    // a kid's guardian's don't show
    let max_rank = rating_rank(&crate::settings::get(&state).await.games_max_rating);
    let kid_rank = if auth.is_kid { rating_rank(&crate::kids::settings(&state, &auth.id).await.games_max_rating) } else { usize::MAX };
    let shown = |g: &Value| {
        let r = rating_rank(rating_of(g));
        (r <= max_rank || g["rating_ok"].as_bool().unwrap_or(false)) && r <= kid_rank
    };
    let is_manager = manager(&state, &auth);
    let mut held = vec![];
    let mut out = vec![];
    let hmode = state.s().games_hosting;
    for (id, version, publisher) in rows {
        let Some(m) = manifest_of(&state, &id, &version).await else { continue };
        // add-ons show inside their base game; a space type is never a game (spaces.rs)
        if licenses::is_addon(&m) || crate::spaces::is_space(&m) {
            continue;
        }
        let games: Vec<Value> = m["games"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|g| shown(g))
            .map(|g| {
                json!({
                    "id": g["id"], "name": g["name"], "blurb": g["blurb"], "slots": g["slots"], "options": g["options"], "bots": g["bots"], "rating": rating_of(&g), "genres": g["genres"],
                    "competitive": g["competitive"].as_bool().unwrap_or(false), "rotations": lobby::rotations(&g),
                    // the lobby's settings sheet: where options are set, their groups, presets,
                    // a series of rounds, and the game's voice rules
                    "options_in": g["options_in"].as_str().or(m["options_in"].as_str()).filter(|x| *x == "game").unwrap_or("llamble"),
                    "option_groups": g["option_groups"].as_array().or(m["option_groups"].as_array()).cloned().unwrap_or_default(),
                    "presets": g["presets"].as_array().or(m["presets"].as_array()).cloned().unwrap_or_default(),
                    "series": g["series"], "voice": voice::conf_of(&m, g["id"].as_str().unwrap_or("")).in_game,
                    "spectate_modes": lobby::spectate_modes(&g), "stats": stats::stat_defs(&g),
                    "achievements": g["achievements"].as_array().map(|a| a.len()).unwrap_or(0), "levels": g["levels"].is_object(),
                    // how it's hosted here (Llamble-run, a player's PC, or not available here)
                    "hosting": hosting::library_state(&hmode, hosting::exception(&state, &id, g["id"].as_str().unwrap_or("")), &hosting::hosting_of(&m, g["id"].as_str().unwrap_or("")), false),
                    // a mode for one player that runs on their device alone, and whether the
                    // game keeps its saves there
                    "solo": g["solo"].as_str().filter(|x| *x == "device"), "saves": g["saves"].as_str().or(m["saves"].as_str()).filter(|x| *x == "device"),
                    // a game an add-on brings
                    "addon": g["addon"],
                })
            })
            .collect();
        if games.is_empty() {
            // hidden by its rating: its managers see it, to OK a new rating from the store
            if is_manager {
                if let Some(r) = updates::held(&state, &id) {
                    held.push(json!({ "id": id, "name": m["store"]["title"].as_str().or(m["name"].as_str()), "rating": r, "version": version }));
                }
            }
            continue;
        }
        let seats = lobby::seat_summary(&state, &id, &m, &auth.id).await;
        let activity = lobby::activity(&id).await;
        // native builds need the store's signed manifest kept beside the files (installed by
        // an older Llamble: only the web build until it's added again)
        let signed = package_dir(&state, &id, &version).join("llamble-game.sig").exists();
        let mine = own_slug.get(&id).cloned();
        // your own copy plays its web build from the store
        // your own copy: every build the store signed (each goes store to device); installed
        // games need the signed manifest kept here for their desktop builds
        let builds: Vec<&str> = if mine.is_some() { client_platforms(&m) } else { client_platforms(&m).into_iter().filter(|p| *p == "web" || signed).collect() };
        if !signed && mine.is_none() && client_platforms(&m).iter().any(|p| *p != "web") {
            tracing::warn!("{id}: installed without the store's signed manifest, so its desktop builds can't be used here; add it again from Get games");
        }
        let addons = addons_of(&state, &id, &m, &auth.id).await;
        out.push(json!({
            "id": id, "version": version, "name": m["name"], "studio": m["studio"], "publisher": publisher,
            "web": client_build(&m, "web").is_some(), "builds": builds, "sizes": build_sizes(&m), "games": games, "free": is_free(&m),
            "seats": seats, "playing": activity.0, "lobbies": activity.1, "addons": addons,
            // your own copy (its store slug): not installed here, Play goes through the store
            "own": mine,
            // the store's details (refreshed without a download), and what changes with each install
            "store": m["store"], "build": build_tag(&state, &id).await,
            // a new version: "available" (ask first), "queued" (installs between matches), "failed"
            "update": if is_manager { updates::state_of(&state, &id).await } else { Value::Null },
        }));
    }
    Ok(Json(json!({
        "enabled": true, "packages": out, "manager": is_manager, "my_lobby": lobby::lobby_of(&auth.id).await,
        "held": held, "updates_mode": if is_manager { json!(state.s().games_updates) } else { Value::Null },
    })))
}

// ---------------------------------------------------------------- the game's files

type HmacSha256 = Hmac<Sha256>;

fn sign(state: &Shared, payload: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(&state.secret).expect("hmac key");
    mac.update(b"game-files:");
    mac.update(payload.as_bytes());
    B64.encode(mac.finalize().into_bytes())
}

/// A signed address token for one person, package version and platform's files, 12 hours
/// (see `play_url` and `serve`).
pub fn play_token(state: &Shared, uid: &str, id: &str, version: &str, platform: &str) -> String {
    let payload = format!("{}|{}|{}|{}|{}", uid, id, version, now_ms() + 12 * 3600 * 1000, platform);
    format!("{}.{}", B64.encode(payload.as_bytes()), sign(state, &payload))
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
    // someone in a lobby plays the version its match runs (a game updated mid-match keeps the
    // old version until that match ends); everyone else the installed one
    let mine = lobby::lobby_of(&auth.id).await;
    let lobby_v = (mine["package"].as_str() == Some(id.as_str())).then(|| mine["version"].as_str().map(str::to_string)).flatten();
    let pinned = match lobby_v {
        Some(v) => manifest_of(&state, &id, &v).await.map(|m| (v, m)),
        None => None,
    };
    let (version, m) = match pinned {
        Some(x) => x,
        None => active(&state, &id).await.ok_or_else(AppError::not_found)?,
    };
    // a space type opens as a space in a server, never as a game
    if crate::spaces::is_space(&m) {
        return Err(AppError::bad("This opens as a space in a server"));
    }
    // played while it's only hosted on players' PCs: the admins hear who's waiting for the server
    if m["hosted_only"].as_bool() == Some(true) && !auth.is_kid {
        store::flag_hosted_use(&state, &auth.id, &id, &m).await;
    }
    let platform = q.platform.unwrap_or_else(|| "web".into());
    if !CLIENT_PLATFORMS.contains(&platform.as_str()) {
        return Err(AppError::bad("Unknown platform"));
    }
    let Some((entry, _)) = client_build(&m, &platform) else {
        return Err(AppError::bad(if platform == "web" { "This game has no web version" } else { "This game has no build for this computer" }));
    };
    let build = build_tag(&state, &id).await;
    // Bran, Dec 24: games come from the store, not from a Llamble. A Llamble added since then
    // keeps only the server part, so the player's build is a store link this Llamble vouches for
    // (no seat: a seat is the license to play, checked when they join).
    if !package_dir(&state, &id, &version).join("files").join(&entry).exists() {
        let mut v = store::player_link(&state, &id, &version, &platform).await?;
        v["build"] = json!(build);
        return Ok(Json(v));
    }
    if platform != "web" && !package_dir(&state, &id, &version).join("llamble-game.sig").exists() {
        // installed before Llamble kept the signed manifest: add it again from the store
        return Err(AppError::bad("This game has no build for this computer"));
    }
    let token = play_token(&state, &auth.id, &id, &version, &platform);
    Ok(Json(json!({ "url": format!("/games/play/{token}/{entry}"), "base": format!("/games/play/{token}/"), "entry": entry, "version": version, "platform": platform, "build": build })))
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

/// A hosted-only game's server build isn't kept here: it's fetched from the store for the
/// host and held in memory only. The host's app checks it against the signed manifest.
async fn pass_through(state: &Shared, slug: &str, version: &str, path: &str) -> Response {
    type Files = std::sync::Arc<std::collections::HashMap<String, axum::body::Bytes>>;
    static HELD: once_cell::sync::Lazy<tokio::sync::Mutex<std::collections::HashMap<String, Files>>> = once_cell::sync::Lazy::new(Default::default);
    let gone = || (StatusCode::BAD_GATEWAY, "couldn't get the server from the Llamble Store").into_response();
    let key = format!("{slug}@{version}");
    let mut held = HELD.lock().await;
    if !held.contains_key(&key) {
        let Ok(t) = store::token(state).await else { return gone() };
        let url = format!("{}/api/instance/package/{}?parts=server", store::store_url(), slug);
        let Ok(r) = store::http().get(url).bearer_auth(&t).send().await else { return gone() };
        if !r.status().is_success() {
            return gone();
        }
        let Ok(bytes) = r.bytes().await else { return gone() };
        let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])) else { return gone() };
        let mut files = std::collections::HashMap::new();
        for i in 0..z.len() {
            let Ok(mut e) = z.by_index(i) else { return gone() };
            let Some(name) = e.name().strip_prefix("files/").map(str::to_string) else { continue };
            let mut buf = vec![];
            if std::io::Read::read_to_end(&mut e, &mut buf).is_err() {
                return gone();
            }
            files.insert(name, axum::body::Bytes::from(buf));
        }
        if held.len() >= 4 {
            held.clear();
        }
        held.insert(key.clone(), std::sync::Arc::new(files));
    }
    match held.get(&key).and_then(|f| f.get(path)) {
        Some(b) => ([(axum::http::header::CONTENT_TYPE, "application/octet-stream")], b.clone()).into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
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
    // an add-on's client files, under its base game's address (addons/<id>/...): only for
    // someone covered for it, or in a lobby that has it on
    if let Some(rest) = path.strip_prefix("addons/") {
        let Some((aid, apath)) = rest.split_once('/') else { return bad() };
        let Some((av, am)) = active(&state, aid).await else { return bad() };
        if !licenses::is_addon(&am) || am["for"].as_str() != Some(id) || !build_allows(&am, platform, apath) {
            return bad();
        }
        let uid = parts[0];
        let base_m = manifest_of(&state, id, version).await.unwrap_or(Value::Null);
        let ok = is_free(&am) || licenses::included(&state, id, &base_m).await.iter().any(|x| x == aid) || licenses::owns(&state, aid, uid).await || lobby::addon_in_my_match(uid, aid).await;
        if !ok {
            return bad();
        }
        return file_response(package_dir(&state, aid, &av).join("files").join(apath)).await;
    }
    let file = if platform != "web" && (path == "llamble-game.json" || path == "llamble-game.sig") {
        // the store's signed manifest, for the desktop app's own check
        dir.join(&path)
    } else if let Some(sp) = platform.strip_prefix("server:") {
        // the host's app: only the server build for its computer
        let Some(m) = manifest_of(&state, id, version).await else { return bad() };
        if !server_dirs(&m, sp).iter().any(|d| path.starts_with(d.as_str())) {
            return bad();
        }
        if let Some(slug) = m["hosted_slug"].as_str() {
            return pass_through(&state, slug, version, &path).await;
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
    file_response(file).await
}

async fn file_response(file: PathBuf) -> Response {
    let bad = || (StatusCode::NOT_FOUND, "not found").into_response();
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
/// Llamble's own screens: only image files the manifest names, from the active version. Also
/// the game's own audio and video clips its manifest names in `speech.media` (filler a game
/// server plays for everyone with `media_play`, SPEECH_PROTOCOL.md).
pub async fn media(State(state): State<Shared>, _auth: AuthUser, Path((package, path)): Path<(String, String)>) -> Response {
    let bad = || (StatusCode::NOT_FOUND, "not found").into_response();
    if path.contains("..") || path.starts_with('/') || path.contains('\\') {
        return bad();
    }
    let Some((version, m)) = active(&state, &package).await else { return bad() };
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let (ct, max) = if media_paths(&m).iter().any(|p| p == &path) {
        let ct = match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "svg" => "image/svg+xml",
            _ => return bad(),
        };
        (ct, 8 * 1024 * 1024)
    } else if speech_media(&m).iter().any(|p| p == &path) {
        let ct = match ext.as_str() {
            "ogg" | "oga" => "audio/ogg",
            "wav" => "audio/wav",
            "mp3" => "audio/mpeg",
            "ogv" => "video/ogg",
            "webm" => "video/webm",
            "mp4" => "video/mp4",
            _ => return bad(),
        };
        (ct, 32 * 1024 * 1024)
    } else {
        return bad();
    };
    let file = package_dir(&state, &package, &version).join("files").join(&path);
    match tokio::fs::metadata(&file).await {
        Ok(md) if md.len() <= max => {}
        _ => return bad(),
    }
    let Ok(bytes) = tokio::fs::read(&file).await else { return bad() };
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

/// The game's own audio and video clips (manifest `speech.media`): a game server may play them
/// for everyone (`media_play`), and Llamble serves them from the media route.
pub fn speech_media(m: &Value) -> Vec<String> {
    let ok = |p: &str| !p.is_empty() && !p.contains("..") && !p.starts_with('/') && !p.contains('\\');
    m["speech"]["media"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|s| s.trim_start_matches("./").to_string()).filter(|s| ok(s)).take(256).collect()
}

pub(crate) fn subtle_eq(a: &[u8], b: &[u8]) -> bool {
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

/// One lend here as the apps show it (from the store's lends to this Llamble).
async fn lend_json(state: &Shared, purchase: &str, me: &str) -> Option<Value> {
    #[allow(clippy::type_complexity)]
    let row: Option<(String, String, Option<String>, String, String, Option<i64>, Option<i64>, Option<i64>, Option<i64>, String, i64, i64, Option<String>, String)> = sqlx::query_as(
        "SELECT package, slug, addon_of, kind, instances, seats_total, seats, requested, want, state, share_idle, taking_back, owner_id, status FROM game_lends WHERE purchase = ?",
    )
    .bind(purchase)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let (package, slug, addon_of, kind, instances, total, seats, requested, want, st, share, taking, owner, status) = row?;
    let name = match &owner {
        Some(o) => sqlx::query_scalar::<_, String>("SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE id = ?").bind(o).fetch_optional(&state.db).await.ok().flatten().unwrap_or_default(),
        None => String::new(),
    };
    let mine = owner.as_deref() == Some(me);
    let reserved: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT r.user_id, u.username, COALESCE(NULLIF(u.display_name, ''), u.username) FROM game_reserved r JOIN users u ON u.id = r.user_id WHERE r.license_id = ? ORDER BY r.added_at",
    )
    .bind(purchase)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let unlimited = kind == "unlimited";
    // for the pack's owner only: who of the people they reserved for has a personal copy now
    let mut res_out = vec![];
    if mine {
        for (u, un, n) in &reserved {
            let copy = licenses::has_copy(state, &package, u).await;
            let me_ = u == me;
            res_out.push(json!({
                "user": u, "username": un, "name": n, "has_copy": copy,
                "notice": if copy { json!(if me_ { "You have a personal copy now; this seat can go back to the shared seats".to_string() } else { format!("{n} has a personal copy now; this seat can go back to the shared seats") }) } else { Value::Null },
            }));
        }
    }
    Some(json!({
        "id": purchase, "package": package, "product": slug, "addon_of": addon_of, "kind": "user", "mine": mine, "owner_name": name,
        "license_kind": kind, "unlimited": unlimited, "instances": instances, "seats": total.unwrap_or(if unlimited { licenses::UNLIMITED_SEATS } else { 0 }),
        "lent": match status.as_str() { "approved" => json!("instance"), "pending" => json!("offered"), _ => Value::Null },
        "status": status, "state": if taking != 0 { "returning".to_string() } else { st.clone() },
        // seats this Llamble has (a pending lend: the seats asked for)
        "seats_here": if unlimited { Value::Null } else if status == "pending" { json!(requested) } else { json!(seats) },
        // seats going back (moved away, taken back) or the whole lend ending
        "want": if taking != 0 { json!(0) } else { json!(want) },
        "revoking": st == "revoking", "source": "account", "legacy": false,
        // only the pack's owner sees (and sets) who has a reserved seat
        "reserved": if mine { json!(res_out) } else { json!(reserved.len()) },
        "share_idle": share != 0,
    }))
}

/// Your licenses, and (for approvers) every lend to this Llamble. "source": "account" (synced
/// from your linked Llamble account), "store" (this Llamble's own) or "file" (added by hand
/// before accounts could be linked: "legacy"). A lent pack says how many of its seats are here,
/// who has a reserved seat (its owner only), and whether seats are going back or revoked.
pub async fn licenses(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let rows: Vec<(String, String, String, Option<String>, i64, i64, Option<String>, String, i64, String)> = sqlx::query_as(
        "SELECT id, package_id, owner_kind, owner_id, seats, min_seats, lent_to, source, elsewhere, data FROM game_licenses WHERE owner_id = ? OR (? AND (owner_kind = 'instance' OR (lent_to IS NOT NULL AND source = 'file'))) ORDER BY added_at DESC",
    )
    .bind(&auth.id)
    .bind(approver(&state, &auth))
    .fetch_all(&state.db)
    .await?;
    let mut out = vec![];
    let mut ids: Vec<String> = vec![];
    for (id, package, kind, owner, seats, min_seats, lent, source, elsewhere, data) in rows {
        // a personal copy, a seat pack or unlimited seats (older licenses: by their seats)
        let payload = licenses::payload(&data);
        let license_kind = licenses::kind_of(&payload, seats);
        let name = match &owner {
            Some(o) => sqlx::query_scalar::<_, String>("SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE id = ?").bind(o).fetch_optional(&state.db).await?.unwrap_or_default(),
            None => String::new(),
        };
        let (instances, addon_of, bundle): (String, Option<String>, Option<String>) =
            sqlx::query_as("SELECT instances, addon_of, bundle FROM game_licenses WHERE id = ?").bind(&id).fetch_one(&state.db).await?;
        let mut o = json!({
            "id": id, "package": package, "kind": kind, "mine": owner.as_deref() == Some(auth.id.as_str()), "owner_name": name, "seats": seats, "min_seats": min_seats,
            "license_kind": license_kind, "unlimited": license_kind == "unlimited", "lent": lent, "source": source, "legacy": source == "file", "lent_elsewhere": elsewhere != 0,
            "product": payload["product"], "instances": instances, "addon_of": addon_of, "bundle": bundle,
        });
        // the lend here, as the store keeps it
        if let Some(l) = lend_json(&state, &id, &auth.id).await {
            for k in ["lent", "status", "state", "seats_here", "want", "revoking", "reserved", "share_idle"] {
                o[k] = l[k].clone();
            }
        }
        ids.push(id);
        out.push(o);
    }
    // approvers: every lend here (people's packs, add-ons), and revoked ones still finishing
    let purchases: Vec<(String, Option<String>)> = sqlx::query_as("SELECT purchase, owner_id FROM game_lends ORDER BY seen_at").fetch_all(&state.db).await?;
    for (p, owner) in purchases {
        if ids.contains(&p) || !(approver(&state, &auth) || owner.as_deref() == Some(auth.id.as_str())) {
            continue;
        }
        if let Some(l) = lend_json(&state, &p, &auth.id).await {
            out.push(l);
        }
    }
    Ok(Json(json!({ "licenses": out })))
}

#[derive(Deserialize)]
pub struct LendReq {
    /// offer | take_back | accept | decline | seats (move seats here) | reserve | unreserve
    pub action: String,
    /// offer and seats: how many of the pack's seats this Llamble should have
    #[serde(default)]
    pub seats: Option<i64>,
    /// reserve: usernames of people here with a seat that's always theirs (unreserve: whose
    /// reserved seat goes back to the shared seats)
    #[serde(default)]
    pub users: Option<Vec<String>>,
    /// reserve: others may use reserved seats while they're idle
    #[serde(default)]
    pub share_idle: Option<bool>,
}

/// Seat packs you own: lend some (or all) of their seats to this Llamble (approvers approve
/// each lend), move seats, name people with reserved seats, or take them back. Until a lend is
/// approved the pack works as your own license at the game's minimum seats. The store keeps
/// one lend per purchase and Llamble (a pack may be lent to as many Llambles at once as it
/// allows; its seats are a total across them). Seats in use are never moved or taken: they go
/// back when the match using them ends.
pub async fn lend(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<LendReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let row: Option<(String, Option<String>, String, Option<String>, String, String, i64)> =
        sqlx::query_as("SELECT package_id, owner_id, owner_kind, lent_to, source, data, seats FROM game_licenses WHERE id = ?").bind(&id).fetch_optional(&state.db).await?;
    // a lend whose license isn't here (its owner unlinked, or it was revoked): approvers still see it
    let lend_row: Option<(String, Option<String>, String, Option<i64>, Option<i64>, String)> =
        sqlx::query_as("SELECT package, owner_id, status, seats, requested, kind FROM game_lends WHERE purchase = ?").bind(&id).fetch_optional(&state.db).await?;
    if row.is_none() && lend_row.is_none() {
        return Err(AppError::not_found());
    }
    let (package, owner, kind, lent, source, data, seats) = match row {
        Some(r) => r,
        None => {
            let l = lend_row.clone().unwrap();
            (l.0, l.1, "user".into(), Some(if l.2 == "approved" { "instance".into() } else { "offered".into() }), "account".into(), "{}".into(), l.3.unwrap_or(0))
        }
    };
    let mine = owner.as_deref() == Some(auth.id.as_str());
    let payload = licenses::payload(&data);
    let license_kind = lend_row.as_ref().map(|l| l.5.clone()).unwrap_or_else(|| licenses::kind_of(&payload, seats));
    let in_store = lend_row.is_some();
    match r.action.as_str() {
        "reserve" => {
            // only the pack's owner, on this Llamble (admins don't decide this)
            if !mine {
                return Err(AppError::forbidden_msg("Only the person who owns the seat pack reserves its seats"));
            }
            let Some(l) = &lend_row else { return Err(AppError::bad("Lend the pack to this Llamble first")) };
            if license_kind == "unlimited" {
                return Err(AppError::bad("Unlimited seats: everyone here plays, no seat needs reserving"));
            }
            let mut ids: Vec<String> = vec![];
            for n in r.users.clone().unwrap_or_default().iter().take(1000) {
                let uid: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE lower(username) = lower(?) AND is_bot = 0").bind(n.trim().trim_start_matches('@')).fetch_optional(&state.db).await?;
                let uid = uid.ok_or_else(|| AppError::bad(format!("Nobody here is called {n}")))?;
                if !ids.contains(&uid) {
                    ids.push(uid);
                }
            }
            // someone with a personal copy plays on it: no seat needs reserving for them
            let before = licenses::reserved_of(&state, &id).await;
            for u in ids.iter().filter(|u| !before.contains(u)) {
                if licenses::has_copy(&state, &package, u).await {
                    if *u == auth.id {
                        return Err(AppError::bad("You have a personal copy. No need to reserve a seat for yourself."));
                    }
                    let n: String = sqlx::query_scalar("SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE id = ?").bind(u).fetch_one(&state.db).await?;
                    return Err(AppError::bad(format!("{n} has a personal copy. No need to reserve a seat for them.")));
                }
            }
            let here = if l.2 == "approved" { l.3.unwrap_or(0) } else { l.4.unwrap_or(0) };
            if ids.len() as i64 > here {
                return Err(AppError::bad(format!("{here} seats are lent here: reserve at most {here}")));
            }
            licenses::set_reserved(&state, &id, &ids, r.share_idle).await;
            lobby::seats_changed(&state, &package).await;
            announce(&state).await;
            return Ok(Json(json!({ "ok": true, "reserved": ids.len() })));
        }
        "unreserve" => {
            // the pack owner gives one reserved seat back to the shared seats (one click on the
            // notice when its person got a personal copy)
            if !mine {
                return Err(AppError::forbidden_msg("Only the person who owns the seat pack reserves its seats"));
            }
            let who = r.users.clone().unwrap_or_default();
            let mut keep = licenses::reserved_of(&state, &id).await;
            for n in who {
                let uid: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE lower(username) = lower(?)").bind(n.trim().trim_start_matches('@')).fetch_optional(&state.db).await?;
                if let Some(u) = uid {
                    keep.retain(|x| *x != u);
                }
            }
            licenses::set_reserved(&state, &id, &keep, None).await;
            lobby::seats_changed(&state, &package).await;
            announce(&state).await;
            return Ok(Json(json!({ "ok": true, "reserved": keep.len() })));
        }
        "seats" => {
            // move seats: this Llamble should have n (the store checks the total across
            // Llambles; fewer seats go back once no match uses them)
            if !mine {
                return Err(AppError::forbidden());
            }
            if !in_store || license_kind != "seats" {
                return Err(AppError::bad("Only a seat pack lent here has seats to move"));
            }
            let n = r.seats.ok_or_else(|| AppError::bad("How many seats?"))?;
            if n < 1 || n > seats {
                return Err(AppError::bad(format!("Pick 1 to {seats} seats (or take the pack back)")));
            }
            let reserved = licenses::reserved_of(&state, &id).await.len() as i64;
            if n < reserved {
                return Err(AppError::bad(format!("{reserved} of these seats are reserved: un-reserve some first")));
            }
            let o = owner.clone().unwrap_or_default();
            account::store_lend_seats(&state, &o, &id, Some(n)).await?;
            account::sync_lends(&state).await;
            announce(&state).await;
            return Ok(Json(json!({ "ok": true, "seats_here": n })));
        }
        _ => {}
    }
    let approve = approver(&state, &auth);
    match r.action.as_str() {
        "offer" if mine && kind == "user" => {}
        "take_back" if mine => {}
        "accept" | "decline" if approve && (in_store || (kind == "user" && lent.is_some()) || r.action == "decline") => {}
        _ => return Err(AppError::forbidden()),
    }
    if source == "account" || in_store {
        if r.action == "offer" && license_kind == "personal" {
            return Err(AppError::bad("That's a copy for one person, not seats to lend"));
        }
        let owner = owner.clone().unwrap_or_default();
        match r.action.as_str() {
            "offer" => {
                let n = match (license_kind.as_str(), r.seats) {
                    ("seats", Some(n)) if n < 1 || n > seats => return Err(AppError::bad(format!("Pick 1 to {seats} seats"))),
                    ("seats", n) => n,
                    _ => None,
                };
                let v = account::store_lend_seats(&state, &owner, &id, n).await?;
                let lent = if v["lent"].as_str() == Some("here") { "instance" } else { "offered" };
                sqlx::query("UPDATE game_licenses SET lent_to = ?, elsewhere = 0 WHERE id = ?").bind(lent).bind(&id).execute(&state.db).await?;
                account::sync_lends(&state).await;
                let approvers = store::approver_ids(&state).await;
                state.hub.send_users(&approvers, "GAMES_UPDATE", &json!({ "offer": id }));
                return Ok(Json(json!({ "ok": true, "lent": lent, "seats_here": v["seats"] })));
            }
            "accept" | "decline" => {
                account::decide(&state, &id, r.action == "accept").await?;
                if r.action == "decline" {
                    licenses::set_reserved(&state, &id, &[], Some(false)).await;
                    sqlx::query("UPDATE game_licenses SET lent_to = NULL WHERE id = ?").bind(&id).execute(&state.db).await?;
                } else {
                    sqlx::query("UPDATE game_licenses SET lent_to = 'instance' WHERE id = ?").bind(&id).execute(&state.db).await?;
                }
                announce(&state).await;
                return Ok(Json(json!({ "ok": true, "lent": if r.action == "accept" { json!("instance") } else { Value::Null } })));
            }
            _ => {
                // take back: at once when no match uses its seats, else when those matches end
                let busy = lobby::lend_in_use(&state, &package, &id).await;
                if busy {
                    sqlx::query("UPDATE game_lends SET taking_back = 1 WHERE purchase = ?").bind(&id).execute(&state.db).await?;
                    lobby::seats_changed(&state, &package).await;
                    announce(&state).await;
                    return Ok(Json(json!({ "ok": true, "lent": "returning" })));
                }
                account::store_lend(&state, &owner, &id, "take-back").await?;
                sqlx::query("DELETE FROM game_lends WHERE purchase = ?").bind(&id).execute(&state.db).await?;
                licenses::set_reserved(&state, &id, &[], None).await;
                sqlx::query("UPDATE game_licenses SET lent_to = NULL WHERE id = ?").bind(&id).execute(&state.db).await?;
                account::sync_lends(&state).await;
                lobby::seats_changed(&state, &package).await;
                announce(&state).await;
                return Ok(Json(json!({ "ok": true, "lent": Value::Null })));
            }
        }
    }
    // older license files (added by hand before accounts): lent here directly
    let next = match r.action.as_str() {
        "offer" => Some("offered"),
        "accept" => Some("instance"),
        _ => None,
    };
    sqlx::query("UPDATE game_licenses SET lent_to = ?, elsewhere = 0 WHERE id = ?").bind(next).bind(&id).execute(&state.db).await?;
    if next.is_none() {
        licenses::set_reserved(&state, &id, &[], None).await;
    }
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

#[derive(Deserialize)]
pub struct LobbyVoiceReq {
    #[serde(default)]
    pub lobby: Option<String>,
}

/// "Join lobby voice" (or the game's voice_join): one voice at a time, so this takes you out
/// of the voice room you're in (not the lobby's own call: that's its voice).
pub async fn voice_join(State(state): State<Shared>, auth: AuthUser, Json(r): Json<LobbyVoiceReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let lobby = r.lobby.ok_or_else(|| AppError::bad("which lobby?"))?;
    match voice::join(&state, &auth.id, &lobby).await {
        Ok(v) => Ok(Json(v)),
        Err((403, m)) => Err(AppError::forbidden_msg(&m)),
        Err((404, _)) => Err(AppError::not_found()),
        Err((_, m)) => Err(AppError::bad(m)),
    }
}

#[derive(Deserialize)]
pub struct PlacesQ {
    #[serde(default)]
    pub adult: bool,
}

/// Opening a game from the library: open lobbies (here, sister Llambles, the network), your
/// lobbies and invites, its spaces in your servers, and what a new lobby may be.
pub async fn places(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Query(q): Query<PlacesQ>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let v = lobby::places(&state, &auth, &id, q.adult).await;
    if v.is_null() {
        return Err(AppError::not_found());
    }
    Ok(Json(v))
}

/// Out of a lobby's own voice (no lobby: whichever you're in). Hanging up keeps you in the
/// lobby (here, in the chat, playing).
pub async fn voice_leave(State(state): State<Shared>, auth: AuthUser, Json(r): Json<LobbyVoiceReq>) -> ApiResult<Json<Value>> {
    voice::leave(&state, &auth.id, r.lobby.as_deref());
    lobby::hung_up(&state, &auth.id).await;
    Ok(Json(json!({ "ok": true })))
}
