//! What's running (Settings → What's running, for the people who manage games and apps): every
//! game or app program running on this Llamble (or on a player's PC for a player-hosted game),
//! since when, and why it's running (players, a lobby keeping it ready, always on, people in it,
//! work in progress), with Stop. Games are read from the games module as they are; this page
//! only stops them the ways the games module already offers.
//!
//! Words: the program a game or app runs is never called a server here: it's Running, Starting…,
//! Not running, or Hosted by <name>.

use super::{manager, runtime, storage};
use crate::error::{now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::Json;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

/// Referees don't say when they started: the first time this page's watcher saw each one.
static REF_SEEN: Lazy<DashMap<String, i64>> = Lazy::new(Default::default);

fn note_referees() {
    let now = now_ms();
    let live: Vec<String> = crate::games::referee::running().into_iter().map(|(p, v, ..)| format!("{p}@{v}")).collect();
    REF_SEEN.retain(|k, _| live.contains(k));
    for k in live {
        REF_SEEN.entry(k).or_insert(now);
    }
}

/// Watches the games' referees so their "since" is known.
pub fn start(_state: Shared) {
    tokio::spawn(async move {
        loop {
            note_referees();
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

async fn name_of(state: &Shared, uid: &str) -> String {
    let r: Option<(String, String)> = sqlx::query_as("SELECT display_name, username FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    r.map(|(d, u)| if d.is_empty() { u } else { d }).unwrap_or_else(|| "someone".into())
}

fn why(code: &str, text: impl Into<String>) -> Value {
    json!({ "code": code, "text": text.into() })
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// One app's program: why it's running and when it stops.
async fn app_item(state: &Shared, app: &str, p: &runtime::AppProc) -> Value {
    let m = super::active(state, app).await.map(|x| x.1).unwrap_or(Value::Null);
    let s = storage::settings(state, app).await;
    let keep = runtime::keep_of(&m, &s);
    let mut reasons = vec![];
    let people = runtime::people_in(app);
    if !people.is_empty() {
        let mut names = vec![];
        for (u, _) in people.iter().take(5) {
            names.push(name_of(state, u).await);
        }
        let more = if people.len() > names.len() { format!(" and {} more", people.len() - names.len()) } else { String::new() };
        reasons.push(why("people", format!("{} in it: {}{more}", plural(people.len(), "person", "people"), names.join(", "))));
    }
    let waiting = p.waiting();
    if waiting > 0 || p.is_busy() {
        reasons.push(why("work", if p.is_busy() { "Work in progress (the app says it's busy)".to_string() } else { format!("Work in progress ({})", plural(waiting, "request", "requests")) }));
    }
    if keep.kept {
        reasons.push(if keep.always_on && s.idle_stop_s.is_none() { why("always_on", "Always on (the app asks to keep running)") } else { why("kept", "Kept running (your setting)") });
    }
    if keep.always_on && keep.quiet_now && !keep.kept {
        reasons.push(why("quiet", "Always on, but it's quiet hours: it stops when nobody's in it"));
    }
    let stops_at = match keep.idle_ms {
        Some(idle) if people.is_empty() && waiting == 0 && !p.is_busy() => Some(p.idle_from() + idle),
        _ => None,
    };
    if reasons.is_empty() {
        reasons.push(why("idle", "Nobody's in it: it stops soon"));
    }
    json!({
        "kind": "app", "id": app, "name": m["name"].as_str().unwrap_or(app), "version": p.version,
        "state": if p.is_ready() { "running" } else { "starting" }, "since": p.started_at,
        "why": reasons, "stops_at": stops_at, "idle_s": keep.idle_ms.map(|x| x / 1000), "always_on": keep.always_on,
        "hosted_by": Value::Null, "pid": p.pid,
        "stop": { "kind": "app", "id": app },
    })
}

/// The games' programs, from the games module's own readout.
async fn game_items(state: &Shared) -> Vec<Value> {
    note_referees();
    let all = crate::games::rt::servers(state).await;
    let names: std::collections::HashMap<String, (String, bool)> = {
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT id, manifest FROM game_packages WHERE active = 1").fetch_all(&state.db).await.unwrap_or_default();
        rows.into_iter()
            .map(|(id, raw)| {
                let m: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                let n = m["name"].as_str().unwrap_or(&id).to_string();
                (id, (n, runtime::always_on(&m)))
            })
            .collect()
    };
    let mut out = vec![];
    for sv in all["servers"].as_array().cloned().unwrap_or_default() {
        let package = sv["package"].as_str().unwrap_or("").to_string();
        let version = sv["version"].as_str().unwrap_or("").to_string();
        let (name, always) = names.get(&package).cloned().unwrap_or_else(|| (package.clone(), false));
        let kind = sv["kind"].as_str().unwrap_or("");
        let mut reasons = vec![];
        let mut since = sv["started"].as_i64();
        let mut hosted_by = Value::Null;
        let stop;
        if kind == "referee" {
            since = REF_SEEN.get(&format!("{package}@{version}")).map(|t| *t);
            let tables = sv["tables"].as_u64().unwrap_or(0) as usize;
            if tables > 0 {
                reasons.push(why("players", format!("{} being played", plural(tables, "game", "games"))));
            }
            stop = json!({ "kind": "game", "id": package, "version": version, "referee": true });
        } else {
            let matches = sv["matches"].as_array().cloned().unwrap_or_default();
            let players: u64 = matches.iter().map(|m| m["conns"].as_u64().unwrap_or(0)).sum();
            if !matches.is_empty() {
                reasons.push(why("players", format!("{} playing, {}", plural(players as usize, "person", "people"), plural(matches.len(), "game", "games"))));
            }
            if let Some(h) = sv["host"].as_str() {
                let n = name_of(state, h).await;
                hosted_by = json!({ "id": h, "name": n });
                reasons.push(why("hosted", format!("Hosted by {n}")));
            }
            let warm = crate::games::rt::warm_holds(&package, &version);
            if warm > 0 && sv["host"].is_null() {
                reasons.push(why("lobby", format!("{} keeping it ready", plural(warm, "lobby is", "lobbies are"))));
            }
            stop = json!({ "kind": "game", "id": package, "version": version, "process": sv["process"] });
        }
        if always {
            reasons.push(why("always_on", "Always on (the game asks to keep running)"));
        }
        if reasons.is_empty() {
            reasons.push(why("idle", "Nobody's playing: it stops soon"));
        }
        out.push(json!({
            "kind": "game", "id": package, "name": name, "version": version,
            "state": if sv["stopping"].as_bool() == Some(true) { "stopping" } else { "running" }, "since": since,
            "why": reasons, "stops_at": Value::Null, "always_on": always, "hosted_by": hosted_by, "pid": sv["pid"],
            "stop": stop,
        }));
    }
    out
}

/// Every game and app program running now.
pub async fn list(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let mut items = vec![];
    for (app, p) in runtime::running() {
        items.push(app_item(&state, &app, &p).await);
    }
    items.extend(game_items(&state).await);
    // apps that aren't running, with why they stopped (so an admin sees "Not running" too)
    let mut stopped = vec![];
    for id in super::installed_ids(&state).await {
        if items.iter().any(|i| i["kind"] == "app" && i["id"] == id.as_str()) {
            continue;
        }
        let Some((v, m)) = super::active(&state, &id).await else { continue };
        let st = runtime::status(&id);
        stopped.push(json!({ "kind": "app", "id": id, "name": m["name"], "version": v, "state": st["state"], "stopped_at": st["stopped_at"], "stopped_why": st["stopped_why"], "always_on": runtime::always_on(&m) }));
    }
    Ok(Json(json!({ "items": items, "not_running": stopped, "default_idle_s": runtime::default_idle_ms() / 1000 })))
}

#[derive(Deserialize)]
pub struct StopReq {
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub process: Option<u64>,
    #[serde(default)]
    pub referee: bool,
}

/// Stop one program. An app starts again when someone opens it; a game's program when someone
/// starts a game (games being played on it end).
pub async fn stop(State(state): State<Shared>, auth: AuthUser, Json(r): Json<StopReq>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    match r.kind.as_str() {
        "app" => {
            super::app_or_404(&state, &r.id).await?;
            runtime::log(&r.id, format!("stopped by {} (What's running)", auth.id));
            runtime::admin_stop(&state, &r.id).await;
        }
        "game" => {
            let version = r.version.clone().unwrap_or_default();
            if r.referee {
                crate::games::referee::stop(&r.id, &version);
            } else if let Some(n) = r.process {
                // only a process of this game
                match crate::games::rt::proc_of(n) {
                    Some(p) if p.package == r.id => crate::games::rt::end_hosted(n),
                    _ => return Err(AppError::not_found()),
                }
            } else {
                return Err(AppError::bad("Which one?"));
            }
            tracing::info!("game {}@{version} stopped by {} (What's running)", r.id, auth.id);
        }
        _ => return Err(AppError::bad("Which one?")),
    }
    list(State(state), auth).await
}
