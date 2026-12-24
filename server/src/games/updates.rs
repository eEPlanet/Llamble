//! Game updates: the store says what's current for each installed package (store contract
//! "game updates", GET /api/instance/updates), and this Llamble keeps up.
//!
//! - When: every hour, when someone opens the Games page (at most every few minutes), and when
//!   a manager presses "Check now".
//! - Details (rating, description, pictures, game types) refresh at once, with no download: they
//!   lay over the installed package's own (games::manifest_of). A game whose new rating is above
//!   this Llamble's highest allowed rating is hidden until an admin OKs that rating.
//! - New versions: "Update automatically" (the default) queues the update; "Ask first" shows
//!   "Update available" and a manager presses Update. A queued update installs between matches:
//!   never over a version a match (or a running tournament) is using. Matches already running
//!   finish on the version they started with; their lobbies move to the new one before their
//!   next match, and servers for versions nobody uses any more stop.
//! - Out of date means the store's version OR release differs from what's installed. A lower
//!   version the store calls current (a roll back) installs like any update.

use super::{lobby, manager, require_enabled, store};
use crate::error::{now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, State};
use axum::Json;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

/// The store's details per package, and the rating an admin OK'd for it (above the limit).
static DETAILS: Lazy<DashMap<String, (Value, Option<String>)>> = Lazy::new(Default::default);
/// When the last check started (ms), for the Games page's checks.
static LAST_CHECK: AtomicI64 = AtomicI64::new(0);
/// One check and one install at a time.
static CHECKING: Lazy<tokio::sync::Mutex<()>> = Lazy::new(Default::default);
static APPLYING: Lazy<tokio::sync::Mutex<()>> = Lazy::new(Default::default);

fn env_ms(k: &str, default: i64) -> i64 {
    std::env::var(k).ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(default)
}

/// Seconds between the automatic checks (LLAMBLE_GAME_UPDATE_CHECK_S, an hour).
fn check_every_s() -> i64 {
    env_ms("LLAMBLE_GAME_UPDATE_CHECK_S", 3600).max(1)
}

/// The Games page checks no more often than this (LLAMBLE_GAME_UPDATE_SOFT_S, five minutes).
fn soft_every_ms() -> i64 {
    env_ms("LLAMBLE_GAME_UPDATE_SOFT_S", 300) * 1000
}

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS game_store_info (
    package TEXT PRIMARY KEY,
    slug TEXT NOT NULL,
    channel TEXT NOT NULL,
    version TEXT,                  -- what the store says is current
    release TEXT,
    installable INTEGER NOT NULL DEFAULT 0,
    details TEXT NOT NULL DEFAULT '{}',
    rating_ok TEXT,                -- a rating above the limit an admin OK'd for this game
    status TEXT NOT NULL DEFAULT '', -- '' | available (ask first) | queued | failed
    target TEXT,                   -- the version|release the status is about
    error TEXT,
    checked_at INTEGER NOT NULL
);
"#,
    )
    .execute(&state.db)
    .await;
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as("SELECT package, details, rating_ok FROM game_store_info").fetch_all(&state.db).await.unwrap_or_default();
    for (p, d, ok) in rows {
        DETAILS.insert(p, (serde_json::from_str(&d).unwrap_or(Value::Null), ok));
    }
    // the hourly check, and queued updates installing between matches
    let st = state.clone();
    tokio::spawn(async move {
        let tick = Duration::from_millis(env_ms("LLAMBLE_GAME_UPDATE_TICK_MS", 5000).max(100) as u64);
        let mut next_check = now_ms() + 60_000.min(check_every_s() * 1000);
        loop {
            tokio::time::sleep(tick).await;
            if !super::enabled(&st) {
                continue;
            }
            if now_ms() >= next_check {
                next_check = now_ms() + check_every_s() * 1000;
                let _ = check(&st).await;
            }
            apply_queued(&st).await;
        }
    });
}

/// The rating a package's games have here: the store's, when it has said one.
pub fn store_rating(package: &str) -> Option<String> {
    DETAILS.get(package).and_then(|d| d.0["rating"].as_str().filter(|r| super::RATINGS.contains(r)).map(str::to_string))
}

