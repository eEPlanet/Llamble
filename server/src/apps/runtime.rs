//! App servers (APP_PROTOCOL section 3). One process per installed app, started in its package
//! folder with an empty environment, one argument (`--llamble-app`) and no network; JSON lines
//! on stdin/stdout. Llamble sends `hello` (with the app's own data folder), waits for `ready`,
//! then sends requests, membership events and storage ops; the app answers with `reply`, and
//! sends `push`, `call` (services) and `log`. A server that stops on its own is started again
//! (waiting longer each time; after 5 crashes in 5 minutes it waits for an admin). Updates and
//! removals send `shutdown` and give it 5 seconds.
//!
//! When it runs: an app's program starts when someone opens it (or Llamble has something for it:
//! a membership event, the daily erase, an admin's storage page) and stops after the idle time
//! (the admin's, per app; 10 minutes by default) with nobody in it and no work in progress
//! (requests waiting for an answer, or the app saying `busy`). Apps whose manifest says
//! `always_on` keep running unless the admin set an idle stop, or it's their quiet hours. The
//! words people see: Running, Starting…, Not running (never "server").

use super::{data_dir, package_dir, storage_kinds, PROTOCOL};
use crate::error::now_ms;
use crate::state::Shared;
use dashmap::{DashMap, DashSet};
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot, watch, Mutex};

pub struct AppProc {
    pub app: String,
    pub version: String,
    tx: mpsc::UnboundedSender<String>,
    pending: Arc<StdMutex<HashMap<String, oneshot::Sender<Value>>>>,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    ready: watch::Receiver<bool>,
    child: Mutex<Option<Child>>,
    pub pid: Option<u32>,
    pub netns: bool,
    pub started_at: i64,
    /// the last time a request or storage op finished (work in progress keeps it running)
    last_work: AtomicI64,
    /// the app said it's busy (`{"op": "busy", "busy": true}`): work Llamble can't see
    busy: AtomicBool,
    /// an idle stop has begun: new requests go to the next start
    closing: AtomicBool,
}

/// app id -> its running server
static RUNNING: Lazy<DashMap<String, Arc<AppProc>>> = Lazy::new(Default::default);
/// one start at a time per app
static STARTING: Lazy<DashMap<String, Arc<Mutex<()>>>> = Lazy::new(Default::default);
/// apps being stopped on purpose (no restart)
static STOPPING: Lazy<DashSet<String>> = Lazy::new(Default::default);
/// recent crash times per app
static CRASHES: Lazy<DashMap<String, Vec<i64>>> = Lazy::new(Default::default);
/// the app's log (its `log` lines and anything else it prints), newest last
static LOGS: Lazy<DashMap<String, VecDeque<String>>> = Lazy::new(Default::default);
const LOG_MAX: usize = 300;
/// people in an app right now: (app, person) -> (last seen, the place they're in)
static HERE: Lazy<DashMap<(String, String), (i64, Option<String>)>> = Lazy::new(Default::default);
/// the last time anyone used each app (opened it, a call, a heartbeat)
static LAST_USE: Lazy<DashMap<String, i64>> = Lazy::new(Default::default);
/// why each app last stopped on purpose: (when, why)
static STOPPED: Lazy<DashMap<String, (i64, String)>> = Lazy::new(Default::default);
/// always-on apps an admin stopped: kept stopped until someone opens it or it's started again
static HELD_OFF: Lazy<DashSet<String>> = Lazy::new(Default::default);

/// The idle time apps get unless the admin set one (LLAMBLE_APP_IDLE_S for tests; 10 minutes).
pub fn default_idle_ms() -> i64 {
    std::env::var("LLAMBLE_APP_IDLE_S").ok().and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0).unwrap_or(600) * 1000
}

