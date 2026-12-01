//! Referee processes (protocol referee-jsonl/1). One process per installed package version
//! runs every table of that package. Requests and responses are JSON lines on stdin/stdout;
//! the process keeps no files and the server stores what it needs.
//!
//! The process starts with an empty environment, in its own package folder, and is killed
//! when the server drops it. (Tighter limits, like its own user and no network, are for the
//! container setup; see the games doc.)

use crate::state::Shared;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{oneshot, Mutex};

pub struct Referee {
    stdin: Mutex<ChildStdin>,
    pending: Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next: AtomicU64,
    _child: Mutex<Child>,
    alive: Arc<std::sync::atomic::AtomicBool>,
    pid: Option<u32>,
    /// open tables (an idle referee with none stops)
    tables: std::sync::Mutex<std::collections::HashSet<String>>,
    last_used: std::sync::atomic::AtomicI64,
    idle_s: i64,
    /// started with no network
    netns: bool,
}

/// package key ("id@version") -> running referee
static RUNNING: Lazy<DashMap<String, Arc<Referee>>> = Lazy::new(Default::default);
/// referee events (no id), for the lobbies: (package, version, event)
pub type Event = (String, String, Value);
pub static EVENTS: Lazy<(tokio::sync::mpsc::UnboundedSender<Event>, std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Event>>>)> = Lazy::new(|| {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (tx, std::sync::Mutex::new(Some(rx)))
});
/// only one start at a time per package
static STARTING: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

pub fn key(id: &str, version: &str) -> String {
    format!("{id}@{version}")
}

/// The referee for a package, started if needed.
pub async fn get(state: &Shared, id: &str, version: &str) -> Result<Arc<Referee>, String> {
    let k = key(id, version);
    if let Some(r) = RUNNING.get(&k) {
        if r.alive.load(Ordering::Relaxed) {
            return Ok(r.clone());
        }
    }
    if super::rt::disabled(id) {
        return Err("This game's server is stopped. An admin can turn it back on in Settings → Games.".into());
    }
    let _g = STARTING.lock().await;
    if let Some(r) = RUNNING.get(&k) {
        if r.alive.load(Ordering::Relaxed) {
            return Ok(r.clone());
        }
    }
    let dir = super::package_dir(state, id, version);
    let manifest = super::manifest_of(state, id, version).await.ok_or("the game isn't installed")?;
    let rel = manifest["server"]["builds"][super::platform_key()].as_str().ok_or("this game has no referee for this server")?.to_string();
    let bin: PathBuf = dir.join("files").join(&rel);
    if !bin.starts_with(dir.join("files")) || !bin.exists() {
        return Err("the game's referee is missing".into());
    }
    let make = || {
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.env_clear()
            .current_dir(&dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        cmd
    };
    let (mut child, netns) = super::rt::spawn_isolated(make).map_err(|e| format!("couldn't start the referee: {e}"))?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let pending: Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Value>>>> = Default::default();
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let pid = child.id();
    let r = Arc::new(Referee {
        stdin: Mutex::new(stdin), pending: pending.clone(), next: AtomicU64::new(1), _child: Mutex::new(child), alive: alive.clone(), pid,
        tables: Default::default(), last_used: std::sync::atomic::AtomicI64::new(crate::error::now_ms()), idle_s: super::rt::idle_s(&manifest["server"]),
        netns,
    });
    RUNNING.insert(k.clone(), r.clone());
    let pkg = (id.to_string(), version.to_string());
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if let Some(id) = v.get("id").and_then(|i| i.as_u64()) {
                let tx = pending.lock().unwrap().remove(&id);
                if let Some(tx) = tx {
                    let _ = tx.send(v);
                }
            } else if v.get("event").is_some() {
                // handled by the lobby's event task (it calls back into the referee)
                let _ = EVENTS.0.send((pkg.0.clone(), pkg.1.clone(), v));
            }
        }
        alive.store(false, Ordering::Relaxed);
        // anyone still waiting gets an error
        let left: Vec<_> = pending.lock().unwrap().drain().collect();
        for (_, tx) in left {
            let _ = tx.send(json!({"ok": false, "error": {"code": "referee_stopped", "message": "The game's referee stopped"}}));
        }
        tracing::warn!("referee {}@{} stopped", pkg.0, pkg.1);
    });
    Ok(r)
}

impl Referee {
    /// One request; the response (with "ok").
    pub async fn call(&self, req: Value) -> Value {
        self.last_used.store(crate::error::now_ms(), Ordering::Relaxed);
        let op = req["op"].as_str().unwrap_or("").to_string();
        let table = req["table"].as_str().unwrap_or("").to_string();
        let resp = self.call_raw(req).await;
        match op.as_str() {
            "create" | "load" if resp["ok"].as_bool() == Some(true) => {
                self.tables.lock().unwrap().insert(table);
            }
            "close" => {
                self.tables.lock().unwrap().remove(&table);
            }
            _ => {}
        }
        self.last_used.store(crate::error::now_ms(), Ordering::Relaxed);
        resp
    }

    async fn call_raw(&self, mut req: Value) -> Value {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        req["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let line = format!("{}\n", req);
        {
            let mut w = self.stdin.lock().await;
            if w.write_all(line.as_bytes()).await.is_err() || w.flush().await.is_err() {
                self.pending.lock().unwrap().remove(&id);
                return json!({"ok": false, "error": {"code": "referee_stopped", "message": "The game's referee isn't running"}});
            }
        }
        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(Ok(v)) => v,
            _ => {
                self.pending.lock().unwrap().remove(&id);
                json!({"ok": false, "error": {"code": "timeout", "message": "The game's referee didn't answer"}})
            }
        }
    }
}

/// Stop a package's referee (uninstall).
pub fn stop(id: &str, version: &str) {
    RUNNING.remove(&key(id, version));
}

/// Stop every version's referee of a package (an admin's switch).
pub fn stop_package(id: &str) {
    let prefix = format!("{id}@");
    RUNNING.retain(|k, _| !k.starts_with(&prefix));
}

/// Running referees, for admins: (package, version, pid, open tables).
pub fn running() -> Vec<(String, String, Option<u32>, usize, bool)> {
    RUNNING
        .iter()
        .filter(|r| r.alive.load(Ordering::Relaxed))
        .map(|r| {
            let (id, v) = r.key().rsplit_once('@').unwrap_or((r.key(), ""));
            (id.to_string(), v.to_string(), r.pid, r.tables.lock().unwrap().len(), r.netns)
        })
        .collect()
}

/// Referees with no tables for their idle time stop (the next game starts them again).
pub async fn idle_sweep(_state: &Shared) {
    let now = crate::error::now_ms();
    RUNNING.retain(|k, r| {
        let idle = r.tables.lock().unwrap().is_empty() && now - r.last_used.load(Ordering::Relaxed) >= r.idle_s * 1000;
        if idle {
            tracing::info!("referee {k} idle: stopping");
        }
        !idle
    });
}