/// Is the package's rating above the limit and not OK'd by an admin (hidden until then)?
pub fn held(state: &Shared, package: &str) -> Option<String> {
    let d = DETAILS.get(package)?;
    let r = d.0["rating"].as_str()?;
    let max = state.s().games_max_rating;
    let above = super::RATINGS.iter().position(|x| *x == r)? > super::RATINGS.iter().position(|x| *x == max).unwrap_or(2);
    (above && d.1.as_deref() != Some(r)).then(|| r.to_string())
}

/// The store's details over the installed package's own: the rating (every game), game types
/// (games that didn't name their own), and "store" (title, tagline, description, pictures,
/// page). A rating an admin OK'd marks its games "rating_ok" (shown above the limit).
pub fn overlay(package: &str, m: &mut Value) {
    let Some(d) = DETAILS.get(package) else { return };
    let (det, ok) = d.value();
    if !det.is_object() {
        return;
    }
    let pkg_genres = m["genres"].clone();
    let rating = det["rating"].as_str().filter(|r| super::RATINGS.contains(r)).map(str::to_string);
    let genres = det["genres"].as_array().filter(|g| !g.is_empty()).cloned();
    if let Some(r) = &rating {
        m["rating"] = json!(r);
    }
    if let Some(g) = &genres {
        m["genres"] = json!(g);
    }
    if let Some(gs) = m["games"].as_array_mut() {
        for g in gs {
            // games an add-on brings keep their own
            if !g["addon"].is_null() {
                continue;
            }
            if let Some(r) = &rating {
                g["rating"] = json!(r);
                if ok.as_deref() == Some(r.as_str()) {
                    g["rating_ok"] = json!(true);
                }
            }
            if let Some(gn) = &genres {
                if g["genres"].is_null() || g["genres"] == pkg_genres {
                    g["genres"] = json!(gn);
                }
            }
        }
    }
    m["store"] = json!({
        "title": det["title"], "tagline": det["tagline"], "description": det["description"],
        "cover": det["cover"], "pictures": det["pictures"], "page": det["page"], "rating": det["rating"],
    });
}

/// A package was removed: what the store said about it goes too.
pub async fn forget(state: &Shared, package: &str) {
    let _ = sqlx::query("DELETE FROM game_store_info WHERE package = ?").bind(package).execute(&state.db).await;
    DETAILS.remove(package);
}

/// What's installed: (package, version, release) of each active package.
async fn installed(state: &Shared) -> Vec<(String, String, Option<String>)> {
    let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT id, version, manifest FROM game_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await.unwrap_or_default();
    rows.into_iter()
        .map(|(id, v, m)| {
            let rel = serde_json::from_str::<Value>(&m).ok().and_then(|m| m["release"].as_str().map(str::to_string));
            (id, v, rel)
        })
        .collect()
}

/// Is the installed (version, release) out of date with the store's? Any difference counts,
/// up or down: a lower version the store calls current is a roll back.
pub fn out_of_date(have_v: &str, have_rel: Option<&str>, store_v: Option<&str>, store_rel: Option<&str>) -> bool {
    let Some(sv) = store_v else { return false };
    if sv != have_v {
        return true;
    }
    matches!((store_rel, have_rel), (Some(s), h) if Some(s) != h)
}