fn idle_tick_ms() -> u64 {
    std::env::var("LLAMBLE_APP_IDLE_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(15_000)
}

/// How long one heartbeat from an open app counts as someone being in it.
fn here_ms() -> i64 {
    std::env::var("LLAMBLE_APP_HERE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(90_000)
}

/// Someone is using the app (opened it, a call, a heartbeat from its open screens).
pub fn touch(app: &str, uid: &str, place: Option<&str>) {
    let now = now_ms();
    LAST_USE.insert(app.to_string(), now);
    HERE.insert((app.to_string(), uid.to_string()), (now, place.filter(|p| !p.is_empty()).map(str::to_string)));
    HELD_OFF.remove(app);
}

/// The people in an app now (its open screens, and phone apps listening for its events), with
/// the place each is in.
pub fn people_in(app: &str) -> Vec<(String, Option<String>)> {
    let now = now_ms();
    HERE.retain(|_, v| now - v.0 < here_ms());
    let mut out: Vec<(String, Option<String>)> = HERE.iter().filter(|e| e.key().0 == app).map(|e| (e.key().1.clone(), e.value().1.clone())).collect();
    for uid in super::gateway::listening(app) {
        if !out.iter().any(|(u, _)| *u == uid) {
            out.push((uid, None));
        }
    }
    out.sort();
    out
}

fn ready_secs() -> u64 {
    std::env::var("LLAMBLE_APP_READY_S").ok().and_then(|v| v.parse().ok()).unwrap_or(60)
}

pub fn log(app: &str, line: impl Into<String>) {
    let line = line.into();
    tracing::info!("app {app}: {line}");
    let mut q = LOGS.entry(app.to_string()).or_default();
    q.push_back(format!("{} {}", super::iso(now_ms()), line.chars().take(1000).collect::<String>()));
    while q.len() > LOG_MAX {
        q.pop_front();
    }
}

pub fn log_lines(app: &str) -> Vec<String> {
    LOGS.get(app).map(|q| q.iter().cloned().collect()).unwrap_or_default()
}

/// "running" | "starting" | "crashed" | "stopped", with details for admins.
pub fn status(app: &str) -> Value {
    let crashes = CRASHES.get(app).map(|c| c.len()).unwrap_or(0);
    match RUNNING.get(app) {
        Some(p) if p.alive.load(Ordering::Relaxed) && *p.ready.borrow() => json!({ "state": "running", "version": p.version, "since": p.started_at, "pid": p.pid, "network_blocked": p.netns, "files_locked": crate::games::rt::files_locked(), "crashes": crashes }),
        Some(p) if p.alive.load(Ordering::Relaxed) => json!({ "state": "starting", "version": p.version, "since": p.started_at }),
        _ if gave_up(app) => json!({ "state": "crashed", "crashes": crashes }),
        _ => {
            let why = STOPPED.get(app).map(|w| w.clone());
            json!({ "state": "stopped", "crashes": crashes, "stopped_at": why.as_ref().map(|w| w.0), "stopped_why": why.map(|w| w.1) })
        }
    }
}

fn gave_up(app: &str) -> bool {
    let now = now_ms();
    CRASHES.get(app).map(|c| c.iter().filter(|t| now - **t < 5 * 60_000).count() >= 5).unwrap_or(false)
}

/// The app's running server, started if needed (waits for `ready`).
pub async fn ensure(state: &Shared, app: &str) -> Result<Arc<AppProc>, String> {
    if let Some(why) = crate::features::kind_off("app") {
        return Err(why.into());
    }
    if let Some(p) = RUNNING.get(app).map(|p| p.clone()) {
        if p.usable() {
            return wait_ready(p).await;
        }
    }
    let lock = start_lock(app);
    let _g = lock.lock().await;
    if let Some(p) = RUNNING.get(app).map(|p| p.clone()) {
        if p.usable() {
            drop(_g);
            return wait_ready(p).await;
        }
    }
    if gave_up(app) {
        return Err("The app keeps stopping. An admin can start it again in Settings → Apps.".into());
    }
    let p = start(state, app).await?;
    drop(_g);
    wait_ready(p).await
}

fn start_lock(app: &str) -> Arc<Mutex<()>> {
    STARTING.entry(app.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))).clone()
}

async fn wait_ready(p: Arc<AppProc>) -> Result<Arc<AppProc>, String> {
    let mut rx = p.ready.clone();
    let ok = tokio::time::timeout(Duration::from_secs(ready_secs()), rx.wait_for(|r| *r)).await;
    match ok {
        Ok(Ok(_)) if p.alive.load(Ordering::Relaxed) => Ok(p),
        _ if !p.alive.load(Ordering::Relaxed) => Err("The app stopped while starting.".into()),
        _ => Err("The app didn't start in time.".into()),
    }
}

