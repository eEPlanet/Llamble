//! Stats, leaderboards and achievements, for this instance.
//!
//! A game's manifest declares its stats and achievements:
//!   "stats": [{"id": "captures", "name": "Captures", "kind": "sum" | "max" | "min" | "count", "higher_is_better": true}]
//!   "achievements": [{"id": "first_win", "name": "First win", "picture": "...", "goal": {"stat": "wins", "value": 1} | "game"}]
//!   "levels": {"stat": "xp", "per_level": 100}   (optional: levels from an xp stat)
//! The referee's outcome may carry per-player stats {"stats": {"0": {"captures": 3}}} and
//! unlocks {"unlocks": {"0": ["perfect_game"]}} (only for "game" goals; Llamble checks the rest).
//! Llamble always counts "games_played" and "wins". Stats are kept per person, package, game
//! and mode (all-time totals) plus every match. Matches run by this instance's referee are verified.

use crate::error::{new_id, now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS game_stats (
    user_id TEXT NOT NULL,
    package_id TEXT NOT NULL,
    game TEXT NOT NULL,
    mode TEXT NOT NULL DEFAULT '',
    stat TEXT NOT NULL,
    value REAL NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, package_id, game, mode, stat)
);
CREATE INDEX IF NOT EXISTS idx_game_stats_board ON game_stats(package_id, game, stat);
CREATE TABLE IF NOT EXISTS game_matches (
    id TEXT PRIMARY KEY,
    package_id TEXT NOT NULL,
    game TEXT NOT NULL,
    mode TEXT NOT NULL DEFAULT '',
    lobby TEXT,
    outcome TEXT NOT NULL,
    verified INTEGER NOT NULL DEFAULT 1,
    ended_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS game_match_players (
    match_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    slot INTEGER NOT NULL,
    won INTEGER NOT NULL,
    stats TEXT NOT NULL,
    PRIMARY KEY (match_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_game_match_players ON game_match_players(user_id);
CREATE TABLE IF NOT EXISTS game_achievements (
    user_id TEXT NOT NULL,
    package_id TEXT NOT NULL,
    game TEXT NOT NULL,
    achievement TEXT NOT NULL,
    unlocked_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, package_id, game, achievement)
);
"#,
    )
    .execute(&state.db)
    .await;
}

const BUILT_IN: [(&str, &str); 2] = [("games_played", "Games played"), ("wins", "Wins")];

/// The game's stats: its own plus the built-in ones (unless it declares those itself).
pub fn stat_defs(gi: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = gi["stats"].as_array().cloned().unwrap_or_default().into_iter().filter(|s| s["id"].is_string()).take(50).collect();
    for (id, name) in BUILT_IN {
        if !out.iter().any(|s| s["id"] == id) {
            out.push(json!({ "id": id, "name": name, "kind": "sum", "higher_is_better": true }));
        }
    }
    out
}

fn def<'a>(defs: &'a [Value], stat: &str) -> Option<&'a Value> {
    defs.iter().find(|s| s["id"].as_str() == Some(stat))
}

fn kind(d: &Value) -> &str {
    match d["kind"].as_str() {
        Some(k @ ("sum" | "max" | "min" | "count")) => k,
        _ => "sum",
    }
}

fn higher_better(d: &Value) -> bool {
    d["higher_is_better"].as_bool().unwrap_or(kind(d) != "min")
}

/// SQL to combine one stat across modes.
fn agg(d: &Value) -> &'static str {
    match kind(d) {
        "max" => "MAX(value)",
        "min" => "MIN(value)",
        _ => "SUM(value)",
    }
}

fn level(gi: &Value, total: f64) -> Option<i64> {
    let per = gi["levels"]["per_level"].as_f64().filter(|p| *p > 0.0)?;
    Some(1 + (total.max(0.0) / per).floor() as i64)
}

async fn total(state: &Shared, uid: &str, package: &str, game: &str, d: &Value) -> Option<f64> {
    let q = format!("SELECT {} FROM game_stats WHERE user_id = ? AND package_id = ? AND game = ? AND stat = ?", agg(d));
    sqlx::query_scalar::<_, Option<f64>>(&q).bind(uid).bind(package).bind(game).bind(d["id"].as_str().unwrap_or("")).fetch_one(&state.db).await.ok().flatten()
}