/// Asks the store what's current, refreshes the details, and queues (or offers) updates.
pub async fn check(state: &Shared) -> Result<Value, String> {
    let _one = CHECKING.lock().await;
    LAST_CHECK.store(now_ms(), Ordering::Relaxed);
    let have = installed(state).await;
    if have.is_empty() {
        return Ok(json!({ "checked": 0 }));
    }
    let t = store::token(state).await.map_err(|_| "Link this Llamble to your Llamble account first".to_string())?;
    let list = have.iter().map(|h| h.0.as_str()).collect::<Vec<_>>().join(",");
    let r = store::http()
        .get(format!("{}/api/instance/updates", store::store_url()))
        .query(&[("packages", list)])
        .bearer_auth(&t)
        .send()
        .await
        .map_err(|_| "Couldn't reach the Llamble Store".to_string())?;
    if !r.status().is_success() {
        return Err("The store didn't answer".into());
    }
    let body: Value = r.json().await.map_err(|_| "The store's answer wasn't readable".to_string())?;
    let mode = state.s().games_updates;
    let managers = store::manager_ids(state).await;
    let mut changed = false;
    let mut found = 0;
    for it in body["items"].as_array().cloned().unwrap_or_default() {
        let Some(pkg) = it["package"].as_str() else { continue };
        let Some((_, hv, hrel)) = have.iter().find(|h| h.0 == pkg) else { continue };
        found += 1;
        let details = it["details"].clone();
        let prev: Option<(String, Option<String>, String, Option<String>)> =
            sqlx::query_as("SELECT details, rating_ok, status, target FROM game_store_info WHERE package = ?").bind(pkg).fetch_optional(&state.db).await.ok().flatten();
        let old_details: Value = prev.as_ref().and_then(|p| serde_json::from_str(&p.0).ok()).unwrap_or(Value::Null);
        if old_details != details {
            changed = true;
        }
        let sv = it["version"].as_str();
        let srel = it["release"].as_str();
        let installable = it["installable"].as_bool().unwrap_or(false);
        let target = format!("{}|{}", sv.unwrap_or(""), srel.unwrap_or(""));
        let (old_status, old_target) = prev.as_ref().map(|p| (p.2.clone(), p.3.clone())).unwrap_or_default();
        let status = if !out_of_date(hv, hrel.as_deref(), sv, srel) || !installable {
            String::new()
        } else if old_target.as_deref() == Some(target.as_str()) && (old_status == "failed" || old_status == "queued") {
            // a failed install isn't retried until the store has something new (or a manager presses Update)
            old_status.clone()
        } else if mode == "ask" {
            "available".to_string()
        } else {
            "queued".to_string()
        };
        sqlx::query(
            "INSERT INTO game_store_info (package, slug, channel, version, release, installable, details, status, target, checked_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(package) DO UPDATE SET slug = excluded.slug, channel = excluded.channel, version = excluded.version, release = excluded.release,
               installable = excluded.installable, details = excluded.details, status = excluded.status, target = excluded.target, checked_at = excluded.checked_at,
               error = CASE WHEN excluded.status = 'failed' THEN error ELSE NULL END",
        )
        .bind(pkg)
        .bind(it["slug"].as_str().unwrap_or(""))
        .bind(it["channel"].as_str().unwrap_or("stable"))
        .bind(sv)
        .bind(srel)
        .bind(installable)
        .bind(details.to_string())
        .bind(&status)
        .bind(&target)
        .bind(now_ms())
        .execute(&state.db)
        .await
        .map_err(|e| e.to_string())?;
        let ok = prev.and_then(|p| p.1);
        let was_held = held(state, pkg);
        DETAILS.insert(pkg.to_string(), (details.clone(), ok));
        let now_held = held(state, pkg);
        if now_held.is_some() && was_held != now_held {
            state.hub.send_users(&managers, "GAME_RATING_HELD", &json!({ "package": pkg, "title": details["title"], "rating": now_held }));
        }
        if status == "available" && old_status != "available" {
            state.hub.send_users(&managers, "GAME_UPDATE_AVAILABLE", &json!({ "package": pkg, "title": details["title"], "version": sv }));
            changed = true;
        }
        if status != old_status {
            changed = true;
        }
    }
    if changed {
        super::refresh_manifests();
        super::announce(state).await;
    }
    let st = state.clone();
    tokio::spawn(async move { apply_queued(&st).await });
    Ok(json!({ "checked": found }))
}