async fn start(state: &Shared, app: &str) -> Result<Arc<AppProc>, String> {
    let (version, m) = super::active(state, app).await.ok_or("The app isn't installed.")?;
    let dir = package_dir(state, app, &version);
    let files = dir.join("files");
    let rel = m["server"]["builds"][crate::games::platform_key()].as_str().ok_or("This app has no server for this computer.")?.to_string();
    let bin = files.join(&rel);
    if !bin.starts_with(&files) || !bin.exists() {
        return Err("The app's server is missing.".into());
    }
    // the store's signed manifest lists every file's hash: the server build must match it
    if let Some(want) = m["files"][&rel]["sha256"].as_str() {
        let got = tokio::fs::read(&bin).await.map(|b| crate::error::sha256_hex(&b)).unwrap_or_default();
        if got != want {
            return Err("The app's server was changed after it was installed. Add it again from the store.".into());
        }
    }
    let data = data_dir(state, app);
    tokio::fs::create_dir_all(&data).await.map_err(|e| format!("couldn't make the app's data folder: {e}"))?;
    let make = || {
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.arg("--llamble-app")
            .env_clear()
            .current_dir(&files)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        if let Ok(r) = std::env::var("SYSTEMROOT") {
            cmd.env("SYSTEMROOT", r);
        }
        cmd
    };
    // app servers never open network connections (they ask Llamble: web.lookup), and reach
    // only their own package (read only), their data folder and a scratch folder
    // (and the pictures people upload to it, which Llamble hands it by path)
    let scratch = crate::sandbox::scratch_dir(&state.cfg.data_dir, "app", app);
    let uploads = super::bridge::uploads_dir(state, app);
    let _ = tokio::fs::create_dir_all(&uploads).await;
    let jail = crate::sandbox::Jail::new(&crate::sandbox::Places { read: vec![dir.clone(), uploads], write: vec![scratch, data.clone()] });
    let (mut child, netns) = crate::games::rt::spawn_isolated(make, jail).map_err(|e| format!("couldn't start the app's server: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take();
    let (tx, mut wrx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = wrx.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    let (ready_tx, ready_rx) = watch::channel(false);
    let pid = child.id();
    let p = Arc::new(AppProc {
        app: app.to_string(),
        version: version.clone(),
        tx,
        pending: Default::default(),
        next: AtomicU64::new(1),
        alive: Arc::new(AtomicBool::new(true)),
        ready: ready_rx,
        child: Mutex::new(Some(child)),
        pid,
        netns,
        started_at: now_ms(),
        last_work: AtomicI64::new(0),
        busy: AtomicBool::new(false),
        closing: AtomicBool::new(false),
    });
    RUNNING.insert(app.to_string(), p.clone());
    STOPPING.remove(app);
    STOPPED.remove(app);
    if let Some(err) = stderr {
        let a = app.to_string();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                log(&a, format!("[stderr] {l}"));
            }
        });
    }
    let kinds: Vec<String> = storage_kinds(&m).into_iter().map(|k| k.0).collect();
    reader(state.clone(), p.clone(), stdout, ready_tx, kinds);
    let keep = super::storage::keep_times(state, app, &m).await;
    p.send(json!({
        "op": "hello", "protocol": PROTOCOL, "app": app, "version": version,
        "data_dir": data.to_string_lossy(),
        "llamble": super::llamble_info(state).await,
        "settings": { "encryption": "none" },
        "storage_keep": keep,
    }));
    log(app, format!("started {version} (pid {}, network {})", pid.unwrap_or(0), if netns { "blocked" } else { "not blocked on this system" }));
    Ok(p)
}

