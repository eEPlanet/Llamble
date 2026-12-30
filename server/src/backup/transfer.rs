//! Moving an instance: the new, empty one asks the old one for everything, with a code that
//! the Master Admin reads off the old one.
//!
//! The code (80 random bits, half an hour, one use) is never sent. Each request proves it with
//! an HMAC over a one-time number from the old side, and everything sent is locked with it, so
//! a move is safe over plain HTTP at home. The old one carries on for everyone while files are
//! copied, pauses only for the last changes, and closes only once the new one has checked that
//! it has everything. If the new one goes quiet, the old one simply opens again.
use super::*;
use crate::error::{ApiResult, AppError};
use anyhow::{anyhow, bail, Context, Result};
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, State as Ax};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hmac::Mac;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

pub const MOVED: &str = "moved.json";
const LIVES_MS: i64 = 30 * 60_000;
const TRIES: u32 = 10;

fn quiet_ms() -> i64 {
    std::env::var("LLAMBLE_MOVE_QUIET_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(5 * 60_000)
}

// ---------------------------------------------------------------- the old side

struct Source {
    code: String,
    by: String,
    ends: i64,
    bad: u32,
    nonces: Vec<String>,
    seen: i64,
    /// waiting | copying | pause
    stage: &'static str,
    /// when the first copy began: anything changed after that is sent again at the end
    began: u64,
    sent: u64,
    total: u64,
}

static SRC: Mutex<Option<Source>> = Mutex::new(None);
static PAUSED: AtomicBool = AtomicBool::new(false);

pub fn paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

/// A new instance is copying right now.
pub fn active() -> bool {
    SRC.lock().unwrap().as_ref().is_some_and(|s| s.stage != "waiting")
}

/// Sixteen letters and numbers with no look-alikes: 80 bits.
fn new_code() -> String {
    use rand::Rng;
    const A: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut r = rand::rngs::OsRng;
    (0..16).map(|_| A[r.gen_range(0..32)] as char).collect()
}

pub fn tidy_code(c: &str) -> String {
    c.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase()
}

fn proof(code: &str, op: &str, nonce: &str, body: &[u8]) -> hmac::Hmac<sha2::Sha256> {
    let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(code.as_bytes()).unwrap();
    m.update(format!("llamble-move/1\n{op}\n{nonce}\n").as_bytes());
    m.update(body);
    m
}

pub fn open(s: &Shared, by: &str) -> Value {
    let code = new_code();
    *SRC.lock().unwrap() = Some(Source { code, by: by.into(), ends: now_ms() + LIVES_MS, bad: 0, nonces: vec![], seen: now_ms(), stage: "waiting", began: 0, sent: 0, total: 0 });
    watch(s.clone());
    status()
}

pub fn status() -> Value {
    let g = SRC.lock().unwrap();
    let Some(x) = g.as_ref() else { return json!({ "on": false }) };
    let c = &x.code;
    json!({ "on": true, "code": format!("{}-{}-{}-{}", &c[..4], &c[4..8], &c[8..12], &c[12..]), "stage": x.stage, "left_s": ((x.ends - now_ms()) / 1000).max(0), "sent": x.sent, "total": x.total })
}

/// Stop a move. Once paused, starting again is the way back to normal.
pub fn cancel() {
    *SRC.lock().unwrap() = None;
    if paused() {
        restore::restart();
    }
}

/// Ends a code nobody used, and opens this instance again if the new one went quiet.
fn watch(s: Shared) {
    static ON: AtomicBool = AtomicBool::new(false);
    if ON.swap(true, Ordering::Relaxed) {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis((quiet_ms() / 10).min(5000) as u64)).await;
            let end = {
                let g = SRC.lock().unwrap();
                let Some(x) = g.as_ref() else {
                    ON.store(false, Ordering::Relaxed);
                    return;
                };
                if x.stage == "waiting" { now_ms() > x.ends } else { now_ms() - x.seen > quiet_ms() }
            };
            if end {
                if paused() {
                    tracing::warn!("move: the new instance went quiet, so this one opens again");
                    duty::log_itself(&s, "A move didn't finish, so this instance opened again", "").await;
                }
                cancel();
            }
        }
    });
}

