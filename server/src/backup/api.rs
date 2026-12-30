//! The Backups page, and restoring or moving on a new install's setup page.
use super::*;
use crate::error::{ApiResult, AppError};
use crate::state::AuthUser;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, State as Ax};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get as GET, post, put as PUT};
use axum::{Json, Router};
use std::collections::HashMap;
use std::sync::Mutex;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/admin/backups", GET(page).put(schedule))
        .route("/api/admin/backups/run", post(run_now))
        .route("/api/admin/backups/password", post(password))
        .route("/api/admin/backups/places", post(add_place))
        .route("/api/admin/backups/places/{id}", delete(remove_place).put(switch_place))
        .route("/api/admin/backups/download", post(ticket))
        .route("/api/admin/backups/restore", post(restore_here))
        .route("/api/admin/backups/restore-file", PUT(restore_file).layer(DefaultBodyLimit::disable()))
        .route("/api/admin/backups/move", GET(move_status).post(move_start).delete(move_stop))
        .route("/api/backups/file/{ticket}", GET(download))
        .route("/api/move/hello", GET(transfer::hello))
        .route("/api/move/{op}", post(transfer::op).layer(DefaultBodyLimit::max(256 << 20)))
        .route("/api/setup/claim", post(setup_claim))
        .route("/api/setup/restore", GET(setup_status))
        .route("/api/setup/restore/look", post(setup_look))
        .route("/api/setup/restore/place", post(setup_place))
        .route("/api/setup/restore/file", PUT(setup_file).layer(DefaultBodyLimit::disable()))
        .route("/api/setup/restore/move", post(setup_move))
}

fn say(e: engine::Fail) -> AppError {
    if !e.raw.is_empty() {
        tracing::warn!("backup: {} ({})", e.say, e.raw);
    }
    AppError::bad(e.say)
}

/// Things that hand over or replace the whole instance ask for the account password again.
async fn prove(s: &Shared, a: &AuthUser, pw: &str) -> ApiResult<()> {
    let name: String = sqlx::query_scalar("SELECT username FROM users WHERE id = ?").bind(&a.id).fetch_one(&s.db).await?;
    if s.login_guard.blocked("backups", &name).is_some() {
        return Err(AppError(axum::http::StatusCode::TOO_MANY_REQUESTS, "Too many wrong passwords. Try again in a few minutes.".into()));
    }
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?").bind(&a.id).fetch_one(&s.db).await?;
    if !crate::api::auth::verify_password(pw.to_string(), hash).await {
        s.login_guard.fail("backups", &name);
        return Err(AppError::forbidden_msg("That isn't your account password."));
    }
    s.login_guard.success("backups", &name);
    Ok(())
}

/// Where a place is, in a line people recognise.
fn whereabouts(p: &Place) -> String {
    match p.kind.as_str() {
        "smb" => format!("\\\\{}\\{}", p.host, p.path.replace('/', "\\")),
        "sftp" => format!("{}@{}{}:{}", p.user, p.host, if p.port == 0 || p.port == 22 { String::new() } else { format!(":{}", p.port) }, p.path),
        "s3" => p.path.clone(),
        _ => p.path.clone(),
    }
}