fn reader(state: Shared, p: Arc<AppProc>, stdout: tokio::process::ChildStdout, ready_tx: watch::Sender<bool>, kinds: Vec<String>) {
    tokio::spawn(async move {
        let app = p.app.clone();
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(t) else {
                log(&app, t.to_string());
                continue;
            };
            match msg["op"].as_str().unwrap_or("") {
                "ready" => {
                    let got: std::collections::BTreeSet<String> = msg["storage_kinds"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
                    let want: std::collections::BTreeSet<String> = kinds.iter().cloned().collect();
                    if got != want {
                        log(&app, format!("warning: ready.storage_kinds {got:?} doesn't match the manifest {want:?}"));
                    }
                    let _ = ready_tx.send(true);
                    log(&app, "ready");
                }
                "reply" => {
                    let id = msg["id"].as_str().map(str::to_string).unwrap_or_else(|| msg["id"].to_string());
                    let w = p.pending.lock().unwrap().remove(&id);
                    if let Some(w) = w {
                        let _ = w.send(msg);
                    }
                }
                "push" => {
                    let st = state.clone();
                    let a = app.clone();
                    tokio::spawn(async move { super::bridge::deliver_push(&st, &a, &msg).await });
                }
                "call" => {
                    let st = state.clone();
                    let pp = p.clone();
                    tokio::spawn(async move {
                        let reply = super::services::handle(&st, &pp.app, &msg).await;
                        pp.send(reply);
                    });
                }
                "log" => log(&app, format!("[{}] {}", msg["level"].as_str().unwrap_or("info"), msg["message"].as_str().unwrap_or(""))),
                // work Llamble can't see (a long job): it keeps running until the app says it's done
                "busy" => {
                    let b = msg["busy"].as_bool().unwrap_or(false);
                    p.busy.store(b, Ordering::Relaxed);
                    if !b {
                        p.last_work.store(now_ms(), Ordering::Relaxed);
                    }
                }
                other => log(&app, format!("unknown op {other:?}")),
            }
        }
        p.alive.store(false, Ordering::Relaxed);
        let left: Vec<_> = p.pending.lock().unwrap().drain().collect();
        for (_, w) in left {
            let _ = w.send(json!({ "ok": false, "error": { "code": "internal", "message": "The app stopped. Try again in a moment." } }));
        }
        // reap it
        let mut how = String::new();
        if let Some(mut c) = p.child.lock().await.take() {
            if let Ok(Ok(st)) = tokio::time::timeout(Duration::from_secs(2), c.wait()).await {
                how = format!(" ({st})");
            }
            let _ = c.start_kill();
        }
        let on_purpose = STOPPING.contains(&app);
        if RUNNING.get(&app).map(|r| Arc::ptr_eq(&r, &p)).unwrap_or(false) {
            RUNNING.remove(&app);
        }
        if on_purpose {
            log(&app, format!("stopped{how}"));
            return;
        }
        // a crash: start it again (if it's still installed), waiting longer each time
        let now = now_ms();
        let n = {
            let mut c = CRASHES.entry(app.clone()).or_default();
            c.retain(|t| now - *t < 5 * 60_000);
            c.push(now);
            c.len()
        };
        if gave_up(&app) {
            log(&app, "stopped 5 times in 5 minutes: waiting for an admin to start it again");
            return;
        }
        let wait = (500u64 << n.min(7)).min(60_000);
        log(&app, format!("stopped on its own{how}; starting again in {wait} ms"));
        tokio::time::sleep(Duration::from_millis(wait)).await;
        if super::active(&state, &app).await.is_some() && !STOPPING.contains(&app) {
            if let Err(e) = ensure(&state, &app).await {
                log(&app, format!("couldn't start again: {e}"));
            }
        }
    });
}

const CLOSING: &str = "_closing";

impl AppProc {
    fn usable(&self) -> bool {
        self.alive.load(Ordering::Relaxed) && !self.closing.load(Ordering::Relaxed)
    }

    pub fn send(&self, msg: Value) {
        let _ = self.tx.send(format!("{msg}\n"));
    }

    /// Requests and storage ops waiting for the app's answer.
    pub fn waiting(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Relaxed)
    }

    /// Send a message that the app answers with `reply` (a request or a storage op).
    pub async fn ask(&self, mut msg: Value, secs: u64) -> Value {
        let id = format!("l{}", self.next.fetch_add(1, Ordering::Relaxed));
        msg["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        // an idle stop began just now: this goes to the next start instead
        if self.closing.load(Ordering::Relaxed) {
            self.pending.lock().unwrap().remove(&id);
            return json!({ "ok": false, "error": { "code": CLOSING, "message": "The app is stopping." } });
        }
        if self.tx.send(format!("{msg}\n")).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return json!({ "ok": false, "error": { "code": "internal", "message": "The app isn't running." } });
        }
        let r = match tokio::time::timeout(Duration::from_secs(secs), rx).await {
            Ok(Ok(v)) => v,
            _ => {
                self.pending.lock().unwrap().remove(&id);
                json!({ "ok": false, "error": { "code": "internal", "message": "The app didn't answer." } })
            }
        };
        self.last_work.store(now_ms(), Ordering::Relaxed);
        r
    }
}