/// Installs queued updates whose version no match is using. A match on the version being
/// replaced keeps it (the files stay) and moves on before its next match.
pub async fn apply_queued(state: &Shared) {
    let Ok(_one) = APPLYING.try_lock() else { return };
    let rows: Vec<(String, String, String, Option<String>)> =
        sqlx::query_as("SELECT package, slug, channel, version FROM game_store_info WHERE status = 'queued'").fetch_all(&state.db).await.unwrap_or_default();
    for (pkg, slug, channel, version) in rows {
        let busy = lobby::busy_versions(&pkg).await;
        if version.as_ref().map(|v| busy.contains(v)).unwrap_or(false) {
            continue; // a match is on that very version: after it ends
        }
        match install_update(state, &pkg, &slug, &channel, &busy).await {
            Ok(Some(v)) => {
                let _ = sqlx::query("UPDATE game_store_info SET status = '', error = NULL WHERE package = ?").bind(&pkg).execute(&state.db).await;
                let ids = store::manager_ids(state).await;
                state.hub.send_users(&ids, "GAME_UPDATED", &json!({ "package": pkg, "version": v }));
            }
            Ok(None) => {} // busy: next time
            Err(e) => {
                tracing::warn!("game update for {pkg} failed: {e}");
                let _ = sqlx::query("UPDATE game_store_info SET status = 'failed', error = ? WHERE package = ?").bind(&e).bind(&pkg).execute(&state.db).await;
                super::announce(state).await;
            }
        }
    }
    // servers of versions nobody plays any more (lobbies that moved on after their match)
    let pkgs: Vec<String> = sqlx::query_scalar("SELECT DISTINCT id FROM game_packages WHERE active = 0").fetch_all(&state.db).await.unwrap_or_default();
    for p in pkgs {
        lobby::stop_unused_versions(state, &p).await;
    }
}

/// Downloads and installs one update. None: the downloaded version turned out to be busy.
async fn install_update(state: &Shared, pkg: &str, slug: &str, channel: &str, busy: &std::collections::HashSet<String>) -> Result<Option<String>, String> {
    let t = store::token(state).await.map_err(|_| "Link this Llamble to your Llamble account first".to_string())?;
    let r = store::http()
        .get(format!("{}/api/instance/package/{}", store::store_url(), slug))
        .query(&[("channel", channel), ("parts", "server")])
        .bearer_auth(&t)
        .send()
        .await
        .map_err(|_| "Couldn't download the update".to_string())?;
    if !r.status().is_success() {
        return Err("The store didn't send the update".into());
    }
    let bytes = r.bytes().await.map_err(|_| "The download didn't finish".to_string())?;
    // what it is, before anything is unpacked (install_bytes checks the store's signature)
    let (id, version) = peek(&bytes).ok_or("That isn't a game package")?;
    if id != pkg {
        return Err(format!("The store sent a different game ({id})"));
    }
    if busy.contains(&version) {
        return Ok(None);
    }
    let old = super::active(state, pkg).await.map(|(v, _)| v);
    super::install_bytes(state, "", &bytes).await.map_err(|e| e.1)?;
    lobby::after_update(state, pkg, old.as_deref(), &version).await;
    super::announce(state).await;
    Ok(Some(version))
}

/// A package's id and version, from its manifest (not checked: install_bytes does that).
fn peek(bytes: &[u8]) -> Option<(String, String)> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let mut f = z.by_name("llamble-game.json").ok()?;
    let mut buf = vec![];
    f.read_to_end(&mut buf).ok()?;
    let m: Value = serde_json::from_slice(&buf).ok()?;
    Some((m["id"].as_str()?.to_string(), m["version"].as_str()?.to_string()))
}

/// A package's update state for its managers: {status, version} (None: up to date).
pub async fn state_of(state: &Shared, package: &str) -> Value {
    let r: Option<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT status, version, error FROM game_store_info WHERE package = ?").bind(package).fetch_optional(&state.db).await.ok().flatten();
    match r {
        Some((s, v, e)) if !s.is_empty() => json!({ "status": s, "version": v, "error": e }),
        _ => Value::Null,
    }
}

// ---------------------------------------------------------------- the API

#[derive(Deserialize, Default)]
pub struct CheckReq {
    /// the Games page opening: anyone, at most every few minutes
    #[serde(default)]
    pub soft: bool,
}

