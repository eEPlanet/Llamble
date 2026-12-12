//! Storage for apps (APP_PROTOCOL section 5): every app lists its storage kinds with a keep
//! time, and Llamble does the erasing (once a day, `storage.erase` per kind with
//! `before = now - keep`; never Kept items unless the admin set a Kept time). Admins see usage,
//! change keep times, purge and run the erase; people see what each app keeps for them, export
//! it and delete their own (guardians for their kids). People who leave the Llamble and removed
//! apps keep their data for the admin's time (30 days by default), then it goes.

use super::{app_or_404, iso, manager, parse_keep, runtime, storage_kinds, valid_keep};
use crate::error::{now_ms, random_token, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

/// An admin's settings for one app.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct AppSettings {
    /// the app may ask Llamble to look web pages up (with the `web_lookups` permission)
    pub web_lookups: bool,
    pub lookups_per_hour: u32,
    /// the biggest upload, in MB
    pub upload_mb: u64,
    /// calls per person per minute
    pub requests_per_min: u32,
    /// when the daily erase last ran
    pub last_erase: i64,
    /// stop the app's program after this many seconds with nobody in it and no work in progress;
    /// None: the default (10 minutes, or kept running for an always-on app); 0: keep it running
    pub idle_stop_s: Option<i64>,
    /// an always-on app isn't kept running in these hours (it stops when nobody's in it)
    pub quiet_hours: Option<QuietHours>,
    /// a paid app sold by people: days a seat stays held by someone who stopped opening the app
    pub seat_keep_days: u32,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings { web_lookups: true, lookups_per_hour: 120, upload_mb: 15, requests_per_min: 600, last_erase: 0, idle_stop_s: None, quiet_hours: None, seat_keep_days: 30 }
    }
}

/// Quiet hours for an always-on app: "23:00" to "07:00" in the admin's time zone.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct QuietHours {
    pub start: String,
    pub end: String,
    /// the admin's time zone when saved: minutes to add to UTC (e.g. -300 for EST)
    #[serde(default)]
    pub utc_offset_min: i32,
}

fn hhmm(s: &str) -> Option<i64> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

impl QuietHours {
    pub fn valid(&self) -> bool {
        hhmm(&self.start).is_some() && hhmm(&self.end).is_some() && self.start.trim() != self.end.trim() && (-14 * 60..=14 * 60).contains(&self.utc_offset_min)
    }

    /// Is this moment (ms since 1970) inside the quiet hours?
    pub fn inside(&self, at_ms: i64) -> bool {
        let (Some(start), Some(end)) = (hhmm(&self.start), hhmm(&self.end)) else { return false };
        let m = ((at_ms + self.utc_offset_min as i64 * 60_000) / 60_000).rem_euclid(1440);
        if start <= end {
            m >= start && m < end
        } else {
            m >= start || m < end
        }
    }
}

/// Settings for every app here.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct AllSettings {
    /// days a person's data is kept after they leave the Llamble (so they can export it)
    pub person_keep_days: i64,
}

impl Default for AllSettings {
    fn default() -> Self {
        AllSettings { person_keep_days: 30 }
    }
}

pub async fn settings(state: &Shared, app: &str) -> AppSettings {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM app_settings WHERE app = ?").bind(app).fetch_optional(&state.db).await.ok().flatten();
    raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default()
}

async fn save_settings(state: &Shared, app: &str, s: &AppSettings) {
    let _ = sqlx::query("INSERT OR REPLACE INTO app_settings (app, value) VALUES (?, ?)").bind(app).bind(serde_json::to_string(s).unwrap_or_default()).execute(&state.db).await;
}

pub async fn all_settings(state: &Shared) -> AllSettings {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM app_settings WHERE app = '*'").fetch_optional(&state.db).await.ok().flatten();
    raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default()
}

pub async fn person_keep_ms(state: &Shared) -> i64 {
    all_settings(state).await.person_keep_days.clamp(0, 3650) * 24 * 3600 * 1000
}