async fn page(Ax(s): Ax<Shared>, a: AuthUser) -> ApiResult<Json<Value>> {
    duty::need(&s, &a, "see").await?;
    let (c, v) = (config(&s).await, state(&s).await);
    let change = duty::may(&s, &a, "change").await;
    let places: Vec<Value> = c
        .places
        .iter()
        .map(|p| {
            let x = v.places.get(&p.id).cloned().unwrap_or_default();
            let mut j = json!({ "id": p.id, "kind": p.kind, "name": p.name, "on": p.on, "where": whereabouts(p), "ok_at": x.ok_at, "tried_at": x.tried_at, "error": x.error, "away": x.away, "stored": x.stored });
            if p.kind == "local" {
                let d = if p.path.is_empty() { s.cfg.data_dir.clone() } else { p.path.clone().into() };
                j["free"] = json!(free_space(&d));
            }
            if change {
                // to fill in the form again; never the password or key
                j["edit"] = json!({ "host": p.host, "port": p.port, "user": p.user, "path": p.path, "endpoint": p.endpoint, "region": p.region, "has_key": !p.key.is_empty() });
            }
            j
        })
        .collect();
    let mut all: HashMap<String, (Snap, Vec<String>)> = HashMap::new();
    for p in &c.places {
        for x in v.places.get(&p.id).map(|x| x.snaps.as_slice()).unwrap_or_default() {
            all.entry(x.id.clone()).or_insert_with(|| (x.clone(), vec![])).1.push(p.name.clone());
        }
    }
    let mut all: Vec<(Snap, Vec<String>)> = all.into_values().collect();
    all.sort_by_key(|x| -x.0.at);
    let backups: Vec<Value> = all.iter().map(|(x, n)| json!({ "id": x.id, "at": x.at, "version": x.version, "bytes": x.bytes, "before": x.before, "places": n })).collect();
    Ok(Json(json!({
        "can": { "run": duty::may(&s, &a, "run").await, "download": duty::may(&s, &a, "download").await, "change": change, "master": a.is_master },
        "on": c.on, "every": c.every, "weekday": c.weekday, "at": c.at, "tz": c.tz, "daily": c.daily, "weekly": c.weekly,
        "tools": engine::installed(), "password_saved": c.password_saved, "places": places, "backups": backups, "now": now(), "note": v.note,
        "version": crate::config::server_version(),
    })))
}

#[derive(Deserialize)]
struct Schedule {
    on: Option<bool>,
    every: Option<String>,
    weekday: Option<u8>,
    at: Option<u16>,
    tz: Option<String>,
    daily: Option<u8>,
    weekly: Option<u8>,
    /// the page has shown the last restore's result
    clear_note: Option<bool>,
}

async fn schedule(Ax(s): Ax<Shared>, a: AuthUser, Json(q): Json<Schedule>) -> ApiResult<Json<Value>> {
    duty::need(&s, &a, "change").await?;
    if q.clear_note == Some(true) {
        change_state(&s, |v| v.note.clear()).await;
        return page(Ax(s), a).await;
    }
    if q.every.as_deref().is_some_and(|e| e != "day" && e != "week")
        || q.weekday.is_some_and(|d| d > 6)
        || q.at.is_some_and(|x| x >= 24 * 60)
        || q.daily.is_some_and(|x| !(1..=60).contains(&x))
        || q.weekly.is_some_and(|x| x > 104)
        || q.tz.as_deref().is_some_and(|t| t.parse::<chrono_tz::Tz>().is_err())
    {
        return Err(AppError::bad("That isn't a schedule Llamble knows."));
    }
    let was = config_ready(&s).await?;
    // backups keep what people delete, so starting them is the Master Admin's call
    if q.on == Some(true) && !was.on {
        duty::master(&a)?;
        if !was.password_saved {
            return Err(AppError::conflict("Save the backup password first."));
        }
    }
    let c = change_config(&s, |c| {
        if let Some(x) = q.on { c.on = x }
        if let Some(x) = q.every { c.every = x }
        if let Some(x) = q.weekday { c.weekday = x }
        if let Some(x) = q.at { c.at = x }
        if let Some(x) = q.tz { c.tz = x }
        if let Some(x) = q.daily { c.daily = x }
        if let Some(x) = q.weekly { c.weekly = x }
    })
    .await?;
    // a new time counts from now, not from a time that has passed
    change_state(&s, |v| v.slot = last_slot(&c, now_ms())).await;
    let what = if was.on != c.on { if c.on { "Turned on backups by themselves" } else { "Turned off backups by themselves" } } else { "Changed the backup schedule" };
    duty::log(&s, &a.id, what, "").await;
    page(Ax(s), a).await
}

const BUSY_MSG: &str = "A backup is already running. Try again when it's done.";

