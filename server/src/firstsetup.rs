//! The first-time setup of a new instance: the Master Admin's walkthrough (or Advanced setup),
//! and what they left for later. Only where it stopped and what was answered is kept here; every
//! page of the walkthrough saves through the same requests as the Settings pages.
//!
//! An instance that existed before this has nothing saved: the walkthrough never opens by itself
//! there and nothing is on its to-do list, but the Master Admin can start it from Settings.
use crate::error::{ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    /// "choice" (walkthrough or advanced?), "1" to "6" (the page they're on), "router" (the steps
    /// after page 4), "ready" (the last page), "advanced" (in the settings) or "done"
    pub step: String,
    /// where "Finish later" left the walkthrough ("" = it was finished, or never started)
    pub left_at: String,
    /// "family", "friends", "work" or "other"
    pub who: String,
    /// "home", "direct" or "relay": what they want, which may not be set up yet
    pub away: String,
    /// what they want once the Llamble account is linked
    pub games: bool,
    pub apps: bool,
    /// the reminder on Home was hidden
    pub hidden: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { step: "done".into(), left_at: String::new(), who: String::new(), away: String::new(), games: true, apps: true, hidden: true }
    }
}

const STEPS: [&str; 11] = ["choice", "1", "2", "3", "4", "router", "5", "6", "ready", "advanced", "done"];

pub async fn load(state: &Shared) -> Setup {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'setup'").fetch_optional(&state.db).await.ok().flatten();
    v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

async fn save(state: &Shared, s: &Setup) -> ApiResult<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('setup', ?)").bind(json!(s).to_string()).execute(&state.db).await?;
    Ok(())
}

/// A new instance was just made (its first account): the walkthrough is waiting.
pub async fn begin(state: &Shared) -> ApiResult<()> {
    save(state, &Setup { step: "choice".into(), hidden: false, ..Default::default() }).await
}

/// For the Master Admin's app at sign-in; null for everyone else.
/// (LLAMBLE_SKIP_TUTORIAL=1: automated tests make instances and don't want the walkthrough)
pub async fn for_ready(state: &Shared, auth: &AuthUser) -> Value {
    if !auth.is_master || crate::play::on() || std::env::var("LLAMBLE_SKIP_TUTORIAL").as_deref() == Ok("1") {
        return Value::Null;
    }
    let mut v = page(state).await;
    // the welcome tour comes right after the first-time setup
    v["tour"] = json!(matches!(sqlx::query_scalar::<_, Option<i64>>("SELECT tutorial_at FROM users WHERE id = ?").bind(&auth.id).fetch_one(&state.db).await, Ok(None)));
    v
}

/// Is the walkthrough open? The welcome tour waits for it.
pub fn open(v: &Value) -> bool {
    v["step"].as_str().is_some_and(|s| s != "done")
}

async fn page(state: &Shared) -> Value {
    let s = load(state).await;
    let linked = crate::games::store::linked(state).await.is_some();
    let mut todo = vec![];
    if !s.hidden && s.step == "done" {
        if !s.left_at.is_empty() {
            todo.push("walk");
        }
        // (a page they never got to is part of "walk")
        if matches!(s.away.as_str(), "direct" | "relay") && !crate::remote::reachable(state).await {
            todo.push("away");
        }
        let b = crate::backup::config(state).await;
        if b.on && b.places.iter().filter(|p| p.on).all(|p| p.kind == "local") {
            todo.push("backups");
        }
        if !linked && s.left_at.is_empty() && (s.games || s.apps) {
            todo.push("link");
        }
    }
    let mut v = json!(s);
    v["linked"] = json!(linked);
    v["todo"] = json!(todo);
    v
}

fn master(auth: &AuthUser) -> ApiResult<()> {
    if auth.is_master {
        Ok(())
    } else {
        Err(AppError::forbidden_msg("Only the Master Admin sets up this instance"))
    }
}

/// GET /api/admin/setup
pub async fn get(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    master(&auth)?;
    Ok(Json(page(&state).await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub step: Option<String>,
    pub left_at: Option<String>,
    pub who: Option<String>,
    pub away: Option<String>,
    pub games: Option<bool>,
    pub apps: Option<bool>,
    pub hidden: Option<bool>,
}

/// PUT /api/admin/setup: only what's named changes.
pub async fn put(State(state): State<Shared>, auth: AuthUser, Json(r): Json<Change>) -> ApiResult<Json<Value>> {
    master(&auth)?;
    let bad = |v: &Option<String>, ok: &[&str]| v.as_deref().is_some_and(|x| !ok.contains(&x));
    if bad(&r.step, &STEPS) || bad(&r.left_at, &["", "1", "2", "3", "4", "5", "6"]) || bad(&r.who, &["", "family", "friends", "work", "other"]) || bad(&r.away, &["", "home", "direct", "relay"]) {
        return Err(AppError::bad("That isn't a setup page Llamble knows."));
    }
    static EDIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    {
        let _g = EDIT.lock().await;
        let mut s = load(&state).await;
        for (to, v) in [(&mut s.step, r.step), (&mut s.left_at, r.left_at), (&mut s.who, r.who), (&mut s.away, r.away)] {
            if let Some(v) = v {
                *to = v;
            }
        }
        for (to, v) in [(&mut s.games, r.games), (&mut s.apps, r.apps), (&mut s.hidden, r.hidden)] {
            if let Some(v) = v {
                *to = v;
            }
        }
        save(&state, &s).await?;
    }
    Ok(Json(page(&state).await))
}