/// Ask the app (starting it if needed); a failure to start is an error reply.
pub async fn ask(state: &Shared, app: &str, msg: Value, secs: u64) -> Value {
    for _ in 0..3 {
        let r = match ensure(state, app).await {
            Ok(p) => p.ask(msg.clone(), secs).await,
            Err(e) => return json!({ "ok": false, "error": { "code": "internal", "message": e } }),
        };
        if r["error"]["code"].as_str() != Some(CLOSING) {
            return r;
        }
        // it was stopping for being idle: wait for that, then start it again
        let lock = start_lock(app);
        drop(lock.lock().await);
    }
    json!({ "ok": false, "error": { "code": "internal", "message": "The app didn't start. Try again in a moment." } })
}

/// Tell the app something that needs no answer (membership events). Only if it's running or can
/// start: events for an app that can't run are dropped (it learns the state from places.get).
pub async fn tell(state: &Shared, app: &str, msg: Value) {
    match ensure(state, app).await {
        Ok(p) => p.send(msg),
        Err(e) => log(app, format!("couldn't tell the app {}: {e}", msg["op"])),
    }
}

/// Stop the app's server: `shutdown`, then 5 seconds to finish its writes, then it's killed.
pub async fn stop(app: &str) {
    stop_why(app, "stopped").await;
}

/// Stop it, remembering why (for admins).
async fn stop_why(app: &str, why: &str) {
    STOPPING.insert(app.to_string());
    let Some((_, p)) = RUNNING.remove(app) else { return };
    p.closing.store(true, Ordering::Relaxed);
    STOPPED.insert(app.to_string(), (now_ms(), why.to_string()));
    log(app, format!("stopping (shutdown): {why}"));
    p.send(json!({ "op": "shutdown" }));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while p.alive.load(Ordering::Relaxed) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if let Some(mut c) = p.child.lock().await.take() {
        if p.alive.load(Ordering::Relaxed) {
            log(app, "didn't exit within 5 s of shutdown: stopped");
        }
        let _ = c.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), c.wait()).await;
    }
    CRASHES.remove(app);
}

/// An admin's Stop (What's running): it stops now. An always-on app stays stopped until someone
/// opens it or an admin starts it again.
pub async fn admin_stop(state: &Shared, app: &str) {
    let lock = start_lock(app);
    let _g = lock.lock().await;
    if let Some((_, m)) = super::active(state, app).await {
        if always_on(&m) {
            HELD_OFF.insert(app.to_string());
        }
    }
    stop_why(app, "stopped by an admin").await;
}

/// An admin started it again (Start again): an always-on app is kept running again.
pub fn release(app: &str) {
    HELD_OFF.remove(app);
}

/// Does the manifest ask to keep running (`always_on`; a game's `server: "always_on"`)?
pub fn always_on(m: &Value) -> bool {
    m["always_on"].as_bool().unwrap_or(false) || m["server"].as_str() == Some("always_on")
}

/// Why an app keeps running, or when it stops: the admin's settings and the manifest.
pub struct Keep {
    /// kept running whatever happens (always on, outside quiet hours; or the admin's "keep running")
    pub kept: bool,
    /// it stops after this long with nobody in it (None: kept)
    pub idle_ms: Option<i64>,
    pub always_on: bool,
    pub quiet_now: bool,
}

pub fn keep_of(m: &Value, s: &super::storage::AppSettings) -> Keep {
    let always = always_on(m);
    let quiet_now = s.quiet_hours.as_ref().map(|q| q.inside(now_ms())).unwrap_or(false);
    let idle_ms = match s.idle_stop_s {
        Some(0) => None,
        Some(n) => Some(n.max(1) * 1000),
        None if always && !quiet_now => None,
        None => Some(default_idle_ms()),
    };
    Keep { kept: idle_ms.is_none(), idle_ms, always_on: always, quiet_now }
}