async fn run_now(Ax(s): Ax<Shared>, a: AuthUser) -> ApiResult<Json<Value>> {
    duty::need(&s, &a, "run").await?;
    if !config_ready(&s).await?.password_saved {
        return Err(AppError::conflict("The Master Admin has to save the backup password first."));
    }
    let g = BUSY.try_lock().map_err(|_| AppError::conflict(BUSY_MSG))?;
    step("backup", "Starting", 0, 0);
    tokio::spawn(async move {
        let _g = g;
        let note = match run(&s, &[], false).await {
            Ok(o) if o.bad.is_empty() => String::new(),
            Ok(o) => format!("Failed in {}", o.bad.join(", ")),
            Err(e) => {
                tracing::warn!("backup didn't start: {e:#}");
                "It didn't start".into()
            }
        };
        duty::log(&s, &a.id, "Backed up now", &note).await;
    });
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct PasswordReq {
    #[serde(default)]
    password: String,
    #[serde(default)]
    saved: bool,
}

/// Show the backup password. The first time it's simply shown, after that it takes the account password.
async fn password(Ax(s): Ax<Shared>, a: AuthUser, Json(q): Json<PasswordReq>) -> ApiResult<Json<Value>> {
    duty::master(&a)?;
    let c = config_ready(&s).await?;
    if q.saved {
        change_config(&s, |c| c.password_saved = true).await?;
        return Ok(Json(json!({ "ok": true })));
    }
    if c.password_saved {
        prove(&s, &a, &q.password).await?;
        duty::log(&s, &a.id, "Looked at the backup password", "").await;
    }
    Ok(Json(json!({ "password": c.password })))
}

// ---------------------------------------------------------------- places

/// A place as people fill it in.
#[derive(Deserialize, Default)]
#[serde(default)]
struct PlaceIn {
    id: String,
    kind: String,
    name: String,
    /// smb: \\PC\Share\folder. Others: the server's name or address.
    host: String,
    port: u16,
    user: String,
    secret: String,
    key: String,
    /// sftp: folder. local: a folder on this machine. s3: folder in the bucket.
    path: String,
    bucket: String,
    endpoint: String,
    region: String,
}

impl PlaceIn {
    /// `old` is the place being edited: an empty password means the same one as before.
    async fn place(self, old: Option<&Place>) -> ApiResult<Place> {
        let bad = |m: &str| Err(AppError::bad(m));
        let all = [&self.name, &self.host, &self.user, &self.secret, &self.path, &self.bucket, &self.endpoint, &self.region];
        if all.iter().any(|x| !engine::clean(x) || x.len() > 1000) || self.key.len() > 20_000 {
            return bad("Something in there can't be used. Check for stray characters.");
        }
        let t = |x: &str| x.trim().to_string();
        let mut p = Place { id: if self.id.is_empty() { crate::error::new_id() } else { self.id.clone() }, kind: self.kind.clone(), user: t(&self.user), port: self.port, ..Default::default() };
        let secret = if self.secret.is_empty() { String::new() } else if self.kind == "s3" { t(&self.secret) } else { engine::obscure(&self.secret).await.map_err(say)? };
        let folder = |d: &str| {
            let f = self.path.trim().replace('\\', "/");
            let f = f.trim_end_matches('/');
            if f.is_empty() { d.to_string() } else { f.to_string() }
        };
        let nice;
        match self.kind.as_str() {
            "local" => {
                p.path = t(&self.path);
                if !Path::new(&p.path).is_absolute() {
                    return bad("Type the whole path of the folder.");
                }
                nice = "A folder on this machine".to_string();
            }
            "smb" => {
                let whole = self.host.trim().trim_start_matches("smb:").replace('\\', "/");
                let mut parts = whole.split('/').filter(|x| !x.is_empty());
                p.host = parts.next().unwrap_or("").to_string();
                p.path = parts.collect::<Vec<_>>().join("/");
                if p.host.is_empty() || p.path.is_empty() {
                    return bad("Type the shared folder like this: \\\\PC-NAME\\Folder");
                }
                nice = p.host.clone();
            }
            "sftp" => {
                p.host = t(&self.host);
                if p.host.is_empty() || p.host.contains(['/', ' ']) || p.user.is_empty() {
                    return bad("Type the server's address and the username to sign in with.");
                }
                p.path = folder("llamble-backups");
                p.key = t(&self.key);
                nice = p.host.clone();
            }
            "s3" => {
                let b = t(&self.bucket);
                if b.is_empty() || b.contains('/') || p.user.is_empty() {
                    return bad("Type the bucket's name and the access key.");
                }
                p.endpoint = t(&self.endpoint).trim_end_matches('/').to_string();
                p.region = t(&self.region);
                p.path = format!("{b}/{}", folder("llamble").trim_start_matches('/'));
                nice = b;
            }
            _ => return bad("That isn't a kind of place Llamble knows."),
        }
        p.name = Some(t(&self.name)).filter(|n| !n.is_empty()).unwrap_or(nice).chars().take(40).collect();
        p.secret = secret;
        if let Some(o) = old.filter(|o| o.kind == p.kind) {
            // the saved password only goes to the server it was given for
            let same = o.host == p.host && o.port == p.port && o.endpoint == p.endpoint;
            if p.secret.is_empty() && p.key.is_empty() && p.kind != "local" {
                if !same {
                    return bad("Type the password again, because the address changed.");
                }
                (p.secret, p.key) = (o.secret.clone(), o.key.clone());
            }
            if same {
                p.host_keys = o.host_keys.clone();
            }
            p.on = o.on;
        }
        Ok(p)
    }
}

/// Try a place and save it. Nothing is added that a test file couldn't be written to.
async fn add_place(Ax(s): Ax<Shared>, a: AuthUser, Json(q): Json<PlaceIn>) -> ApiResult<Json<Value>> {
    duty::need(&s, &a, "change").await?;
    let c = config_ready(&s).await?;
    if q.kind == "local" {
        // writing anywhere on this machine is more than a duty
        duty::master(&a)?;
    }
    let old = c.places.iter().find(|p| p.id == q.id).cloned();
    if !q.id.is_empty() && old.is_none() || q.id == "here" {
        return Err(AppError::not_found());
    }
    if old.is_none() && c.places.len() >= 10 {
        return Err(AppError::bad("Ten places is the most there can be."));
    }
    let mut p = q.place(old.as_ref()).await?;
    let free = engine::test(&s.cfg.data_dir, &mut p, true).await.map_err(say)?;
    // backups already there: ours are picked up, another instance's stay untouched
    let snaps = match engine::snapshots(&s.cfg.data_dir, &c.password, &p).await {
        Ok(x) => x,
        Err(e) if e.say.contains("different backup password") => return Err(say(e)),
        Err(_) => vec![],
    };
    let (name, id) = (p.name.clone(), p.id.clone());
    change_config(&s, |c| match c.places.iter_mut().find(|x| x.id == p.id) {
        Some(x) => *x = p,
        None => c.places.push(p),
    })
    .await?;
    change_state(&s, |v| {
        let x = v.places.entry(id.clone()).or_default();
        (x.error, x.away, x.told, x.snaps) = (String::new(), false, false, snaps);
        x.ok_at = x.snaps.first().map(|s| s.at).unwrap_or(0);
    })
    .await;
    duty::log(&s, &a.id, &format!("{} the backup place {name}", if old.is_some() { "Changed" } else { "Added" }), "").await;
    Ok(Json(json!({ "ok": true, "id": id, "free": free })))
}

async fn switch_place(Ax(s): Ax<Shared>, a: AuthUser, UrlPath(id): UrlPath<String>, Json(q): Json<Value>) -> ApiResult<Json<Value>> {
    duty::need(&s, &a, "change").await?;
    let on = q["on"].as_bool().ok_or_else(|| AppError::bad("on or off?"))?;
    let c = change_config(&s, |c| {
        if let Some(p) = c.places.iter_mut().find(|p| p.id == id) {
            p.on = on;
        }
    })
    .await?;
    let name = c.places.iter().find(|p| p.id == id).map(|p| p.name.clone()).ok_or_else(AppError::not_found)?;
    duty::log(&s, &a.id, &format!("Turned {} the backup place {name}", if on { "on" } else { "off" }), "").await;
    Ok(Json(json!({ "ok": true })))
}

/// Stop using a place. The backups in it stay there.
async fn remove_place(Ax(s): Ax<Shared>, a: AuthUser, UrlPath(id): UrlPath<String>) -> ApiResult<Json<Value>> {
    duty::need(&s, &a, "change").await?;
    let c = config(&s).await;
    let p = c.places.iter().find(|p| p.id == id && id != "here").ok_or_else(AppError::not_found)?;
    change_config(&s, |c| c.places.retain(|p| p.id != id)).await?;
    change_state(&s, |v| {
        v.places.remove(&id);
    })
    .await;
    duty::log(&s, &a.id, &format!("Removed the backup place {}", p.name), "").await;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- download

struct Ticket {
    uid: String,
    session: String,
    place: Place,
    snap: Snap,
    made: i64,
}

static TICKETS: Mutex<Option<HashMap<String, Ticket>>> = Mutex::new(None);

/// Which place to fetch a backup from: this machine first, then one that worked last time.
async fn find(s: &Shared, id: &str) -> ApiResult<(Config, Vec<(Place, Snap)>)> {
    let (c, v) = (config(s).await, state(s).await);
    let mut at: Vec<(Place, Snap)> = c.places.iter().filter_map(|p| Some((p.clone(), v.places.get(&p.id)?.snaps.iter().find(|x| x.id == id)?.clone()))).collect();
    at.sort_by_key(|(p, _)| (p.kind != "local", v.places.get(&p.id).is_some_and(|x| !x.error.is_empty())));
    if at.is_empty() {
        return Err(AppError::bad("That backup isn't there any more."));
    }
    Ok((c, at))
}

#[derive(Deserialize)]
struct Pick {
    /// a backup, or "" for the newest
    #[serde(default)]
    id: String,
    #[serde(default)]
    password: String,
}

/// The link works for ten minutes, and only while the person who asked is still signed in.
async fn ticket(Ax(s): Ax<Shared>, a: AuthUser, Json(q): Json<Pick>) -> ApiResult<Json<Value>> {
    duty::need(&s, &a, "download").await?;
    let id = if q.id.is_empty() {
        let v = state(&s).await;
        v.places.values().flat_map(|p| &p.snaps).max_by_key(|x| x.at).map(|x| x.id.clone()).ok_or_else(|| AppError::bad("There's no backup yet."))?
    } else {
        q.id
    };
    let (_, at) = find(&s, &id).await?;
    let (place, snap) = at.into_iter().next().unwrap();
    let t = crate::error::random_token(24);
    let bytes = snap.bytes;
    let mut g = TICKETS.lock().unwrap();
    let m = g.get_or_insert_default();
    m.retain(|_, x| now_ms() - x.made < 600_000);
    m.insert(t.clone(), Ticket { uid: a.id, session: a.token_hash, place, snap, made: now_ms() });
    Ok(Json(json!({ "url": format!("/api/backups/file/{t}"), "bytes": bytes })))
}

async fn download(Ax(s): Ax<Shared>, UrlPath(t): UrlPath<String>) -> ApiResult<Response> {
    let gone = || AppError(axum::http::StatusCode::GONE, "This link has run out. Press Download again.".into());
    let (uid, session, place, snap) = {
        let g = TICKETS.lock().unwrap();
        let x = g.as_ref().and_then(|m| m.get(&t)).filter(|x| now_ms() - x.made < 600_000).ok_or_else(gone)?;
        (x.uid.clone(), x.session.clone(), x.place.clone(), x.snap.clone())
    };
    let row: Option<bool> = sqlx::query_scalar("SELECT u.instance_role = 'master' FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ? AND u.id = ?").bind(&session).bind(&uid).fetch_optional(&s.db).await?;
    let a = AuthUser { id: uid.clone(), is_admin: false, is_master: row.ok_or_else(gone)?, is_kid: false, token_hash: session };
    duty::need(&s, &a, "download").await?;
    let c = config(&s).await;
    let day = c.tz.parse::<chrono_tz::Tz>().ok().and_then(|z| chrono::DateTime::from_timestamp_millis(snap.at).map(|d| d.with_timezone(&z).format("%Y-%m-%d").to_string())).unwrap_or_default();
    let (data, pw) = (std::path::absolute(&s.cfg.data_dir)?, c.password.clone());
    let (tell, done) = tokio::sync::oneshot::channel::<bool>();
    let (s2, bytes) = (s.clone(), snap.bytes);
    tokio::spawn(async move {
        if done.await == Ok(true) {
            duty::log(&s2, &uid, "Downloaded a backup", &if bytes >= 100_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { format!("{:.1} MB", bytes as f64 / 1e6) }).await;
            duty::finished(&s2, &uid).await;
        }
    });
    let rt = tokio::runtime::Handle::current();
    let body = pack::body(
        move |w| {
            // starting a program needs the runtime, also from this thread
            let _in = rt.enter();
            let mut l = pack::lock(w, &pw, pack::Lock::Password)?;
            engine::dump(&data, &pw, &place, &snap.snap, &mut l)?;
            l.finish()?;
            Ok(())
        },
        move |ok| {
            let _ = tell.send(ok);
        },
    );
    Ok(([(header::CONTENT_TYPE, "application/octet-stream".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"Llamble backup {day}.llamble-backup\"")), (header::CACHE_CONTROL, "no-store".into())], body).into_response())
}

// ---------------------------------------------------------------- restore on a running instance

async fn restore_here(Ax(s): Ax<Shared>, a: AuthUser, Json(q): Json<Pick>) -> ApiResult<Json<Value>> {
    duty::master(&a)?;
    prove(&s, &a, &q.password).await?;
    let (c, at) = find(&s, &q.id).await?;
    let g = BUSY.try_lock().map_err(|_| AppError::conflict(BUSY_MSG))?;
    step("restore", "Starting", 0, 0);
    let when = at[0].1.at;
    tokio::spawn(async move {
        let _g = g;
        let _clear = Clear;
        let r = async {
            safety(&s).await?;
            let data = std::path::absolute(&s.cfg.data_dir)?;
            let mut last = anyhow::anyhow!("no place");
            for (p, x) in &at {
                let dir = restore::fresh_incoming(&data)?;
                step("restore", "Fetching the backup", 0, 0);
                match engine::take(&data, &c.password, p, &x.snap, &dir, |d, t| step("restore", "Fetching the backup", d, t)).await {
                    Ok(()) => return swap_in(&s, &a, &dir, when).await,
                    Err(e) => {
                        tracing::warn!("restore from {}: {} ({})", p.name, e.say, e.raw);
                        last = anyhow::anyhow!("{}: {}", p.name, e.say);
                    }
                }
            }
            Err(last)
        }
        .await;
        failed(&s, r).await;
    });
    Ok(Json(json!({ "ok": true })))
}

/// The way back: a backup of how things are now, before anything is replaced.
async fn safety(s: &Shared) -> anyhow::Result<()> {
    let o = run(s, &[], true).await?;
    if o.good.is_empty() {
        anyhow::bail!("Nothing was changed, because a backup of how things are now couldn't be made first.");
    }
    Ok(())
}

async fn swap_in(s: &Shared, a: &AuthUser, dir: &Path, when: i64) -> anyhow::Result<()> {
    step("restore", "Checking it", 0, 0);
    duty::log(s, &a.id, "Restored a backup", "").await;
    change_state(s, |v| v.note = format!("restored:{when}")).await;
    let r = restore::check(dir, restore::SignIns::Current(std::path::absolute(s.cfg.data_dir.join("llamble.db"))?)).await.and_then(|_| restore::commit(&s.cfg.data_dir));
    if r.is_ok() {
        step("restore", "Starting again", 0, 0);
        restore::restart();
        // keep saying so until we're gone
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
    r
}

async fn failed(s: &Shared, r: anyhow::Result<()>) {
    if let Err(e) = r {
        tracing::warn!("restore failed: {e:#}");
        let _ = tokio::fs::remove_dir_all(s.cfg.data_dir.join(restore::INCOMING)).await;
        change_state(s, |v| v.note = format!("failed:{e}")).await;
    }
}

fn secret_header(h: &HeaderMap, name: &str) -> String {
    let v = h.get(name).and_then(|v| v.to_str().ok()).unwrap_or("");
    percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned()
}

/// Read a downloaded backup as it's sent, into the folder.
async fn take_file(dir: PathBuf, password: String, body: Body, mut progress: impl FnMut(u64) + Send + 'static) -> anyhow::Result<()> {
    let src = pack::reader(body.into_data_stream());
    tokio::task::spawn_blocking(move || {
        let src = pack::unlock(std::io::BufReader::with_capacity(1 << 20, src), &password)?;
        pack::unpack(src, &dir, &[], |n| progress(n)).map(|_| ())
    })
    .await?
}

async fn restore_file(Ax(s): Ax<Shared>, a: AuthUser, h: HeaderMap, body: Body) -> ApiResult<Json<Value>> {
    duty::master(&a)?;
    prove(&s, &a, &secret_header(&h, "x-account-password")).await?;
    let g = BUSY.try_lock().map_err(|_| AppError::conflict(BUSY_MSG))?;
    step("restore", "Reading the file", 0, 0);
    let dir = match restore::fresh_incoming(&s.cfg.data_dir) {
        Ok(d) => d,
        Err(e) => {
            set_now(None);
            return Err(e.into());
        }
    };
    let r = take_file(dir.clone(), tidy_password(&secret_header(&h, "x-backup-password")), body, |n| step("restore", "Reading the file", n, 0)).await;
    if let Err(e) = r {
        set_now(None);
        let _ = std::fs::remove_dir_all(dir);
        return Err(AppError::bad(e.to_string()));
    }
    let when = std::fs::read(dir.join(SNAP).join("backup.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["at"].as_i64()).unwrap_or(0);
    tokio::spawn(async move {
        let _g = g;
        let _clear = Clear;
        let r = match safety(&s).await {
            Ok(()) => swap_in(&s, &a, &dir, when).await,
            Err(e) => Err(e),
        };
        failed(&s, r).await;
    });
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- move away

async fn move_start(Ax(s): Ax<Shared>, a: AuthUser, h: HeaderMap, Json(q): Json<Pick>) -> ApiResult<Json<Value>> {
    duty::master(&a)?;
    prove(&s, &a, &q.password).await?;
    if BUSY.try_lock().is_err() {
        return Err(AppError::conflict(BUSY_MSG));
    }
    if transfer::active() {
        return Err(AppError::conflict("This instance is being moved right now."));
    }
    let mut v = transfer::open(&s, &a.id);
    duty::log(&s, &a.id, "Made a code to move this instance", "").await;
    v["address"] = json!(h.get("host").and_then(|h| h.to_str().ok()).unwrap_or(""));
    Ok(Json(v))
}

async fn move_status(a: AuthUser) -> ApiResult<Json<Value>> {
    duty::master(&a)?;
    Ok(Json(transfer::status()))
}

async fn move_stop(a: AuthUser) -> ApiResult<Json<Value>> {
    duty::master(&a)?;
    transfer::cancel();
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- a new install

/// Only an install with no accounts, while setup is open (or was when this began).
async fn setup_open(s: &Shared) -> ApiResult<()> {
    if !crate::api::setup_required(s).await {
        return Err(AppError::conflict("This instance is already set up."));
    }
    if crate::api::setup_left_s() == 0 && !transfer::setting_up() {
        return Err(AppError::forbidden_msg("Setup closed for safety. Restart this Llamble, then try again."));
    }
    Ok(())
}

fn claim_of(h: &HeaderMap) -> &str {
    h.get("x-setup-claim").and_then(|v| v.to_str().ok()).unwrap_or("")
}

async fn mine(s: &Shared, h: &HeaderMap) -> ApiResult<()> {
    setup_open(s).await?;
    transfer::owns(claim_of(h))
}

async fn setup_claim(Ax(s): Ax<Shared>, h: HeaderMap) -> ApiResult<Json<Value>> {
    setup_open(&s).await?;
    Ok(Json(json!({ "claim": transfer::claim(claim_of(&h))? })))
}

async fn setup_status(h: HeaderMap) -> ApiResult<Json<Value>> {
    transfer::owns(claim_of(&h))?;
    Ok(Json(transfer::target_status()))
}

#[derive(Deserialize)]
struct FromPlace {
    place: PlaceIn,
    #[serde(default)]
    password: String,
    #[serde(default)]
    snap: String,
}

/// Which backups are in a place?
async fn setup_look(Ax(s): Ax<Shared>, h: HeaderMap, Json(q): Json<FromPlace>) -> ApiResult<Json<Value>> {
    mine(&s, &h).await?;
    let mut p = q.place.place(None).await?;
    engine::test(&s.cfg.data_dir, &mut p, false).await.map_err(say)?;
    let snaps = engine::snapshots(&s.cfg.data_dir, &tidy_password(&q.password), &p).await.map_err(|e| {
        if e.say.contains("different backup password") {
            return AppError::bad(pack::WRONG_PASSWORD);
        }
        say(e)
    })?;
    Ok(Json(json!({ "backups": snaps, "version": crate::config::server_version() })))
}

/// Shared by both ways of restoring on a new install.
async fn setup_finish(s: &Shared, dir: &Path) -> anyhow::Result<()> {
    transfer::progress("check", 0, 1);
    let about = restore::check(dir, restore::SignIns::Drop).await?;
    transfer::set_done(&about, dir).await?;
    restore::commit(&s.cfg.data_dir)
}

async fn setup_place(Ax(s): Ax<Shared>, h: HeaderMap, Json(q): Json<FromPlace>) -> ApiResult<Json<Value>> {
    mine(&s, &h).await?;
    let mut p = q.place.place(None).await?;
    engine::test(&s.cfg.data_dir, &mut p, false).await.map_err(say)?;
    let s2 = s.clone();
    transfer::work(&s, "copy", async move {
        let data = std::path::absolute(&s2.cfg.data_dir)?;
        let dir = restore::fresh_incoming(&data)?;
        engine::take(&data, &tidy_password(&q.password), &p, &q.snap, &dir, |d, t| transfer::progress("copy", d, t)).await.map_err(|e| {
            tracing::warn!("restore: {}", e.raw);
            anyhow::anyhow!(e.say)
        })?;
        setup_finish(&s2, &dir).await
    })?;
    Ok(Json(json!({ "ok": true })))
}

async fn setup_file(Ax(s): Ax<Shared>, h: HeaderMap, body: Body) -> ApiResult<Json<Value>> {
    mine(&s, &h).await?;
    let pw = tidy_password(&secret_header(&h, "x-backup-password"));
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let s2 = s.clone();
    transfer::work(&s, "copy", async move {
        // answered once the whole file has been read, whatever came of it
        let _tx = tx;
        let dir = restore::fresh_incoming(&s2.cfg.data_dir)?;
        take_file(dir.clone(), pw, body, |n| transfer::progress("copy", n, 0)).await?;
        setup_finish(&s2, &dir).await
    })?;
    let _ = rx.await;
    let v = transfer::target_status();
    match v["error"].as_str().filter(|e| !e.is_empty()) {
        Some(e) => Err(AppError::bad(e)),
        None => Ok(Json(json!({ "ok": true }))),
    }
}

#[derive(Deserialize)]
struct MoveIn {
    address: String,
    code: String,
    /// this install's own address, as the browser sees it
    #[serde(default)]
    here: String,
}

async fn setup_move(Ax(s): Ax<Shared>, h: HeaderMap, Json(q): Json<MoveIn>) -> ApiResult<Json<Value>> {
    mine(&s, &h).await?;
    if transfer::tidy_code(&q.code).len() != 16 {
        return Err(AppError::bad("The move code has 16 letters and numbers."));
    }
    transfer::work(&s, "find", transfer::bring(s.clone(), q.address, q.code, q.here))?;
    Ok(Json(json!({ "ok": true })))
}