/// Each storage kind's keep time now (the admin's, else the manifest's).
pub async fn keep_times(state: &Shared, app: &str, m: &Value) -> Value {
    let admin: Vec<(String, String)> = sqlx::query_as("SELECT kind, keep FROM app_keep WHERE app = ?").bind(app).fetch_all(&state.db).await.unwrap_or_default();
    let mut out = serde_json::Map::new();
    for (kind, keep) in storage_kinds(m) {
        let k = admin.iter().find(|(a, _)| *a == kind).map(|(_, v)| v.clone()).unwrap_or(keep);
        out.insert(kind, json!(k));
    }
    Value::Object(out)
}

/// The Kept store's keep time (None: forever, the default).
async fn kept_time(state: &Shared, app: &str) -> Option<String> {
    sqlx::query_scalar("SELECT keep FROM app_keep WHERE app = ? AND kind = '_kept'").bind(app).fetch_optional(&state.db).await.ok().flatten()
}

/// The daily erase for one app: each kind with a keep time, and Kept items when the admin set a
/// time for them.
pub async fn erase(state: &Shared, app: &str) -> Value {
    let Some((_, m)) = super::active(state, app).await else { return json!({}) };
    let keep = keep_times(state, app, &m).await;
    let kept = kept_time(state, app).await.and_then(|k| parse_keep(&k));
    let now = now_ms();
    let mut out = serde_json::Map::new();
    for (kind, _) in storage_kinds(&m) {
        let mut r = json!({});
        if let Some(ms) = keep[&kind].as_str().and_then(parse_keep) {
            r["items"] = runtime::ask(state, app, json!({ "op": "storage.erase", "kind": kind, "before": iso(now - ms), "kept": false }), 120).await;
        }
        if let Some(ms) = kept {
            r["kept"] = runtime::ask(state, app, json!({ "op": "storage.erase", "kind": kind, "before": iso(now - ms), "kept": true }), 120).await;
        }
        if r.as_object().map(|o| !o.is_empty()).unwrap_or(false) {
            out.insert(kind, r);
        }
    }
    let mut s = settings(state, app).await;
    s.last_erase = now;
    save_settings(state, app, &s).await;
    runtime::log(app, format!("daily erase: {}", Value::Object(out.clone())));
    Value::Object(out)
}

fn erase_every_ms() -> i64 {
    std::env::var("LLAMBLE_APP_ERASE_EVERY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(24 * 3600 * 1000)
}

/// Once a day per app: the erase; also removed apps and people whose time is up.
pub fn start(state: Shared) {
    super::bridge::start_sweeper(state.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        loop {
            let every = erase_every_ms();
            for app in super::installed_ids(&state).await {
                if now_ms() - settings(&state, &app).await.last_erase >= every {
                    erase(&state, &app).await;
                }
            }
            let now = now_ms();
            let due: Vec<String> = sqlx::query_scalar("SELECT id FROM app_removed WHERE delete_after <= ?").bind(now).fetch_all(&state.db).await.unwrap_or_default();
            for id in due {
                super::forget(&state, &id).await;
            }
            let gone: Vec<(String, String)> = sqlx::query_as("SELECT app, user_id FROM app_person_removed WHERE delete_after <= ?").bind(now).fetch_all(&state.db).await.unwrap_or_default();
            for (app, uid) in gone {
                if super::active(&state, &app).await.is_none() {
                    continue;
                }
                let r = runtime::ask(&state, &app, json!({ "op": "storage.purge", "person": uid, "kept": true }), 120).await;
                if r["ok"].as_bool() == Some(true) {
                    let _ = sqlx::query("DELETE FROM app_person_removed WHERE app = ? AND user_id = ?").bind(&app).bind(&uid).execute(&state.db).await;
                    runtime::log(&app, format!("deleted the data of a person who left ({})", r["result"]));
                }
            }
            tokio::time::sleep(Duration::from_millis((every as u64 / 24).clamp(500, 3_600_000))).await;
        }
    });
}