/// Every app's program, for What's running: (app, process).
pub fn running() -> Vec<(String, Arc<AppProc>)> {
    let mut v: Vec<(String, Arc<AppProc>)> = RUNNING.iter().filter(|p| p.alive.load(Ordering::Relaxed)).map(|p| (p.key().clone(), p.clone())).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

impl AppProc {
    pub fn is_ready(&self) -> bool {
        *self.ready.borrow()
    }

    /// When it stops for being idle: the last time anyone or anything used it, plus the idle time.
    pub fn idle_from(&self) -> i64 {
        let used = LAST_USE.get(&self.app).map(|t| *t).unwrap_or(0);
        self.started_at.max(used).max(self.last_work.load(Ordering::Relaxed))
    }
}

/// Apps with nobody in them for their idle time stop; always-on apps start (after a restart,
/// after quiet hours). Checked every 15 seconds.
pub fn start_idle_stops(state: Shared) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(idle_tick_ms())).await;
            idle_sweep(&state).await;
        }
    });
}

pub async fn idle_sweep(state: &Shared) {
    if crate::features::kind_off("app").is_some() {
        return; // (none are running, and always-on ones stay stopped until apps are back on)
    }
    for app in super::installed_ids(state).await {
        let Some((_, m)) = super::active(state, &app).await else { continue };
        let s = super::storage::settings(state, &app).await;
        let keep = keep_of(&m, &s);
        let p = RUNNING.get(&app).map(|p| p.clone()).filter(|p| p.alive.load(Ordering::Relaxed));
        match (p, keep.idle_ms) {
            (None, None) => {
                if !HELD_OFF.contains(&app) && !gave_up(&app) && !STARTING.get(&app).map(|l| l.try_lock().is_err()).unwrap_or(false) {
                    let (st, a) = (state.clone(), app.clone());
                    tokio::spawn(async move {
                        if let Err(e) = ensure(&st, &a).await {
                            log(&a, format!("always on, but didn't start: {e}"));
                        }
                    });
                }
            }
            (Some(p), Some(idle)) => {
                if idle_now(&app, &p, idle) {
                    let lock = start_lock(&app);
                    let Ok(_g) = lock.try_lock() else { continue };
                    // still idle, and nothing can reach it from here on
                    p.closing.store(true, Ordering::Relaxed);
                    if !idle_now(&app, &p, idle) {
                        p.closing.store(false, Ordering::Relaxed);
                        continue;
                    }
                    let mins = idle as f64 / 60_000.0;
                    let words = if idle % 60_000 == 0 { format!("{} minute{}", mins as i64, if mins as i64 == 1 { "" } else { "s" }) } else { format!("{} seconds", idle / 1000) };
                    stop_why(&app, &format!("nobody used it for {words}")).await;
                }
            }
            _ => {}
        }
    }
}

fn idle_now(app: &str, p: &AppProc, idle: i64) -> bool {
    p.waiting() == 0 && !p.is_busy() && people_in(app).is_empty() && now_ms() - p.idle_from() >= idle
}

/// Every app's server stops (Llamble is shutting down).
pub async fn stop_all() {
    let ids: Vec<String> = RUNNING.iter().map(|r| r.key().clone()).collect();
    futures::future::join_all(ids.iter().map(|i| stop(i))).await;
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::storage::{AppSettings, QuietHours};

    #[test]
    fn when_apps_keep_running() {
        let plain = json!({ "id": "t.a" });
        let always = json!({ "id": "t.b", "always_on": true });
        let game = json!({ "id": "t.c", "server": "always_on" });
        assert!(!always_on(&plain) && always_on(&always) && always_on(&game));
        let def = AppSettings::default();
        // an ordinary app stops after the default idle time; an always-on one keeps running
        let k = keep_of(&plain, &def);
        assert!(!k.kept && k.idle_ms == Some(default_idle_ms()));
        assert!(keep_of(&always, &def).kept && keep_of(&always, &def).idle_ms.is_none());
        // the admin's idle stop applies to always-on apps too; "keep running" to any app
        let five = AppSettings { idle_stop_s: Some(300), ..Default::default() };
        assert_eq!(keep_of(&always, &five).idle_ms, Some(300_000));
        let never = AppSettings { idle_stop_s: Some(0), ..Default::default() };
        assert!(keep_of(&plain, &never).kept);
        // quiet hours all day: an always-on app stops when idle, like any other
        let quiet = AppSettings { quiet_hours: Some(QuietHours { start: "00:00".into(), end: "23:59".into(), utc_offset_min: 0 }), ..Default::default() };
        let q = keep_of(&always, &quiet);
        let inside = quiet.quiet_hours.as_ref().unwrap().inside(now_ms());
        assert_eq!(q.kept, !inside);
        assert_eq!(q.quiet_now, inside);
    }
}