/// A finished match: store it, update everyone's totals, unlock achievements. Returns the
/// events for each person: (user, [messages]).
pub async fn record_match(state: &Shared, m: &Value, package: &str, game: &str, mode: &str, lobby: &str, outcome: &Value, players: &[(usize, String)]) -> Vec<(String, Vec<Value>)> {
    let Some(gi) = super::game_of(m, game).cloned() else { return vec![] };
    if players.is_empty() {
        return vec![];
    }
    let defs = stat_defs(&gi);
    let mode: String = mode.chars().take(40).collect();
    let now = now_ms();
    let mid = new_id();
    let winners: Vec<usize> = outcome["winners"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect()).unwrap_or_default();
    let mut slim = outcome.clone();
    if let Some(o) = slim.as_object_mut() {
        o.remove("unlocks");
    }
    let _ = sqlx::query("INSERT INTO game_matches (id, package_id, game, mode, lobby, outcome, verified, ended_at) VALUES (?, ?, ?, ?, ?, ?, 1, ?)")
        .bind(&mid)
        .bind(package)
        .bind(game)
        .bind(&mode)
        .bind(lobby)
        .bind(slim.to_string().chars().take(8000).collect::<String>())
        .bind(now)
        .execute(&state.db)
        .await;
    let mut out = vec![];
    for (slot, uid) in players {
        let won = winners.contains(slot);
        // this match's numbers: the game's (declared ones only) plus Llamble's own
        let mut mine = Map::new();
        if let Some(o) = outcome["stats"][slot.to_string()].as_object() {
            for (k, v) in o {
                if let (Some(_), Some(x)) = (def(&defs, k), v.as_f64().filter(|x| x.is_finite())) {
                    mine.insert(k.clone(), json!(x));
                }
            }
        }
        if !gi["stats"].as_array().map(|a| a.iter().any(|s| s["id"] == "games_played")).unwrap_or(false) {
            mine.insert("games_played".into(), json!(1));
        }
        if !gi["stats"].as_array().map(|a| a.iter().any(|s| s["id"] == "wins")).unwrap_or(false) {
            mine.insert("wins".into(), json!(if won { 1 } else { 0 }));
        }
        let _ = sqlx::query("INSERT OR REPLACE INTO game_match_players (match_id, user_id, slot, won, stats) VALUES (?, ?, ?, ?, ?)")
            .bind(&mid)
            .bind(uid)
            .bind(*slot as i64)
            .bind(won)
            .bind(Value::Object(mine.clone()).to_string())
            .execute(&state.db)
            .await;
        for (k, v) in &mine {
            let d = def(&defs, k).unwrap();
            let x = v.as_f64().unwrap_or(0.0);
            let old: Option<f64> = sqlx::query_scalar("SELECT value FROM game_stats WHERE user_id = ? AND package_id = ? AND game = ? AND mode = ? AND stat = ?")
                .bind(uid)
                .bind(package)
                .bind(game)
                .bind(&mode)
                .bind(k)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();
            let new = match (kind(d), old) {
                ("count", o) => o.unwrap_or(0.0) + if x != 0.0 { 1.0 } else { 0.0 },
                ("max", Some(o)) => o.max(x),
                ("min", Some(o)) => o.min(x),
                ("sum", o) => o.unwrap_or(0.0) + x,
                (_, None) => x,
                (_, Some(o)) => o,
            };
            let _ = sqlx::query("INSERT OR REPLACE INTO game_stats (user_id, package_id, game, mode, stat, value, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
                .bind(uid)
                .bind(package)
                .bind(game)
                .bind(&mode)
                .bind(k)
                .bind(new)
                .bind(now)
                .execute(&state.db)
                .await;
        }
        // achievements: stat goals Llamble checks; "game" goals the game unlocks
        let game_unlocks: Vec<String> = outcome["unlocks"][slot.to_string()].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let mut events = vec![];
        let mut totals = Map::new();
        for d in &defs {
            if let Some(t) = total(state, uid, package, game, d).await {
                totals.insert(d["id"].as_str().unwrap_or("").into(), json!(t));
            }
        }
        for a in gi["achievements"].as_array().cloned().unwrap_or_default().iter().take(200) {
            let Some(aid) = a["id"].as_str() else { continue };
            let reached = match &a["goal"] {
                Value::String(s) if s == "game" => game_unlocks.iter().any(|u| u == aid),
                Value::Object(g) => {
                    let stat = g.get("stat").and_then(|s| s.as_str()).unwrap_or("");
                    let target = g.get("value").and_then(|v| v.as_f64()).unwrap_or(f64::MAX);
                    match (def(&defs, stat), totals.get(stat).and_then(|t| t.as_f64())) {
                        (Some(d), Some(t)) => {
                            if higher_better(d) {
                                t >= target
                            } else {
                                t <= target
                            }
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
            if !reached {
                continue;
            }
            let r = sqlx::query("INSERT OR IGNORE INTO game_achievements (user_id, package_id, game, achievement, unlocked_at) VALUES (?, ?, ?, ?, ?)")
                .bind(uid)
                .bind(package)
                .bind(game)
                .bind(aid)
                .bind(now)
                .execute(&state.db)
                .await;
            if r.map(|r| r.rows_affected() > 0).unwrap_or(false) {
                events.push(json!({ "op": "achievement", "game": game, "id": aid, "name": a["name"], "picture": a["picture"] }));
            }
        }
        let lvl = gi["levels"]["stat"].as_str().and_then(|s| totals.get(s)).and_then(|t| t.as_f64()).and_then(|t| level(&gi, t));
        events.insert(0, json!({ "op": "stats", "game": game, "mode": mode, "match": mine, "totals": totals, "level": lvl, "verified": true }));
        out.push((uid.clone(), events));
    }
    out
}

// ---------------------------------------------------------------- API

#[derive(Deserialize)]
pub struct BoardQ {
    pub game: Option<String>,
    pub stat: Option<String>,
    pub mode: Option<String>,
    pub limit: Option<i64>,
}

fn pick_game(m: &Value, game: Option<&str>) -> ApiResult<Value> {
    match game {
        Some(g) => super::game_of(m, g).cloned().ok_or_else(AppError::not_found),
        None => m["games"].as_array().and_then(|a| a.first()).cloned().ok_or_else(AppError::not_found),
    }
}

/// A leaderboard: one game, one stat, one mode (or all modes), for this instance.
pub async fn leaderboard(State(state): State<Shared>, _auth: AuthUser, Path(package): Path<String>, Query(q): Query<BoardQ>) -> ApiResult<Json<Value>> {
    super::require_enabled(&state)?;
    let (_, m) = super::active(&state, &package).await.ok_or_else(AppError::not_found)?;
    let gi = pick_game(&m, q.game.as_deref())?;
    let game = gi["id"].as_str().unwrap_or("").to_string();
    let defs = stat_defs(&gi);
    let stat = q.stat.clone().unwrap_or_else(|| gi["levels"]["stat"].as_str().map(String::from).unwrap_or("wins".into()));
    let d = def(&defs, &stat).cloned().ok_or_else(|| AppError::bad("No such stat"))?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let order = if higher_better(&d) { "DESC" } else { "ASC" };
    let mode = q.mode.clone().unwrap_or_default();
    let sql = format!(
        "SELECT s.user_id, COALESCE(NULLIF(u.display_name, ''), u.username), {} AS v FROM game_stats s JOIN users u ON u.id = s.user_id \
         WHERE s.package_id = ? AND s.game = ? AND s.stat = ? AND (? = '' OR s.mode = ?) GROUP BY s.user_id ORDER BY v {order} LIMIT ?",
        agg(&d).replace("value", "s.value")
    );
    let rows: Vec<(String, String, f64)> = sqlx::query_as(&sql).bind(&package).bind(&game).bind(&stat).bind(&mode).bind(&mode).bind(limit).fetch_all(&state.db).await?;
    let lvl_def = gi["levels"]["stat"].as_str().and_then(|s| def(&defs, s)).cloned();
    let mut out = vec![];
    for (i, (uid, name, v)) in rows.into_iter().enumerate() {
        let lvl = match &lvl_def {
            Some(ld) => total(&state, &uid, &package, &game, ld).await.and_then(|t| level(&gi, t)),
            None => None,
        };
        out.push(json!({ "rank": i + 1, "user": uid, "name": name, "value": v, "level": lvl }));
    }
    let modes: Vec<String> = sqlx::query_scalar("SELECT DISTINCT mode FROM game_stats WHERE package_id = ? AND game = ? AND mode != '' ORDER BY mode").bind(&package).bind(&game).fetch_all(&state.db).await?;
    Ok(Json(json!({ "game": game, "stat": stat, "mode": mode, "stats": defs, "modes": modes, "rows": out, "verified": true })))
}

#[derive(Deserialize)]
pub struct UserQ {
    pub game: Option<String>,
}

fn who(auth: &AuthUser, uid: &str) -> String {
    if uid == "@me" {
        auth.id.clone()
    } else {
        uid.to_string()
    }
}

/// A person's stats in a package's games: all-time totals per mode, level, recent matches.
pub async fn user_stats(State(state): State<Shared>, auth: AuthUser, Path((package, uid)): Path<(String, String)>, Query(q): Query<UserQ>) -> ApiResult<Json<Value>> {
    super::require_enabled(&state)?;
    let uid = who(&auth, &uid);
    let (_, m) = super::active(&state, &package).await.ok_or_else(AppError::not_found)?;
    let mut games = vec![];
    for gi in m["games"].as_array().cloned().unwrap_or_default() {
        let game = gi["id"].as_str().unwrap_or("").to_string();
        if q.game.as_deref().map(|g| g != game).unwrap_or(false) {
            continue;
        }
        let defs = stat_defs(&gi);
        let rows: Vec<(String, String, f64)> = sqlx::query_as("SELECT mode, stat, value FROM game_stats WHERE user_id = ? AND package_id = ? AND game = ? ORDER BY mode, stat").bind(&uid).bind(&package).bind(&game).fetch_all(&state.db).await?;
        let mut totals = Map::new();
        for d in &defs {
            if let Some(t) = total(&state, &uid, &package, &game, d).await {
                totals.insert(d["id"].as_str().unwrap_or("").into(), json!(t));
            }
        }
        let lvl = gi["levels"]["stat"].as_str().and_then(|s| totals.get(s)).and_then(|t| t.as_f64()).and_then(|t| level(&gi, t));
        let by_mode: Vec<Value> = rows.into_iter().map(|(mode, stat, v)| json!({ "mode": mode, "stat": stat, "value": v })).collect();
        let matches: Vec<(String, String, i64, bool, String, i64)> = sqlx::query_as(
            "SELECT m.id, m.mode, p.slot, p.won, p.stats, m.ended_at FROM game_match_players p JOIN game_matches m ON m.id = p.match_id WHERE p.user_id = ? AND m.package_id = ? AND m.game = ? ORDER BY m.ended_at DESC LIMIT 20",
        )
        .bind(&uid)
        .bind(&package)
        .bind(&game)
        .fetch_all(&state.db)
        .await?;
        let matches: Vec<Value> = matches
            .into_iter()
            .map(|(id, mode, slot, won, st, at)| json!({ "id": id, "mode": mode, "slot": slot, "won": won, "stats": serde_json::from_str::<Value>(&st).unwrap_or(Value::Null), "ended_at": at, "verified": true }))
            .collect();
        games.push(json!({ "game": game, "name": gi["name"], "stats": defs, "totals": totals, "by_mode": by_mode, "level": lvl, "matches": matches }));
    }
    Ok(Json(json!({ "user": uid, "package": package, "games": games })))
}

/// A person's achievements in a package's games (locked ones too, so the list shows goals).
pub async fn achievements(State(state): State<Shared>, auth: AuthUser, Path((package, uid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    super::require_enabled(&state)?;
    let uid = who(&auth, &uid);
    let (_, m) = super::active(&state, &package).await.ok_or_else(AppError::not_found)?;
    let got: Vec<(String, String, i64)> = sqlx::query_as("SELECT game, achievement, unlocked_at FROM game_achievements WHERE user_id = ? AND package_id = ?").bind(&uid).bind(&package).fetch_all(&state.db).await?;
    let mut out = vec![];
    for gi in m["games"].as_array().cloned().unwrap_or_default() {
        let game = gi["id"].as_str().unwrap_or("");
        for a in gi["achievements"].as_array().cloned().unwrap_or_default() {
            let Some(aid) = a["id"].as_str() else { continue };
            let at = got.iter().find(|(g, x, _)| g == game && x == aid).map(|(_, _, t)| *t);
            out.push(json!({ "game": game, "id": aid, "name": a["name"], "picture": a["picture"], "goal": a["goal"], "unlocked": at.is_some(), "unlocked_at": at }));
        }
    }
    Ok(Json(json!({ "user": uid, "package": package, "achievements": out })))
}