fn no(c: StatusCode, m: &str) -> AppError {
    AppError(c, m.into())
}

/// Check a request from the new side. Returns the code to lock the answer with.
fn verify(op: &str, h: &HeaderMap, body: &[u8]) -> ApiResult<String> {
    let mut g = SRC.lock().unwrap();
    let gone = || no(StatusCode::GONE, "That instance isn't waiting to be moved. Make a new move code there.");
    let x = g.as_mut().filter(|x| x.stage != "waiting" || now_ms() <= x.ends).ok_or_else(gone)?;
    let v = h.get("x-llamble-move").and_then(|v| v.to_str().ok()).unwrap_or("");
    let (nonce, mac) = v.split_once('.').unwrap_or(("", ""));
    let known = x.nonces.iter().position(|n| n == nonce);
    let good = known.is_some() && hex::decode(mac).is_ok_and(|m| proof(&x.code, op, nonce, body).verify_slice(&m).is_ok());
    if let Some(i) = known {
        x.nonces.remove(i);
    }
    if !good {
        x.bad += known.is_some() as u32;
        // only while waiting: someone guessing can't break a move that's under way
        if x.bad >= TRIES && x.stage == "waiting" {
            tracing::warn!("move: too many wrong codes, this one is cancelled");
            *g = None;
        }
        return Err(no(StatusCode::FORBIDDEN, "That move code isn't right."));
    }
    x.seen = now_ms();
    Ok(x.code.clone())
}

fn beat(sent: u64) {
    if let Some(x) = SRC.lock().unwrap().as_mut() {
        x.seen = now_ms();
        x.sent += sent;
    }
}

/// hello: a one-time number to prove the code with.
pub async fn hello() -> ApiResult<Json<Value>> {
    let mut g = SRC.lock().unwrap();
    let x = g.as_mut().ok_or_else(|| no(StatusCode::GONE, "That instance isn't waiting to be moved. Make a new move code there."))?;
    let n = crate::error::random_token(18);
    x.nonces.push(n.clone());
    if x.nonces.len() > 64 {
        x.nonces.remove(0);
    }
    Ok(Json(json!({ "nonce": n, "format": 1 })))
}

#[derive(Serialize, Deserialize, Default)]
struct Pull {
    have: Vec<pack::Item>,
    last: bool,
}

/// Everything the new side asks for once it has proved the code.
pub async fn op(Ax(s): Ax<Shared>, UrlPath(op): UrlPath<String>, h: HeaderMap, body: Bytes) -> ApiResult<Response> {
    let code = verify(&op, &h, &body)?;
    let sealed = |v: Value| -> ApiResult<Response> { Ok(pack::seal(v.to_string().as_bytes(), &code)?.into_response()) };
    match op.as_str() {
        "info" => {
            let r: Value = crate::backup::get(&s, "remote").await;
            let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_bot = 0").fetch_one(&s.db).await?;
            let servers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM guilds").fetch_one(&s.db).await?;
            let data = s.cfg.data_dir.clone();
            let bytes = tokio::task::spawn_blocking(move || {
                let db = std::fs::metadata(data.join("llamble.db")).map(|m| m.len()).unwrap_or(0);
                pack::list(&data, &tops(&data)).iter().map(|i| i.1).sum::<u64>() + db
            })
            .await
            .map_err(|e| anyhow!(e))?;
            sealed(json!({ "version": crate::config::server_version(), "accounts": accounts, "servers": servers, "bytes": bytes, "remote": {
                "enabled": r["enabled"], "domain": r["domain"], "mode": r["mode"], "other": r["other"] } }))
        }
        "pull" => {
            let p: Pull = serde_json::from_slice(&pack::open(&body, &code)?).map_err(|_| AppError::bad("bad request"))?;
            pull(s, code, p).await
        }
        // still working on it
        "alive" => sealed(json!({ "ok": true })),
        "commit" => {
            let v: Value = serde_json::from_slice(&pack::open(&body, &code)?).map_err(|_| AppError::bad("bad request"))?;
            if !paused() {
                return Err(AppError::conflict("this instance isn't ready to close"));
            }
            let r: Value = crate::backup::get(&s, "remote").await;
            let mut to: Vec<String> = vec![];
            if r["enabled"].as_bool() == Some(true) {
                to.extend(r["domain"].as_str().filter(|d| !d.is_empty()).map(|d| format!("https://{d}")));
            }
            to.extend(v["here"].as_str().filter(|u| u.starts_with("http://") || u.starts_with("https://")).map(|u| u.trim_end_matches('/').to_string()));
            to.dedup();
            let by = SRC.lock().unwrap().as_ref().map(|x| x.by.clone()).unwrap_or_default();
            duty::log(&s, &by, "Moved this instance", "").await;
            std::fs::write(s.cfg.data_dir.join(MOVED), json!({ "at": now_ms(), "to": to }).to_string())?;
            tracing::info!("move: done, this copy is closed now");
            let out = sealed(json!({ "ok": true }));
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                restore::restart();
            });
            out
        }
        "abort" => {
            let out = sealed(json!({ "ok": true }));
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                cancel();
            });
            out
        }
        _ => Err(AppError::not_found()),
    }
}