/// POST /api/games/updates/check: "Check now" (managers), or the Games page opening (soft).
pub async fn check_now(State(state): State<Shared>, auth: AuthUser, Json(r): Json<CheckReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    if r.soft {
        if now_ms() - LAST_CHECK.load(Ordering::Relaxed) < soft_every_ms() {
            return Ok(Json(json!({ "ok": true, "checked": false })));
        }
        let st = state.clone();
        let _ = check(&st).await;
        return Ok(Json(json!({ "ok": true, "checked": true })));
    }
    if !manager(&state, &auth) {
        return Err(AppError::forbidden_msg("Ask an admin to check for updates"));
    }
    check(&state).await.map_err(AppError::bad)?;
    list(State(state), auth).await
}

/// GET /api/games/updates: each installed game's update state (managers).
pub async fn list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let mut out = vec![];
    for (id, v, rel) in installed(&state).await {
        let r: Option<(String, Option<String>, Option<String>, String, Option<String>, Option<String>, i64, i64)> = sqlx::query_as(
            "SELECT slug, version, release, status, error, rating_ok, installable, checked_at FROM game_store_info WHERE package = ?",
        )
        .bind(&id)
        .fetch_optional(&state.db)
        .await?;
        let mut it = json!({ "package": id, "version": v, "release": rel, "held": held(&state, &id), "rating": store_rating(&id) });
        if let Some((slug, sv, srel, status, error, ok, inst, at)) = r {
            it["store"] = json!({ "slug": slug, "version": sv, "release": srel, "installable": inst != 0, "checked_at": at });
            it["status"] = json!(status);
            it["error"] = json!(error);
            it["rating_ok"] = json!(ok);
        }
        out.push(it);
    }
    Ok(Json(json!({ "mode": state.s().games_updates, "last_check": LAST_CHECK.load(Ordering::Relaxed), "items": out })))
}

/// POST /api/games/updates/{package}/apply: "Update" (ask first), or try a failed one again.
/// It installs between matches like an automatic update.
pub async fn apply(State(state): State<Shared>, auth: AuthUser, Path(package): Path<String>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    if !manager(&state, &auth) {
        return Err(AppError::forbidden_msg("Ask an admin to update this game"));
    }
    let n = sqlx::query("UPDATE game_store_info SET status = 'queued', error = NULL WHERE package = ? AND status IN ('available', 'failed', 'queued')").bind(&package).execute(&state.db).await?.rows_affected();
    if n == 0 {
        return Err(AppError::bad("There's no update for this game"));
    }
    apply_queued(&state).await;
    let left = state_of(&state, &package).await;
    let waiting = left["status"] == "queued";
    super::announce(&state).await;
    Ok(Json(json!({ "ok": true, "updated": left.is_null(), "waiting": waiting, "update": left })))
}

/// POST /api/games/updates/{package}/rating-ok: an admin shows a game whose store rating went
/// above this Llamble's highest allowed rating (that rating only: a higher one hides it again).
pub async fn rating_ok(State(state): State<Shared>, auth: AuthUser, Path(package): Path<String>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    if !(auth.is_master || (auth.is_admin && manager(&state, &auth))) {
        return Err(AppError::forbidden_msg("An admin OKs a game's new rating"));
    }
    let Some(r) = store_rating(&package) else { return Err(AppError::not_found()) };
    sqlx::query("UPDATE game_store_info SET rating_ok = ? WHERE package = ?").bind(&r).bind(&package).execute(&state.db).await?;
    if let Some(mut d) = DETAILS.get_mut(&package) {
        d.1 = Some(r.clone());
    }
    super::refresh_manifests();
    super::announce(&state).await;
    Ok(Json(json!({ "ok": true, "rating": r })))
}

#[cfg(test)]
mod tests {
    use super::out_of_date;

    #[test]
    fn rollbacks_count() {
        assert!(!out_of_date("1.0", None, Some("1.0"), None));
        assert!(out_of_date("1.1", None, Some("1.0"), None), "a lower version the store calls current");
        assert!(out_of_date("1.0", Some("a"), Some("1.0"), Some("b")), "same version, new release");
        assert!(out_of_date("1.0", None, Some("1.0"), Some("b")), "installed before releases");
        assert!(!out_of_date("1.0", Some("a"), Some("1.0"), Some("a")));
        assert!(!out_of_date("1.0", Some("a"), None, None), "no build on the channel now");
    }
}