// ---------------------------------------------------------------- admins: App storage

fn kinds_json(m: &Value, keep: &Value) -> Vec<Value> {
    m["storage"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|k| {
                    let kind = k["kind"].as_str().unwrap_or("");
                    json!({ "kind": kind, "name": k["name"], "personal": k["personal"], "media": k["media"], "default": k["keep"].as_str().unwrap_or("forever"), "keep": keep[kind] })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// When the app's program runs, for admins: kept running or the idle time now, and the default.
pub fn idle_json(m: &Value, s: &AppSettings) -> Value {
    let k = runtime::keep_of(m, s);
    json!({ "kept": k.kept, "idle_s": k.idle_ms.map(|x| x / 1000), "default_s": runtime::default_idle_ms() / 1000, "always_on": k.always_on, "quiet_now": k.quiet_now })
}

/// Settings → Apps: every app with its server's state, settings and storage kinds.
pub async fn admin_get(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let mut apps = vec![];
    for id in super::installed_ids(&state).await {
        let Some((v, m)) = super::active(&state, &id).await else { continue };
        let keep = keep_times(&state, &id, &m).await;
        let st = settings(&state, &id).await;
        apps.push(json!({
            "id": id, "version": v, "name": m["name"], "permissions": m["permissions"], "surfaces": m["surfaces"],
            "status": runtime::status(&id), "settings": st.clone(),
            "always_on": runtime::always_on(&m), "idle": idle_json(&m, &st),
            "kinds": kinds_json(&m, &keep), "kept": kept_time(&state, &id).await.unwrap_or_else(|| "forever".into()),
            "icon": m["icon"].as_str().map(|_| format!("/api/apps/{id}/icon?v={v}")),
            "people_seats": people_seats_json(&state, &id, &m).await,
        }));
    }
    let rows: Vec<(String, String, i64, i64)> = sqlx::query_as("SELECT id, name, removed_at, delete_after FROM app_removed ORDER BY removed_at DESC").fetch_all(&state.db).await?;
    let removed: Vec<Value> = rows.into_iter().map(|(id, name, at, after)| json!({ "id": id, "name": name, "removed_at": at, "delete_after": after })).collect();
    Ok(Json(json!({ "apps": apps, "removed": removed, "all": all_settings(&state).await, "store": crate::games::store::linked(&state).await.is_some() })))
}

/// A paid app sold by people: seats held and lent here (lent null: unlimited; null for other apps).
async fn people_seats_json(state: &Shared, id: &str, m: &Value) -> Value {
    if crate::games::is_free(m) || !super::counts_people(m) {
        return Value::Null;
    }
    let (holders, lent) = super::person_seats(state, id).await;
    json!({ "held": holders.len(), "lent": if lent >= crate::games::licenses::UNLIMITED_SEATS { Value::Null } else { json!(lent) } })
}

#[derive(Deserialize)]
pub struct AdminPut {
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub web_lookups: Option<bool>,
    #[serde(default)]
    pub lookups_per_hour: Option<u32>,
    #[serde(default)]
    pub upload_mb: Option<u64>,
    #[serde(default)]
    pub requests_per_min: Option<u32>,
    #[serde(default)]
    pub person_keep_days: Option<i64>,
    #[serde(default)]
    pub seat_keep_days: Option<u32>,
    /// "default", "never" (keep running) or a number of seconds
    #[serde(default)]
    pub idle_stop: Option<Value>,
    /// {start, end, utc_offset_min}, or false for none
    #[serde(default)]
    pub quiet_hours: Option<Value>,
}

pub async fn admin_put(State(state): State<Shared>, auth: AuthUser, Json(r): Json<AdminPut>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    if let Some(d) = r.person_keep_days {
        if !(0..=3650).contains(&d) {
            return Err(AppError::bad("Keep it between 0 and 3650 days"));
        }
        let mut a = all_settings(&state).await;
        a.person_keep_days = d;
        sqlx::query("INSERT OR REPLACE INTO app_settings (app, value) VALUES ('*', ?)").bind(serde_json::to_string(&a).unwrap_or_default()).execute(&state.db).await?;
    }
    if let Some(app) = &r.app {
        app_or_404(&state, app).await?;
        let mut s = settings(&state, app).await;
        if let Some(v) = r.web_lookups {
            s.web_lookups = v;
        }
        if let Some(v) = r.lookups_per_hour {
            s.lookups_per_hour = v.clamp(1, 100_000);
        }
        if let Some(v) = r.upload_mb {
            s.upload_mb = v.clamp(1, 64);
        }
        if let Some(v) = r.requests_per_min {
            s.requests_per_min = v.clamp(10, 100_000);
        }
        if let Some(v) = r.seat_keep_days {
            if !(1..=365).contains(&v) {
                return Err(AppError::bad("Keep a seat between 1 and 365 days"));
            }
            s.seat_keep_days = v;
            runtime::log(app, format!("people seats kept {v} days unused, set by {}", auth.id));
        }
        if let Some(v) = &r.idle_stop {
            s.idle_stop_s = match v {
                Value::String(x) if x == "default" => None,
                Value::String(x) if x == "never" => Some(0),
                Value::Number(n) if n.as_i64().map(|n| (1..=7 * 86_400).contains(&n)).unwrap_or(false) => n.as_i64(),
                _ => return Err(AppError::bad("Stop it after 1 second to 7 days with nobody in it, or keep it running")),
            };
            runtime::log(app, format!("idle stop set by {}: {v}", auth.id));
        }
        if let Some(v) = &r.quiet_hours {
            s.quiet_hours = match v {
                Value::Bool(false) | Value::Null => None,
                _ => {
                    let q: QuietHours = serde_json::from_value(v.clone()).map_err(|_| AppError::bad("Quiet hours look like {start: \"23:00\", end: \"07:00\"}"))?;
                    if !q.valid() {
                        return Err(AppError::bad("Quiet hours need a start and an end, like 23:00 and 07:00"));
                    }
                    Some(q)
                }
            };
            runtime::log(app, format!("quiet hours set by {}: {v}", auth.id));
        }
        save_settings(&state, app, &s).await;
    }
    admin_get(State(state), auth).await
}

/// App storage for one app: how much each kind holds (asked of the app), and the keep times.
pub async fn usage(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let (_, m) = app_or_404(&state, &id).await?;
    let r = runtime::ask(&state, &id, json!({ "op": "storage.usage" }), 60).await;
    let keep = keep_times(&state, &id, &m).await;
    Ok(Json(json!({ "ok": r["ok"], "usage": r["result"], "error": r["error"], "kinds": kinds_json(&m, &keep), "kept": kept_time(&state, &id).await.unwrap_or_else(|| "forever".into()), "settings": settings(&state, &id).await })))
}

/// Change keep times: {"<kind>": "6m", "_kept": "2y"}; null goes back to the app's default.
pub async fn set_keep(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<serde_json::Map<String, Value>>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let (_, m) = app_or_404(&state, &id).await?;
    let kinds: Vec<String> = storage_kinds(&m).into_iter().map(|k| k.0).collect();
    for (k, v) in &r {
        if k != "_kept" && !kinds.contains(k) {
            return Err(AppError::bad(format!("This app has no storage kind {k}")));
        }
        match v.as_str() {
            Some(keep) if valid_keep(keep) => {
                sqlx::query("INSERT OR REPLACE INTO app_keep (app, kind, keep) VALUES (?, ?, ?)").bind(&id).bind(k).bind(keep).execute(&state.db).await?;
            }
            None if v.is_null() => {
                sqlx::query("DELETE FROM app_keep WHERE app = ? AND kind = ?").bind(&id).bind(k).execute(&state.db).await?;
            }
            _ => return Err(AppError::bad("Keep times look like 30d, 6m, 2y or forever")),
        }
    }
    runtime::log(&id, format!("keep times changed by {}: {}", auth.id, Value::Object(r.clone())));
    usage(State(state), auth, Path(id)).await
}

#[derive(Deserialize)]
pub struct PurgeReq {
    #[serde(default)]
    pub person: Option<String>,
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub kept: bool,
}

/// Purge by person, place, kind, or everything in an app (Kept items only when asked).
pub async fn purge(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<PurgeReq>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let (_, m) = app_or_404(&state, &id).await?;
    let mut msg = json!({ "op": "storage.purge" });
    let what = if r.all {
        msg["all"] = json!(true);
        "everything".to_string()
    } else if let Some(p) = r.person.filter(|s| !s.is_empty()) {
        msg["person"] = json!(p);
        format!("person {p}")
    } else if let Some(p) = r.place.filter(|s| !s.is_empty()) {
        msg["place"] = json!(p);
        format!("place {p}")
    } else if let Some(k) = r.kind.filter(|s| !s.is_empty()) {
        if !storage_kinds(&m).iter().any(|x| x.0 == k) {
            return Err(AppError::bad(format!("This app has no storage kind {k}")));
        }
        msg["kind"] = json!(k);
        format!("kind {k}")
    } else {
        return Err(AppError::bad("Say what to purge"));
    };
    if r.kept {
        msg["kept"] = json!(true);
    }
    let res = runtime::ask(&state, &id, msg, 120).await;
    tracing::info!("app storage purge: {} purged {what} in {id} (kept: {}) -> {}", auth.id, r.kept, res);
    runtime::log(&id, format!("purge by {}: {what} (kept: {}) -> {}", auth.id, r.kept, res["result"]));
    Ok(Json(json!({ "ok": res["ok"], "result": res["result"], "error": res["error"] })))
}

pub async fn erase_now(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    app_or_404(&state, &id).await?;
    Ok(Json(json!({ "ok": true, "result": erase(&state, &id).await })))
}

// ---------------------------------------------------------------- people: My data in apps

#[derive(Deserialize, Default)]
pub struct ForQ {
    /// a guardian acting for their kid
    #[serde(default, rename = "for")]
    pub for_: Option<String>,
}

/// Who this is about: you, or (guardians) one of your kids.
async fn subject(state: &Shared, auth: &AuthUser, q: &ForQ) -> ApiResult<String> {
    match q.for_.as_deref().filter(|s| !s.is_empty() && *s != auth.id) {
        None => Ok(auth.id.clone()),
        Some(kid) => {
            if crate::kids::is_guardian(state, kid, &auth.id).await {
                Ok(kid.to_string())
            } else {
                Err(AppError::forbidden())
            }
        }
    }
}

/// What each app keeps for this person (or their kid): its storage kinds and keep times.
pub async fn my_data(State(state): State<Shared>, auth: AuthUser, Query(q): Query<ForQ>) -> ApiResult<Json<Value>> {
    let who = subject(&state, &auth, &q).await?;
    let used: Vec<String> = sqlx::query_scalar("SELECT app FROM app_people WHERE user_id = ?").bind(&who).fetch_all(&state.db).await?;
    let mut apps = vec![];
    for id in super::installed_ids(&state).await {
        let Some((v, m)) = super::active(&state, &id).await else { continue };
        let keep = keep_times(&state, &id, &m).await;
        apps.push(json!({
            "id": id, "name": m["name"], "used": used.contains(&id), "kinds": kinds_json(&m, &keep),
            "kept": kept_time(&state, &id).await.unwrap_or_else(|| "forever".into()),
            "icon": m["icon"].as_str().map(|_| format!("/api/apps/{id}/icon?v={v}")),
        }));
    }
    Ok(Json(json!({ "apps": apps, "for": who })))
}

/// Exports waiting to be downloaded: token -> (app, person, file)
static EXPORTS: Lazy<DashMap<String, (String, String, std::path::PathBuf, i64)>> = Lazy::new(Default::default);

/// Export your data from an app: the app writes it under its data folder; you get a link.
pub async fn export(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Query(q): Query<ForQ>) -> ApiResult<Json<Value>> {
    let who = subject(&state, &auth, &q).await?;
    app_or_404(&state, &id).await?;
    let r = runtime::ask(&state, &id, json!({ "op": "storage.export", "person": who }), 120).await;
    if r["ok"].as_bool() != Some(true) {
        return Err(AppError::bad(r["error"]["message"].as_str().unwrap_or("The app couldn't export your data").to_string()));
    }
    let rel = r["result"]["path"].as_str().unwrap_or("");
    let base = super::data_dir(&state, &id);
    let path = super::abs(&base.join(rel));
    if rel.is_empty() || rel.contains("..") || !path.starts_with(base.join("exports")) || !path.exists() {
        return Err(AppError::bad("The app's export wasn't where it should be"));
    }
    let token = random_token(18);
    EXPORTS.retain(|_, e| now_ms() - e.3 < 3_600_000);
    EXPORTS.insert(token.clone(), (id.clone(), auth.id.clone(), path.clone(), now_ms()));
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "export".into());
    let name = if path.is_dir() { format!("{name}.zip") } else { name };
    Ok(Json(json!({ "ok": true, "url": format!("/api/apps/{id}/my-data/export/{token}"), "name": name })))
}

pub async fn export_file(State(_state): State<Shared>, auth: AuthUser, Path((id, token)): Path<(String, String)>) -> Response {
    let Some(e) = EXPORTS.get(&token).map(|e| e.clone()) else { return StatusCode::NOT_FOUND.into_response() };
    if e.0 != id || e.1 != auth.id {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = e.2;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "export".into());
    if path.is_dir() {
        let p = path.clone();
        let zipped = tokio::task::spawn_blocking(move || zip_dir(&p)).await.ok().flatten();
        let Some(z) = zipped else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
        return ([(header::CONTENT_TYPE, "application/zip".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}.zip\""))], z).into_response();
    }
    match tokio::fs::read(&path).await {
        Ok(b) => ([(header::CONTENT_TYPE, super::content_type(&path).to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn zip_dir(dir: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                let rel = p.strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/");
                w.start_file(rel, opts).ok()?;
                w.write_all(&std::fs::read(&p).ok()?).ok()?;
            }
        }
    }
    Some(w.finish().ok()?.into_inner())
}

/// Delete your own data and contributions in an app (everyone else keeps their copies).
pub async fn delete_mine(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Query(q): Query<ForQ>) -> ApiResult<Json<Value>> {
    let who = subject(&state, &auth, &q).await?;
    app_or_404(&state, &id).await?;
    let r = runtime::ask(&state, &id, json!({ "op": "storage.purge", "person": who, "kept": true }), 120).await;
    runtime::log(&id, format!("{} deleted the data of {who}: {}", auth.id, r["result"]));
    Ok(Json(json!({ "ok": r["ok"], "result": r["result"], "error": r["error"] })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours() {
        let q = |a: &str, b: &str, off: i32| QuietHours { start: a.into(), end: b.into(), utc_offset_min: off };
        let at = |h: i64, m: i64| (h * 60 + m) * 60_000 + 20_000 * 86_400_000;
        // across midnight
        let night = q("23:00", "07:00", 0);
        assert!(night.valid());
        assert!(night.inside(at(23, 30)) && night.inside(at(3, 0)) && !night.inside(at(7, 0)) && !night.inside(at(12, 0)));
        // the same day
        let lunch = q("12:00", "13:30", 0);
        assert!(lunch.inside(at(12, 0)) && lunch.inside(at(13, 29)) && !lunch.inside(at(13, 30)) && !lunch.inside(at(11, 59)));
        // the admin's time zone: 23:00 in UTC-5 is 04:00 UTC
        let est = q("23:00", "07:00", -300);
        assert!(est.inside(at(4, 30)) && !est.inside(at(23, 30)));
        assert!(!q("25:00", "07:00", 0).valid() && !q("07:00", "07:00", 0).valid() && !q("x", "07:00", 0).valid());
    }
}