async fn pull(s: Shared, code: String, p: Pull) -> ApiResult<Response> {
    let data = s.cfg.data_dir.clone();
    let secs = (now_ms() / 1000) as u64;
    if p.last && !PAUSED.swap(true, Ordering::Relaxed) {
        tracing::info!("move: pausing for the last changes");
        let _ = crate::gateway::SHUTDOWN.send(true);
        crate::apps::runtime::stop_all().await;
        // let requests that were already in finish writing
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    if p.last {
        stage(&s).await?;
    }
    let began = {
        let mut g = SRC.lock().unwrap();
        let x = g.as_mut().ok_or_else(AppError::not_found)?;
        x.stage = if p.last { "pause" } else { "copying" };
        if x.began == 0 {
            x.began = secs;
        }
        x.began
    };
    let d = data.clone();
    let (all, send) = tokio::task::spawn_blocking(move || {
        let mut t = tops(&d);
        if p.last {
            t.push(SNAP.into());
        }
        let all = pack::list(&d, &t);
        let have: HashSet<(&str, u64, u64)> = p.have.iter().map(|i| (i.0.as_str(), i.1, i.2)).collect();
        // links have no size or time to compare, and a file changed since the copy began could
        // look the same, so both go again
        let send: Vec<pack::Item> = all.iter().filter(|i| i.2 == 0 || i.2 + 2 >= began || !have.contains(&(i.0.as_str(), i.1, i.2))).cloned().collect();
        (all, send)
    })
    .await
    .map_err(|e| anyhow!(e))?;
    let total: u64 = send.iter().map(|i| i.1).sum();
    if let Some(x) = SRC.lock().unwrap().as_mut() {
        (x.sent, x.total) = (0, total);
    }
    let body: Body = pack::body(
        move |w| {
            let mut t = pack::Packer::new(pack::lock(w, &code, pack::Lock::MoveCode)?);
            t.text("move-start.json", json!({ "total": total }).to_string().as_bytes())?;
            for i in &send {
                if SRC.lock().unwrap().is_none() {
                    bail!("the move was cancelled");
                }
                t.file(&data, i)?;
                beat(i.1);
            }
            if p.last {
                t.text("move-list.json", &serde_json::to_vec(&all)?)?;
            }
            t.finish()?.finish()?;
            Ok(())
        },
        |_| beat(0),
    );
    Ok(body.into_response())
}

/// While the last changes go over, nobody can change anything here. In front of every request.
pub async fn guard(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let p = req.uri().path();
    if paused() && (p.starts_with("/api/") || p.starts_with("/apps/") || p.starts_with("/livekit")) && !p.starts_with("/api/move/") && p != "/api/info" && p != "/api/health" {
        return (StatusCode::SERVICE_UNAVAILABLE, [("retry-after", "10")], Json(json!({ "error": "This instance is being moved. It's back in a moment.", "code": "moving" }))).into_response();
    }
    next.run(req).await
}

// ---------------------------------------------------------------- the old side, afterwards

pub fn moved(data: &Path) -> Option<Value> {
    std::fs::read(data.join(MOVED)).ok().map(|b| serde_json::from_slice(&b).unwrap_or_default())
}

/// All a moved instance still does: say where it went, and open again if the Master Admin asks.
pub fn moved_router(data: PathBuf, db: SqlitePoolRef, v: Value) -> axum::Router {
    use axum::routing::{get, post};
    let gone = json!({ "error": "This instance has moved.", "code": "moved", "to": v["to"] });
    let info = json!({ "name": "Llamble", "version": crate::config::server_version(), "setup_required": false, "moved": v });
    axum::Router::new()
        .route("/api/info", get(move || async move { Json(info) }))
        .route("/api/health", get(|| async { "ok" }))
        .route(
            "/api/moved/reopen",
            post(move |Json(q): Json<Value>| async move {
                // one try at a time, a second each: a password can't be guessed this way
                static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
                let _g = ONE.lock().await;
                let pw = q["password"].as_str().unwrap_or("").to_string();
                let hashes: Vec<String> = sqlx::query_scalar("SELECT password_hash FROM users WHERE instance_role = 'master'").fetch_all(&db).await?;
                for h in hashes {
                    if crate::api::auth::verify_password(pw.clone(), h).await {
                        std::fs::remove_file(data.join(MOVED))?;
                        restore::restart();
                        return Ok(Json(json!({ "ok": true })));
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                Err(AppError::forbidden_msg("That isn't the Master Admin's password."))
            }),
        )
        .route("/api/{*rest}", axum::routing::any(move || async move { (StatusCode::GONE, Json(gone)) }))
}
type SqlitePoolRef = sqlx::SqlitePool;

// ---------------------------------------------------------------- the new side

struct Old {
    http: reqwest::Client,
    base: String,
    code: String,
}

/// An answer that means trying again won't help.
#[derive(Debug)]
struct Refused(String);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Refused {}

async fn refused(r: reqwest::Response) -> anyhow::Error {
    let st = r.status();
    let v: Value = r.json().await.unwrap_or_default();
    match v["error"].as_str() {
        Some(e) if st.is_client_error() => Refused(e.into()).into(),
        _ => anyhow!("the old instance answered {st}"),
    }
}

impl Old {
    /// "192.168.1.5:8090", "chat.example.com" or a full address.
    async fn find(address: &str, code: &str) -> Result<Old> {
        let a = address.trim().trim_end_matches('/');
        if a.is_empty() || !engine::clean(a) {
            bail!(Refused("Type the old instance's address.".into()));
        }
        let http = reqwest::Client::builder().connect_timeout(std::time::Duration::from_secs(8)).read_timeout(std::time::Duration::from_secs(120)).redirect(reqwest::redirect::Policy::none()).build()?;
        let named = !a.contains(':') && a.parse::<std::net::IpAddr>().is_err();
        let tries = if a.contains("://") { vec![a.to_string()] } else if named { vec![format!("https://{a}"), format!("http://{a}")] } else { vec![format!("http://{a}"), format!("https://{a}")] };
        let mut said = None;
        for base in tries {
            if let Ok(r) = http.get(format!("{base}/api/move/hello")).send().await {
                if r.status().is_success() {
                    return Ok(Old { http, base, code: code.into() });
                }
                said = Some(if r.status() == 404 { Refused("That Llamble is too old to be moved this way. Update it first.".into()).into() } else { refused(r).await });
            }
        }
        Err(said.unwrap_or_else(|| Refused("Couldn't reach the old instance at that address. Is it on, and on the same network?".into()).into()))
    }

    async fn ask(&self, op: &str, body: Option<Value>) -> Result<reqwest::Response> {
        let r = self.http.get(format!("{}/api/move/hello", self.base)).send().await?;
        if !r.status().is_success() {
            return Err(refused(r).await);
        }
        let v: Value = r.json().await?;
        let nonce = v["nonce"].as_str().unwrap_or("");
        let body = body.map(|b| pack::seal(b.to_string().as_bytes(), &self.code)).transpose()?.unwrap_or_default();
        let mac = hex::encode(proof(&self.code, op, nonce, &body).finalize().into_bytes());
        let r = self.http.post(format!("{}/api/move/{op}", self.base)).header("x-llamble-move", format!("{nonce}.{mac}")).body(body).send().await?;
        if !r.status().is_success() {
            return Err(refused(r).await);
        }
        Ok(r)
    }

    async fn json(&self, op: &str, body: Option<Value>) -> Result<Value> {
        let b = self.ask(op, body).await?.bytes().await?;
        Ok(serde_json::from_slice(&pack::open(&b, &self.code)?)?)
    }

    async fn pull(&self, dir: &Path, last: bool) -> Result<HashMap<String, Vec<u8>>> {
        let d = dir.to_path_buf();
        let have = tokio::task::spawn_blocking(move || {
            let names: Vec<String> = std::fs::read_dir(&d).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n != SNAP).collect();
            pack::list(&d, &names)
        })
        .await?;
        let r = self.ask("pull", Some(serde_json::to_value(Pull { have, last })?)).await?;
        let (src, code, dir) = (pack::reader(r.bytes_stream()), self.code.clone(), dir.to_path_buf());
        tokio::task::spawn_blocking(move || {
            let label = if last { "pause" } else { "copy" };
            let src = pack::unlock(std::io::BufReader::with_capacity(1 << 20, src), &code)?;
            // how much is coming is said first
            let total = |name: &str, b: &[u8]| {
                if name == "move-start.json" {
                    progress(label, 0, serde_json::from_slice::<Value>(b).ok().and_then(|v| v["total"].as_u64()).unwrap_or(0));
                }
            };
            pack::unpack_with(src, &dir, &["move-start.json", "move-list.json"], total, &mut |n| progress(label, n, 0))
        })
        .await?
    }
}

/// How the new side is doing, for the setup page.
#[derive(Default)]
struct Target {
    claim: String,
    touched: Option<Instant>,
    working: bool,
    step: String,
    done: u64,
    total: u64,
    error: String,
    info: Value,
    finished: bool,
}

static TGT: Mutex<Option<Target>> = Mutex::new(None);

pub fn progress(step: &str, done: u64, total: u64) {
    if let Some(t) = TGT.lock().unwrap().as_mut() {
        (t.step, t.done) = (step.into(), done);
        if total > 0 {
            t.total = total;
        }
    }
}

fn set_info(f: impl FnOnce(&mut Value)) {
    if let Some(t) = TGT.lock().unwrap().as_mut() {
        f(&mut t.info);
    }
}

/// While someone is restoring, setup stays open for them past its ten minutes.
pub fn setting_up() -> bool {
    TGT.lock().unwrap().as_ref().is_some_and(|t| t.working || t.finished || t.touched.is_some_and(|x| x.elapsed().as_secs() < 600))
}

/// The first browser to begin has it. Another can take over when that one has gone quiet.
pub fn claim(given: &str) -> Result<String, AppError> {
    let mut g = TGT.lock().unwrap();
    if let Some(t) = g.as_mut() {
        if t.claim == given {
            t.touched = Some(Instant::now());
            return Ok(given.into());
        }
        if t.working || t.finished || t.touched.is_some_and(|x| x.elapsed().as_secs() < 120) {
            return Err(AppError::conflict("Someone is already setting up this instance on another device."));
        }
    }
    let c = crate::error::random_token(24);
    *g = Some(Target { claim: c.clone(), touched: Some(Instant::now()), ..Default::default() });
    Ok(c)
}

pub fn owns(given: &str) -> ApiResult<()> {
    let mut g = TGT.lock().unwrap();
    match g.as_mut().filter(|t| !given.is_empty() && t.claim == given) {
        Some(t) => {
            t.touched = Some(Instant::now());
            Ok(())
        }
        None => Err(AppError::forbidden_msg("Start over: someone else is setting up this instance.")),
    }
}

pub fn target_status() -> Value {
    let g = TGT.lock().unwrap();
    let Some(t) = g.as_ref() else { return json!({}) };
    json!({ "working": t.working, "step": t.step, "done": t.done, "total": t.total, "error": t.error, "info": t.info, "finished": t.finished })
}

/// Run a restore or a move for the setup page, one at a time, and restart when it's done.
pub fn work<F>(s: &Shared, first: &str, f: F) -> ApiResult<()>
where
    F: std::future::Future<Output = Result<()>> + Send + 'static,
{
    {
        let mut g = TGT.lock().unwrap();
        let t = g.as_mut().ok_or_else(AppError::forbidden)?;
        if t.working || t.finished {
            return Err(AppError::conflict("That's already running."));
        }
        (t.working, t.step, t.error, t.done, t.total, t.info) = (true, first.into(), String::new(), 0, 0, json!({}));
    }
    let data = s.cfg.data_dir.clone();
    tokio::spawn(async move {
        let r = f.await;
        let mut g = TGT.lock().unwrap();
        let Some(t) = g.as_mut() else { return };
        t.working = false;
        t.touched = Some(Instant::now());
        match r {
            Ok(()) => {
                t.finished = true;
                t.step = "done".into();
                tokio::spawn(async {
                    // the page reads the last status first
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    restore::restart();
                });
            }
            Err(e) => {
                tracing::warn!("setup from a backup or move failed: {e:#}");
                t.error = e.to_string();
                let _ = std::fs::remove_dir_all(data.join(restore::INCOMING));
            }
        }
    });
    Ok(())
}

/// What's left to do outside Llamble, for the last page.
pub fn after(remote: &Value) -> Value {
    let direct = remote["enabled"].as_bool() == Some(true) && remote["mode"].as_str() != Some("relay");
    let mut ports = vec![];
    if direct {
        ports.push(json!({ "kind": "TCP", "port": 443, "to": crate::remote::https_host_port() }));
        ports.push(json!({ "kind": "TCP", "port": crate::voice_server::tcp_port(), "to": crate::voice_server::tcp_port() }));
        ports.push(json!({ "kind": "UDP", "port": crate::voice_server::udp_port(), "to": crate::voice_server::udp_port() }));
    }
    // names only one machine's containers know don't work from another machine
    let names: Vec<&Value> = remote["other"].as_array().into_iter().flatten().filter(|o| o["to"].as_str().is_some_and(|t| !t.split(':').next().unwrap_or("").contains('.'))).collect();
    json!({ "domain": if remote["enabled"].as_bool() == Some(true) { remote["domain"].clone() } else { Value::Null }, "relay": remote["enabled"].as_bool() == Some(true) && !direct, "ports": ports, "other": names })
}

/// Restored from a backup: what the last page says, read from the backup itself.
pub async fn set_done(about: &Value, dir: &Path) -> Result<()> {
    let o = sqlx::sqlite::SqliteConnectOptions::new().filename(dir.join("llamble.db"));
    let db = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect_with(o).await?;
    let r: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'remote'").fetch_optional(&db).await.ok().flatten();
    db.close().await;
    let r: Value = r.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
    set_info(|i| *i = json!({ "accounts": about["accounts"], "servers": about["servers"], "after": after(&r) }));
    Ok(())
}

/// The whole move, from the new side.
pub async fn bring(s: Shared, address: String, code: String, here: String) -> Result<()> {
    let data = s.cfg.data_dir.clone();
    let old = Old::find(&address, &tidy_code(&code)).await?;
    let info = old.json("info", None).await?;
    let (theirs, mine) = (info["version"].as_str().unwrap_or(""), crate::config::server_version());
    if !restore::fits(theirs, &mine) {
        bail!("The old instance runs Llamble {theirs}, and this is {mine}. Update this one first, then try again.");
    }
    let need = info["bytes"].as_u64().unwrap_or(0);
    let free = free_space(&data).unwrap_or(u64::MAX);
    if free < need + need / 20 + 200_000_000 {
        bail!("There isn't enough room here: the old instance takes {:.1} GB, and {:.1} GB is free.", need as f64 / 1e9, free as f64 / 1e9);
    }
    set_info(|i| *i = json!({ "accounts": info["accounts"], "servers": info["servers"], "bytes": need, "after": after(&info["remote"]) }));
    progress("copy", 0, need.max(1));
    let dir = restore::fresh_incoming(&data)?;
    let mut n = 0;
    // a dropped connection picks up with the files that are still missing
    while let Err(e) = old.pull(&dir, false).await {
        n += 1;
        if n > 5 || e.is::<Refused>() {
            return Err(plain(e));
        }
        tracing::warn!("move: {e:#}, trying again");
        tokio::time::sleep(std::time::Duration::from_secs(3 * n)).await;
    }
    let r = finish(&old, &dir, &data, &here).await;
    if r.is_err() {
        let _ = old.json("abort", None).await;
    }
    r.map_err(plain)
}

fn plain(e: anyhow::Error) -> anyhow::Error {
    if e.is::<reqwest::Error>() || e.is::<std::io::Error>() || e.root_cause().is::<reqwest::Error>() || e.root_cause().is::<std::io::Error>() {
        return e.context("The connection to the old instance broke off. The old one carries on as before. Try again with a new code.");
    }
    e
}

async fn finish(old: &Old, dir: &Path, data: &Path, here: &str) -> Result<()> {
    progress("pause", 0, 1);
    let mut n = 0;
    let got = loop {
        match old.pull(dir, true).await {
            Ok(g) => break g,
            Err(e) if n < 3 && !e.is::<Refused>() => {
                n += 1;
                tracing::warn!("move: {e:#}, trying again");
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e),
        }
    };
    progress("check", 0, 1);
    let check = async {
        let all: Vec<pack::Item> = serde_json::from_slice(got.get("move-list.json").context("The old instance stopped too early. Try again.")?)?;
        let d = dir.to_path_buf();
        tokio::task::spawn_blocking(move || compare(&d, &all)).await??;
        restore::check(dir, restore::SignIns::Keep).await
    };
    // checking a big database takes a while: say we're still here
    let alive = async {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            let _ = old.json("alive", None).await;
        }
    };
    tokio::select! {
        r = check => { r?; }
        _ = alive => {}
    }
    progress("switch", 0, 1);
    if let Err(e) = old.json("commit", Some(json!({ "here": here }))).await {
        // the answer may have been lost on the way: ask whether it closed
        let mut closed = false;
        for _ in 0..15 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if let Ok(r) = old.http.get(format!("{}/api/info", old.base)).send().await {
                let v: Value = r.json().await.unwrap_or_default();
                closed = v["moved"].is_object();
                if closed {
                    break;
                }
            }
        }
        if !closed {
            return Err(e);
        }
    }
    restore::commit(data)
}

