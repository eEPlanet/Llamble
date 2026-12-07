//! App servers (APP_PROTOCOL section 3). One process per installed app, started in its package
//! folder with an empty environment, one argument (`--llamble-app`) and no network; JSON lines
//! on stdin/stdout. Llamble sends `hello` (with the app's own data folder), waits for `ready`,
//! then sends requests, membership events and storage ops; the app answers with `reply`, and
//! sends `push`, `call` (services) and `log`. A server that stops on its own is started again
//! (waiting longer each time; after 5 crashes in 5 minutes it waits for an admin). Updates and
//! removals send `shutdown` and give it 5 seconds.

use super::{data_dir, package_dir, storage_kinds, PROTOCOL};
use crate::error::now_ms;
use crate::state::Shared;
use dashmap::{DashMap, DashSet};
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
        Some(p) if p.alive.load(Ordering::Relaxed) && *p.ready.borrow() => json!({ "state": "running", "version": p.version, "since": p.started_at, "pid": p.pid, "network_blocked": p.netns, "crashes": crashes }),
        Some(p) if p.alive.load(Ordering::Relaxed) => json!({ "state": "starting", "version": p.version }),
        _ if gave_up(app) => json!({ "state": "crashed", "crashes": crashes }),
        _ => json!({ "state": "stopped", "crashes": crashes }),
    }
}

fn gave_up(app: &str) -> bool {
    let now = now_ms();
    CRASHES.get(app).map(|c| c.iter().filter(|t| now - **t < 5 * 60_000).count() >= 5).unwrap_or(false)
}

/// The app's running server, started if needed (waits for `ready`).
pub async fn ensure(state: &Shared, app: &str) -> Result<Arc<AppProc>, String> {
    if let Some(p) = RUNNING.get(app).map(|p| p.clone()) {
        if p.alive.load(Ordering::Relaxed) {
            return wait_ready(p).await;
        }
    }
    let lock = STARTING.entry(app.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))).clone();
    let _g = lock.lock().await;
    if let Some(p) = RUNNING.get(app).map(|p| p.clone()) {
        if p.alive.load(Ordering::Relaxed) {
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

async fn wait_ready(p: Arc<AppProc>) -> Result<Arc<AppProc>, String> {
    let mut rx = p.ready.clone();
    let ok = tokio::time::timeout(Duration::from_secs(ready_secs()), rx.wait_for(|r| *r)).await;
    match ok {
        Ok(Ok(_)) if p.alive.load(Ordering::Relaxed) => Ok(p),
        _ if !p.alive.load(Ordering::Relaxed) => Err("The app's server stopped while starting.".into()),
        _ => Err("The app's server didn't start in time.".into()),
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
    // app servers never open network connections (they ask Llamble: web.lookup)
    let (mut child, netns) = crate::games::rt::spawn_isolated(make).map_err(|e| format!("couldn't start the app's server: {e}"))?;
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
    });
    RUNNING.insert(app.to_string(), p.clone());
    STOPPING.remove(app);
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

impl AppProc {
    pub fn send(&self, msg: Value) {
        let _ = self.tx.send(format!("{msg}\n"));
    }

    /// Send a message that the app answers with `reply` (a request or a storage op).
    pub async fn ask(&self, mut msg: Value, secs: u64) -> Value {
        let id = format!("l{}", self.next.fetch_add(1, Ordering::Relaxed));
        msg["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        if self.tx.send(format!("{msg}\n")).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return json!({ "ok": false, "error": { "code": "internal", "message": "The app isn't running." } });
        }
        match tokio::time::timeout(Duration::from_secs(secs), rx).await {
            Ok(Ok(v)) => v,
            _ => {
                self.pending.lock().unwrap().remove(&id);
                json!({ "ok": false, "error": { "code": "internal", "message": "The app didn't answer." } })
            }
        }
    }
}

/// Ask the app (starting it if needed); a failure to start is an error reply.
pub async fn ask(state: &Shared, app: &str, msg: Value, secs: u64) -> Value {
    match ensure(state, app).await {
        Ok(p) => p.ask(msg, secs).await,
        Err(e) => json!({ "ok": false, "error": { "code": "internal", "message": e } }),
    }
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
    STOPPING.insert(app.to_string());
    let Some((_, p)) = RUNNING.remove(app) else { return };
    log(app, "stopping (shutdown)");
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

/// Every app's server stops (Llamble is shutting down).
pub async fn stop_all() {
    let ids: Vec<String> = RUNNING.iter().map(|r| r.key().clone()).collect();
    futures::future::join_all(ids.iter().map(|i| stop(i))).await;
}