/// Everything on the list is here, whole, and nothing else is.
fn compare(dir: &Path, all: &[pack::Item]) -> Result<()> {
    let want: HashMap<&str, u64> = all.iter().map(|i| (i.0.as_str(), i.1)).collect();
    let names: Vec<String> = std::fs::read_dir(dir)?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    let mut here: HashMap<String, u64> = HashMap::new();
    for i in pack::list(dir, &names) {
        if want.contains_key(i.0.as_str()) {
            here.insert(i.0, i.1);
        } else {
            // deleted on the old one after it was copied
            let _ = std::fs::remove_file(dir.join(&i.0));
        }
    }
    let missing: Vec<&str> = want.iter().filter(|(n, size)| here.get(**n) != Some(size)).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        tracing::warn!("move: missing or different: {:?}", &missing[..missing.len().min(20)]);
        bail!("{} files didn't arrive whole. The old instance carries on as before. Try again.", missing.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let c = new_code();
        assert_eq!((c.len(), tidy_code(&format!(" {}-{} ", &c[..4].to_lowercase(), &c[4..]))), (16, c));
    }

    #[test]
    fn what_is_left_to_do() {
        let v = after(&json!({ "enabled": true, "domain": "chat.example.com", "mode": "direct", "other": [{ "name": "a.example.com", "to": "wiki:3000" }, { "name": "b.example.com", "to": "192.168.1.5:80" }] }));
        assert_eq!(v["ports"].as_array().unwrap().len(), 3);
        assert_eq!(v["other"].as_array().unwrap().len(), 1);
        assert_eq!(after(&json!({ "enabled": false, "domain": "x" }))["ports"].as_array().unwrap().len(), 0);
    }
}
