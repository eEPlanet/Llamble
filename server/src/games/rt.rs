//! Real-time games (protocol llamble-rt/1): a package's dedicated game server.
//!
//! The instance runs the package's server build as a child process (empty environment, the
//! package's files folder as working directory, JSON lines on stdin/stdout, stderr kept for
//! admins). One process holds up to `matches_per_process` matches; a second one starts when
//! it's full. Processes start when a lobby opens (`warm: "on_lobby"`) or at Start, and stop
//! after `idle_shutdown_s` with no matches (and no open lobby keeping them warm).
//!
//! Players reach their match over the gateway (`game_rt`), never through the lobby calls.
//! Every member of a lobby with a match is a connection ("conn": an opaque id, one per member
//! per match, the same after a reconnect). The instance enforces the rates and sizes, slots
//! (a conn only sends for its own slot; spectators can't send), the spectator delay, and gives
//! away players nothing until they're back (then a full snap first).
//!
//! If a process dies, its matches end with `{"aborted": "server_stopped"}`. Three crashes in
//! ten minutes stop the package's server until an admin turns it back on.

use super::{game_of, package_dir, platform_key};
use crate::error::now_ms;
use crate::state::{AuthUser, Shared};
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot};

pub const PROTOCOL: &str = "llamble-rt/1";
const HELLO_S: u64 = 15;
const CALL_S: u64 = 10;
const STDERR_LINES: usize = 200;
const HZ_MAX: u32 = 30;
const INPUT_MAX: usize = 2 * 1024;
const SEND_MAX: usize = 8 * 1024;
const SEND_HZ: u32 = 10;
const SNAP_MAX: usize = 16 * 1024;
const MSG_MAX: usize = 16 * 1024;
const MSG_HZ: f64 = 30.0;
const OUTCOME_MAX: usize = 32 * 1024;
const CRASH_WINDOW_MS: i64 = 10 * 60 * 1000;
const CRASH_LIMIT: usize = 3;
/// spectator messages held for the delay, per match (the oldest go first past this)
const DELAY_BUF: usize = 20_000;
/// abuse: this many dropped messages in one second gets a warning (rate_limited) ...
const WARN_DROPS: u32 = 10;
/// ... and this many more within WARN_MS after it a kick
const KICK_DROPS: u32 = 30;
const WARN_MS: i64 = 30_000;

// ---------------------------------------------------------------- the manifest

/// A real-time game's settings, from its package's manifest.
#[derive(Clone, Debug)]
pub struct Conf {
    pub input_hz: u32,
    pub snap_hz: u32,
    pub max_conns: usize,
    pub per_process: usize,
    pub warm_on_lobby: bool,
    pub lobby_world: bool,
    pub join_in_progress: bool,
}

pub fn is_dedicated(m: &Value) -> bool {
    m["server"]["type"].as_str() == Some("dedicated")
}

/// The game's real-time settings, if its package runs a dedicated server.
pub fn conf_for(m: &Value, game: &str) -> Option<Conf> {
    if !is_dedicated(m) {
        return None;
    }
    let s = &m["server"];
    let g = game_of(m, game).cloned().unwrap_or(Value::Null);
    let hz = |v: &Value| v.as_u64().map(|x| x as u32).unwrap_or(HZ_MAX).clamp(1, HZ_MAX);
    let warm_on_lobby = s["warm"].as_str() == Some("on_lobby");
    Some(Conf {
        input_hz: hz(&s["rt"]["input_hz"]),
        snap_hz: hz(&s["rt"]["snap_hz"]),
        max_conns: s["rt"]["max_conns_per_match"].as_u64().unwrap_or(64).clamp(1, 1000) as usize,
        per_process: s["matches_per_process"].as_u64().unwrap_or(8).clamp(1, 1000) as usize,
        warm_on_lobby,
        // a pre-game world needs the process running while the lobby is open
        lobby_world: g["lobby_world"].as_bool().unwrap_or(false) && warm_on_lobby,
        join_in_progress: g["join_in_progress"].as_bool().unwrap_or(false),
    })
}

/// How long a game server (or referee) may sit with nothing to do (tests shorten it with
/// LLAMBLE_GAME_IDLE_S).
pub fn idle_s(m: &Value) -> i64 {
    if let Some(v) = std::env::var("LLAMBLE_GAME_IDLE_S").ok().and_then(|v| v.parse::<i64>().ok()) {
        return v.max(1);
    }
    m["server"]["idle_shutdown_s"].as_i64().unwrap_or(60).clamp(10, 600)
}

pub fn key(id: &str, version: &str) -> String {
    format!("{id}@{version}")
}

// ---------------------------------------------------------------- processes

pub struct Proc {
    pub n: u64,
    pub package: String,
    pub version: String,
    tx: mpsc::UnboundedSender<String>,
    pending: Arc<StdMutex<HashMap<u64, oneshot::Sender<Value>>>>,
    next: AtomicU64,
    child: StdMutex<Option<Child>>,
    pub pid: Option<u32>,
    alive: Arc<AtomicBool>,
    stopping: AtomicBool,
    pub started: i64,
    stderr: Arc<StdMutex<VecDeque<String>>>,
    matches: StdMutex<HashSet<String>>,
    idle_since: StdMutex<i64>,
    cap: usize,
    idle_s: i64,
    engine: StdMutex<String>,
}

impl Proc {
    fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed) && !self.stopping.load(Ordering::Relaxed)
    }

    fn write(&self, v: &Value) -> bool {
        self.tx.send(format!("{v}\n")).is_ok()
    }

    /// A request whose answer nobody waits for (a refusal is noted for admins).
    fn fire(&self, mut req: Value) {
        req["id"] = json!(self.next.fetch_add(1, Ordering::Relaxed));
        self.write(&req);
    }

    /// One-way lines (input, msg).
    fn oneway(&self, v: &Value) {
        self.write(v);
    }

    async fn call(&self, mut req: Value, secs: u64) -> Value {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        req["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        if !self.write(&req) {
            self.pending.lock().unwrap().remove(&id);
            return json!({"ok": false, "error": {"code": "server_stopped", "message": "The game's server isn't running"}});
        }
        match tokio::time::timeout(Duration::from_secs(secs), rx).await {
            Ok(Ok(v)) => v,
            _ => {
                self.pending.lock().unwrap().remove(&id);
                json!({"ok": false, "error": {"code": "timeout", "message": "The game's server didn't answer"}})
            }
        }
    }

    /// A line for admins, next to the server's own stderr.
    fn note(&self, s: String) {
        push_line(&self.stderr, format!("[llamble] {s}"));
    }

    fn kill(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.start_kill();
        }
    }

    /// Ask it to finish up; kill it 5 s later if it hasn't.
    fn shutdown(self: &Arc<Self>) {
        if self.stopping.swap(true, Ordering::Relaxed) {
            return;
        }
        self.fire(json!({ "op": "shutdown" }));
        let p = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            p.kill();
        });
    }

    fn tail(&self, n: usize) -> Vec<String> {
        let s = self.stderr.lock().unwrap();
        s.iter().skip(s.len().saturating_sub(n)).cloned().collect()
    }
}

fn push_line(buf: &StdMutex<VecDeque<String>>, line: String) {
    let mut b = buf.lock().unwrap();
    b.push_back(line.chars().take(2000).collect());
    while b.len() > STDERR_LINES {
        b.pop_front();
    }
}

static PROCS: Lazy<DashMap<u64, Arc<Proc>>> = Lazy::new(Default::default);
static NEXT_PROC: AtomicU64 = AtomicU64::new(1);
static STARTING: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));
/// packages whose servers an admin (or three crashes) stopped: package -> (when, why)
static DISABLED: Lazy<DashMap<String, (i64, String)>> = Lazy::new(Default::default);
/// recent crashes per package
static CRASHES: Lazy<DashMap<String, Vec<i64>>> = Lazy::new(Default::default);
/// the last crash per package: (when, the stderr tail then)
static LAST_CRASH: Lazy<DashMap<String, (i64, Vec<String>)>> = Lazy::new(Default::default);
/// open lobbies keeping a package version's server warm
static HOLDS: Lazy<DashMap<String, usize>> = Lazy::new(Default::default);

/// What the lobbies hear from game servers.
pub enum Ev {
    Ended { m: String, outcome: Value },
    Status { m: String, status: Value },
    Highlight { m: String, slot: Option<usize>, kind: String, weight: Option<f64> },
    /// the process stopped (crash, admin, uninstall)
    Aborted { m: String },
    /// a conn sent too much: out of the lobby
    Kick { m: String, user: String },
}

pub static EVENTS: Lazy<(mpsc::UnboundedSender<Ev>, StdMutex<Option<mpsc::UnboundedReceiver<Ev>>>)> = Lazy::new(|| {
    let (tx, rx) = mpsc::unbounded_channel();
    (tx, StdMutex::new(Some(rx)))
});

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS game_server_off (
    package_id TEXT PRIMARY KEY,
    at INTEGER NOT NULL,
    reason TEXT NOT NULL
);
"#,
    )
    .execute(&state.db)
    .await;
    let rows: Vec<(String, i64, String)> = sqlx::query_as("SELECT package_id, at, reason FROM game_server_off").fetch_all(&state.db).await.unwrap_or_default();
    for (p, at, why) in rows {
        DISABLED.insert(p, (at, why));
    }
    let st = state.clone();
    tokio::spawn(async move { ticker(st).await });
}

pub fn disabled(package: &str) -> bool {
    DISABLED.contains_key(package)
}

fn off_err() -> (String, String) {
    ("server_off".into(), "This game's server is stopped. An admin can turn it back on in Settings → Games.".into())
}

async fn disable(state: &Shared, package: &str, why: &str) {
    let now = now_ms();
    DISABLED.insert(package.to_string(), (now, why.to_string()));
    let _ = sqlx::query("INSERT OR REPLACE INTO game_server_off (package_id, at, reason) VALUES (?, ?, ?)").bind(package).bind(now).bind(why).execute(&state.db).await;
}

async fn enable(state: &Shared, package: &str) {
    DISABLED.remove(package);
    CRASHES.remove(package);
    let _ = sqlx::query("DELETE FROM game_server_off WHERE package_id = ?").bind(package).execute(&state.db).await;
}

/// A running process for the package version: one with room for a match when `room`, else
/// any. Starts one if needed.
pub async fn proc_for(state: &Shared, package: &str, version: &str, room: bool) -> Result<Arc<Proc>, (String, String)> {
    if disabled(package) {
        return Err(off_err());
    }
    let find = || {
        PROCS
            .iter()
            .filter(|p| p.package == package && p.version == version && p.alive())
            .filter(|p| !room || p.matches.lock().unwrap().len() < p.cap)
            .map(|p| p.clone())
            .next()
    };
    if let Some(p) = find() {
        return Ok(p);
    }
    let _g = STARTING.lock().await;
    if let Some(p) = find() {
        return Ok(p);
    }
    spawn(state, package, version).await.map_err(|e| ("server".to_string(), e))
}

async fn spawn(state: &Shared, package: &str, version: &str) -> Result<Arc<Proc>, String> {
    let m = super::manifest_of(state, package, version).await.ok_or("the game isn't installed")?;
    if m["server"]["protocol"].as_str().unwrap_or(PROTOCOL) != PROTOCOL {
        return Err("this game's server speaks a protocol this Llamble doesn't know".into());
    }
    let dir = package_dir(state, package, version).join("files");
    let rel = m["server"]["builds"][platform_key()].as_str().ok_or("this game has no server for this computer")?.to_string();
    let bin: PathBuf = dir.join(&rel);
    if rel.contains("..") || !bin.starts_with(&dir) || !bin.exists() {
        return Err("the game's server is missing".into());
    }
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.env_clear()
        .current_dir(&dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("couldn't start the game's server: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take().ok_or("no stderr")?;
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let n = NEXT_PROC.fetch_add(1, Ordering::Relaxed);
    let p = Arc::new(Proc {
        n,
        package: package.to_string(),
        version: version.to_string(),
        tx,
        pending: Default::default(),
        next: AtomicU64::new(1),
        pid: child.id(),
        child: StdMutex::new(Some(child)),
        alive: Arc::new(AtomicBool::new(true)),
        stopping: AtomicBool::new(false),
        started: now_ms(),
        stderr: Default::default(),
        matches: Default::default(),
        idle_since: StdMutex::new(now_ms()),
        cap: conf_for(&m, "").map(|c| c.per_process).unwrap_or(8),
        idle_s: idle_s(&m),
        engine: StdMutex::new(String::new()),
    });
    // writer: lines in order, never blocking the caller
    tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    // stderr: the last lines, for admins
    {
        let buf = p.stderr.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                push_line(&buf, line);
            }
        });
    }
    // stdout: answers and events
    {
        let p2 = p.clone();
        let st = state.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    p2.note("a line on stdout that isn't JSON (logs go to stderr)".into());
                    continue;
                };
                if let Some(id) = v.get("id").and_then(|i| i.as_u64()) {
                    let tx = p2.pending.lock().unwrap().remove(&id);
                    match tx {
                        Some(tx) => {
                            let _ = tx.send(v);
                        }
                        None if v["ok"].as_bool() == Some(false) => p2.note(format!("refused: {}", v["error"])),
                        None => {}
                    }
                } else if v.get("event").is_some() {
                    on_event(&st, &p2, &v);
                }
            }
            stopped(&st, &p2).await;
        });
    }
    PROCS.insert(n, p.clone());
    let hello = p.call(json!({ "op": "hello", "protocol": PROTOCOL }), HELLO_S).await;
    if hello["ok"].as_bool() != Some(true) || hello["protocol"].as_str().map(|x| x != PROTOCOL).unwrap_or(false) {
        p.note("no hello answer within 15 s".into());
        p.kill();
        PROCS.remove(&n);
        return Err("the game's server didn't start".into());
    }
    *p.engine.lock().unwrap() = hello["engine"].as_str().unwrap_or("").chars().take(60).collect();
    tracing::info!("game server {}@{} #{} started", package, version, n);
    Ok(p)
}

/// The process is gone: its matches end; a crash counts toward stopping the package's server.
async fn stopped(state: &Shared, p: &Arc<Proc>) {
    p.alive.store(false, Ordering::Relaxed);
    let left: Vec<_> = p.pending.lock().unwrap().drain().collect();
    for (_, tx) in left {
        let _ = tx.send(json!({"ok": false, "error": {"code": "server_stopped", "message": "The game's server stopped"}}));
    }
    let crashed = !p.stopping.load(Ordering::Relaxed);
    // give stderr a moment to catch up
    tokio::time::sleep(Duration::from_millis(100)).await;
    PROCS.remove(&p.n);
    let ms: Vec<String> = p.matches.lock().unwrap().drain().collect();
    for m in ms {
        if forget(&m).is_some() {
            let _ = EVENTS.0.send(Ev::Aborted { m });
        }
    }
    if crashed {
        tracing::warn!("game server {}@{} #{} crashed", p.package, p.version, p.n);
        let now = now_ms();
        LAST_CRASH.insert(p.package.clone(), (now, p.tail(40)));
        let n = {
            let mut c = CRASHES.entry(p.package.clone()).or_default();
            c.retain(|t| now - *t < CRASH_WINDOW_MS);
            c.push(now);
            c.len()
        };
        if n >= CRASH_LIMIT && !disabled(&p.package) {
            disable(state, &p.package, "It stopped unexpectedly 3 times in 10 minutes").await;
            stop_package(&p.package);
        }
    }
}

/// Keep the package version's server running while a lobby is open (warm: on_lobby).
pub fn hold(state: &Shared, package: &str, version: &str) {
    *HOLDS.entry(key(package, version)).or_default() += 1;
    let (st, p, v) = (state.clone(), package.to_string(), version.to_string());
    tokio::spawn(async move {
        if let Err((_, e)) = proc_for(&st, &p, &v, false).await {
            tracing::warn!("game server for {p} didn't warm up: {e}");
        }
    });
}

pub fn unhold(package: &str, version: &str) {
    let k = key(package, version);
    if let Some(mut h) = HOLDS.get_mut(&k) {
        *h = h.saturating_sub(1);
    }
    for p in PROCS.iter().filter(|p| p.package == package && p.version == version) {
        *p.idle_since.lock().unwrap() = now_ms();
    }
}

/// Stop every server of a package (uninstall, admin): their matches are aborted.
pub fn stop_package(package: &str) {
    for p in PROCS.iter().filter(|p| p.package == package) {
        p.kill();
    }
}

// ---------------------------------------------------------------- matches

struct Bucket {
    tokens: f64,
    cap: f64,
    rate: f64,
    last: i64,
}

impl Bucket {
    fn new(rate: f64, cap: f64) -> Self {
        Bucket { tokens: cap, cap, rate, last: now_ms() }
    }
    fn take(&mut self, now: i64) -> bool {
        self.tokens = (self.tokens + (now - self.last) as f64 * self.rate / 1000.0).min(self.cap);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct Conn {
    user: String,
    name: String,
    slot: Option<usize>,
    /// joined and not away: gets snaps and messages
    live: bool,
    /// non-full snaps wait for a full one after every join
    needs_full: bool,
    snap: Bucket,
    last_input: i64,
    pending: Option<Value>,
    win_start: i64,
    win_inputs: u32,
    win_sends: u32,
    win_drops: u32,
    warned_at: Option<i64>,
    drops_since_warn: u32,
    told_watching: bool,
}

struct Match {
    package: String,
    proc: u64,
    conns: HashMap<String, Conn>,
    by_user: HashMap<String, String>,
    input_hz: u32,
    snap_hz: u32,
    max_conns: usize,
    delay_ms: i64,
    delayed: VecDeque<(i64, String, Value)>,
    msgs: Bucket,
}

static MATCHES: Lazy<DashMap<String, Match>> = Lazy::new(Default::default);
/// user -> their match (one lobby at a time, so one match)
static USER_MATCH: Lazy<DashMap<String, String>> = Lazy::new(Default::default);

fn conn_id() -> String {
    let b: [u8; 12] = rand::random();
    format!("c{}", hex::encode(b))
}

/// Start a match on a process. `phase: Some("lobby")` for a pre-game world.
#[allow(clippy::too_many_arguments)]
pub async fn create(p: &Arc<Proc>, mid: &str, conf: &Conf, game: &str, options: Value, settings: Value, slots: Value, phase: Option<&str>) -> Result<(), (String, String)> {
    MATCHES.insert(
        mid.to_string(),
        Match {
            package: p.package.clone(),
            proc: p.n,
            conns: HashMap::new(),
            by_user: HashMap::new(),
            input_hz: conf.input_hz,
            snap_hz: conf.snap_hz,
            max_conns: conf.max_conns,
            delay_ms: settings["delay_s"].as_i64().unwrap_or(0) * 1000,
            delayed: VecDeque::new(),
            msgs: Bucket::new(MSG_HZ, MSG_HZ),
        },
    );
    p.matches.lock().unwrap().insert(mid.to_string());
    let seed: u32 = rand::random();
    let mut req = json!({ "op": "create", "match": mid, "game": game, "options": options, "settings": settings, "seed": seed, "slots": slots });
    if let Some(ph) = phase {
        req["phase"] = json!(ph);
    }
    let resp = p.call(req, CALL_S).await;
    if resp["ok"].as_bool() != Some(true) {
        forget(mid);
        return Err((resp["error"]["code"].as_str().unwrap_or("server").to_string(), resp["error"]["message"].as_str().unwrap_or("The game couldn't start").to_string()));
    }
    Ok(())
}

/// The pre-game world's match starts playing (Start and Rematch).
pub async fn begin(mid: &str, slots: Value) -> Result<(), (String, String)> {
    let p = MATCHES.get(mid).and_then(|m| PROCS.get(&m.proc).map(|p| p.clone())).ok_or(("server_stopped".to_string(), "The game's server stopped".to_string()))?;
    let resp = p.call(json!({ "op": "begin", "match": mid, "slots": slots }), CALL_S).await;
    if resp["ok"].as_bool() != Some(true) {
        return Err((resp["error"]["code"].as_str().unwrap_or("server").to_string(), resp["error"]["message"].as_str().unwrap_or("The game couldn't start").to_string()));
    }
    Ok(())
}

pub fn exists(mid: &str) -> bool {
    MATCHES.contains_key(mid)
}

/// Out of the tables (no message to the process).
fn forget(mid: &str) -> Option<u64> {
    let (_, m) = MATCHES.remove(mid)?;
    for u in m.by_user.keys() {
        USER_MATCH.remove_if(u, |_, v| v == mid);
    }
    if let Some(p) = PROCS.get(&m.proc) {
        let mut ms = p.matches.lock().unwrap();
        ms.remove(mid);
        if ms.is_empty() {
            *p.idle_since.lock().unwrap() = now_ms();
        }
    }
    Some(m.proc)
}

/// Free a match (lobby gone, or a new one replaces it).
pub fn close(mid: &str) {
    if let Some(n) = forget(mid) {
        if let Some(p) = PROCS.get(&n) {
            p.fire(json!({ "op": "close", "match": mid }));
        }
    }
}

/// A member's conn in the match (for highlights: conn -> slot).
pub fn slot_of(mid: &str, conn: &str) -> Option<usize> {
    MATCHES.get(mid).and_then(|m| m.conns.get(conn).and_then(|c| c.slot))
}

/// Make the match's conns match the lobby: `(user, name, slot, away)` for every person in
/// it. New people join, people gone leave, away people leave with "away" and join again on
/// return (the same conn). `freeze`: between matches, slots stay as they were (newcomers watch).
pub fn sync(mid: &str, delay_s: i64, want: &[(String, String, Option<usize>, bool)], freeze: bool) {
    let Some(mut m) = MATCHES.get_mut(mid) else { return };
    let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return };
    m.delay_ms = delay_s * 1000;
    let now = now_ms();
    // gone
    let gone: Vec<String> = m.by_user.keys().filter(|u| !want.iter().any(|w| &w.0 == *u)).cloned().collect();
    for u in gone {
        if let Some(c) = m.by_user.remove(&u) {
            if let Some(conn) = m.conns.remove(&c) {
                if conn.live {
                    p.fire(json!({ "op": "leave", "match": mid, "conn": c, "reason": "left" }));
                }
            }
        }
        USER_MATCH.remove_if(&u, |_, v| v == mid);
    }
    for (user, name, slot, away) in want {
        let snap_hz = m.snap_hz as f64;
        let cid = match m.by_user.get(user) {
            Some(c) => c.clone(),
            None => {
                if m.conns.len() >= m.max_conns {
                    continue;
                }
                let c = conn_id();
                m.by_user.insert(user.clone(), c.clone());
                m.conns.insert(c.clone(), Conn {
                    user: user.clone(), name: name.clone(), slot: if freeze { None } else { *slot }, live: false, needs_full: true, snap: Bucket::new(snap_hz, (snap_hz / 2.0).max(2.0)),
                    last_input: 0, pending: None, win_start: now, win_inputs: 0, win_sends: 0, win_drops: 0, warned_at: None, drops_since_warn: 0, told_watching: false,
                });
                c
            }
        };
        USER_MATCH.insert(user.clone(), mid.to_string());
        let conn = m.conns.get_mut(&cid).unwrap();
        let slot: Option<usize> = if freeze { conn.slot } else { *slot };
        if conn.live && (*away || conn.slot != slot) {
            // away: nothing until they're back; a new slot: leave and join again
            p.fire(json!({ "op": "leave", "match": mid, "conn": cid, "reason": if *away { "away" } else { "left" } }));
            conn.live = false;
            conn.pending = None;
        }
        conn.slot = slot;
        if !conn.live && !*away {
            conn.live = true;
            conn.needs_full = true;
            p.fire(json!({ "op": "join", "match": mid, "conn": cid, "slot": slot, "name": name }));
        }
    }
}

/// A reloaded game: join again (the same conn), so the server sends a full snap.
pub fn rejoin(mid: &str, user: &str) {
    let Some(mut m) = MATCHES.get_mut(mid) else { return };
    let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return };
    let Some(c) = m.by_user.get(user).cloned() else { return };
    let Some(conn) = m.conns.get_mut(&c) else { return };
    if !conn.live {
        return;
    }
    p.fire(json!({ "op": "leave", "match": mid, "conn": c, "reason": "away" }));
    p.fire(json!({ "op": "join", "match": mid, "conn": c, "slot": conn.slot, "name": conn.name }));
    conn.needs_full = true;
    conn.pending = None;
}

/// One person out of the match now, with a reason (`kicked` by the host or a vote).
pub fn leave(mid: &str, user: &str, reason: &str) {
    let Some(mut m) = MATCHES.get_mut(mid) else { return };
    let Some(c) = m.by_user.remove(user) else { return };
    if let Some(conn) = m.conns.remove(&c) {
        if conn.live {
            if let Some(p) = PROCS.get(&m.proc) {
                p.fire(json!({ "op": "leave", "match": mid, "conn": c, "reason": reason }));
            }
        }
    }
    USER_MATCH.remove_if(user, |_, v| v == mid);
}

// ---------------------------------------------------------------- server -> players

fn send_rt(state: &Shared, uid: &str, package: &str, msg: &Value) {
    state.hub.send_user(uid, "GAME_RT", &json!({ "package": package, "msg": msg }));
}

fn targets(m: &Match, to: &Value) -> Vec<String> {
    match to {
        Value::String(s) if s == "all" => m.conns.keys().cloned().collect(),
        Value::String(s) if s == "players" => m.conns.iter().filter(|(_, c)| c.slot.is_some()).map(|(k, _)| k.clone()).collect(),
        Value::String(s) if s == "spectators" => m.conns.iter().filter(|(_, c)| c.slot.is_none()).map(|(k, _)| k.clone()).collect(),
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    }
}

fn on_event(state: &Shared, p: &Arc<Proc>, v: &Value) {
    let ev = v["event"].as_str().unwrap_or("");
    let mid = v["match"].as_str().unwrap_or("").to_string();
    // a process only speaks for its own matches
    let mine = MATCHES.get(&mid).map(|m| m.proc == p.n).unwrap_or(false);
    if !mine && ev != "error" {
        return;
    }
    match ev {
        "snap" => route(state, p, &mid, v, true),
        "msg" => route(state, p, &mid, v, false),
        "error" => {
            let Some(m) = MATCHES.get(&mid).filter(|m| m.proc == p.n) else { return };
            let msg = json!({
                "op": "error", "session": mid,
                "code": v["code"].as_str().unwrap_or("game").chars().take(64).collect::<String>(),
                "message": v["message"].as_str().unwrap_or("").chars().take(300).collect::<String>(),
            });
            let to: Vec<String> = match v["conn"].as_str() {
                Some(c) => vec![c.to_string()],
                None => targets(&m, &json!("players")),
            };
            for c in to {
                if let Some(conn) = m.conns.get(&c).filter(|c| c.live) {
                    send_rt(state, &conn.user, &m.package, &msg);
                }
            }
        }
        "ended" => {
            let outcome = v["outcome"].clone();
            if !outcome.is_object() || outcome.to_string().len() > OUTCOME_MAX {
                p.note(format!("an outcome for {mid} that isn't an object, or over 32 KB"));
                return;
            }
            let _ = EVENTS.0.send(Ev::Ended { m: mid, outcome });
        }
        "status" => {
            let _ = EVENTS.0.send(Ev::Status { m: mid, status: json!({ "line": v["line"], "fields": v["fields"] }) });
        }
        "highlight" => {
            let slot = v["conn"].as_str().and_then(|c| slot_of(&mid, c));
            let kind: String = v["kind"].as_str().unwrap_or("").chars().take(32).collect();
            if kind.is_empty() {
                return;
            }
            let weight = v["weight"].as_f64().filter(|w| w.is_finite()).map(|w| w.clamp(0.0, 10.0));
            let _ = EVENTS.0.send(Ev::Highlight { m: mid, slot, kind, weight });
        }
        other => p.note(format!("unknown event {}", other.chars().take(40).collect::<String>())),
    }
}

fn route(state: &Shared, p: &Arc<Proc>, mid: &str, v: &Value, snap: bool) {
    let Some(mut m) = MATCHES.get_mut(mid) else { return };
    let d = &v["d"];
    let size = d.to_string().len();
    let cap = if snap { SNAP_MAX } else { MSG_MAX };
    if size > cap {
        p.note(format!("{} for match {mid} dropped: {size} bytes is over the {} KB cap", if snap { "a snap" } else { "a message" }, cap / 1024));
        return;
    }
    let now = now_ms();
    if !snap && !m.msgs.take(now) {
        p.note(format!("a message for match {mid} dropped: over 30 a second"));
        return;
    }
    let full = snap && v["full"].as_bool() == Some(true);
    let msg = if snap {
        json!({ "op": "rt_snap", "session": mid, "tick": v["tick"], "d": d, "full": full })
    } else {
        json!({ "op": "rt_msg", "session": mid, "d": d })
    };
    let package = m.package.clone();
    let delay = m.delay_ms;
    let mut late = vec![];
    for c in targets(&m, &v["to"]) {
        let Some(conn) = m.conns.get_mut(&c) else { continue };
        if !conn.live {
            continue;
        }
        if snap {
            if full {
                conn.needs_full = false;
            } else if conn.needs_full || !conn.snap.take(now) {
                continue;
            }
        }
        if conn.slot.is_none() && delay > 0 {
            late.push((now + delay, conn.user.clone(), msg.clone()));
        } else {
            send_rt(state, &conn.user, &package, &msg);
        }
    }
    for x in late {
        if m.delayed.len() >= DELAY_BUF {
            m.delayed.pop_front();
        }
        m.delayed.push_back(x);
    }
}

// ---------------------------------------------------------------- players -> server

/// The gateway's `game_rt {package, msg}`: rt_input (latest wins) or rt_send (reliable).
pub async fn from_app(state: &Shared, auth: &AuthUser, v: &Value) {
    if !super::enabled(state) {
        return;
    }
    let package = v["package"].as_str().unwrap_or("");
    let msg = &v["msg"];
    let op = msg["op"].as_str().unwrap_or("");
    if op != "rt_input" && op != "rt_send" {
        return;
    }
    let Some(mid) = USER_MATCH.get(&auth.id).map(|x| x.clone()) else { return };
    let mut kick = None;
    {
        let Some(mut guard) = MATCHES.get_mut(&mid) else { return };
        let m = &mut *guard;
        if m.package != package {
            return;
        }
        if let Some(s) = msg["session"].as_str() {
            if s != mid {
                // an older game's message
                return;
            }
        }
        let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return };
        let Some(cid) = m.by_user.get(&auth.id).cloned() else { return };
        let (input_hz, pkg) = (m.input_hz, m.package.clone());
        let Some(conn) = m.conns.get_mut(&cid) else { return };
        if !conn.live {
            return;
        }
        let Some(slot) = conn.slot else {
            if !conn.told_watching {
                conn.told_watching = true;
                send_rt(state, &auth.id, &pkg, &json!({ "op": "error", "session": mid, "code": "watching", "message": "You're watching this game" }));
            }
            return;
        };
        if let Some(s) = msg.get("slot").filter(|s| !s.is_null()) {
            if s.as_u64() != Some(slot as u64) {
                send_rt(state, &auth.id, &pkg, &json!({ "op": "error", "session": mid, "code": "bad_slot", "message": "That isn't your slot" }));
                return;
            }
        }
        let now = now_ms();
        if now - conn.win_start >= 1000 {
            conn.win_start = now;
            conn.win_inputs = 0;
            conn.win_sends = 0;
            conn.win_drops = 0;
        }
        let d = &msg["d"];
        let size = d.to_string().len();
        let dropped = if op == "rt_input" {
            conn.win_inputs += 1;
            if size > INPUT_MAX || conn.win_inputs > 2 * input_hz {
                true
            } else {
                let line = json!({ "op": "input", "match": mid, "conn": cid, "seq": msg["seq"], "d": d });
                let every = 1000 / input_hz as i64;
                if conn.pending.is_none() && now - conn.last_input >= every {
                    conn.last_input = now;
                    p.oneway(&line);
                } else {
                    // latest wins: the flusher sends it when its turn comes
                    conn.pending = Some(line);
                }
                false
            }
        } else {
            conn.win_sends += 1;
            if size > SEND_MAX || conn.win_sends > SEND_HZ {
                true
            } else {
                p.oneway(&json!({ "op": "msg", "match": mid, "conn": cid, "d": d }));
                false
            }
        };
        if dropped {
            conn.win_drops += 1;
            let warned = conn.warned_at.map(|t| now - t < WARN_MS).unwrap_or(false);
            if !warned {
                if conn.win_drops >= WARN_DROPS {
                    conn.warned_at = Some(now);
                    conn.drops_since_warn = 0;
                    send_rt(state, &auth.id, &pkg, &json!({ "op": "error", "session": mid, "code": "rate_limited", "message": "The game is sending too much. Slow down or you'll be removed." }));
                }
            } else {
                conn.drops_since_warn += 1;
                if conn.drops_since_warn >= KICK_DROPS {
                    kick = Some(p);
                }
            }
        }
    }
    if let Some(p) = kick {
        p.note(format!("a player in match {mid} was removed for sending too much"));
        leave(&mid, &auth.id, "kicked");
        let _ = EVENTS.0.send(Ev::Kick { m: mid, user: auth.id.clone() });
    }
}

// ---------------------------------------------------------------- the ticker

async fn ticker(state: Shared) {
    let mut t = tokio::time::interval(Duration::from_millis(10));
    t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut n: u64 = 0;
    loop {
        t.tick().await;
        n += 1;
        let now = now_ms();
        // coalesced inputs whose turn came, and delayed spectator messages
        for mut e in MATCHES.iter_mut() {
            let m = e.value_mut();
            let every = 1000 / m.input_hz.max(1) as i64;
            let p = PROCS.get(&m.proc).map(|p| p.clone());
            for c in m.conns.values_mut() {
                if c.pending.is_some() && now - c.last_input >= every {
                    if let (Some(line), Some(p)) = (c.pending.take(), &p) {
                        c.last_input = now;
                        p.oneway(&line);
                    }
                }
            }
            while m.delayed.front().map(|x| x.0 <= now).unwrap_or(false) {
                let (_, u, msg) = m.delayed.pop_front().unwrap();
                // still in the match and not away
                let live = m.by_user.get(&u).and_then(|c| m.conns.get(c)).map(|c| c.live).unwrap_or(false);
                if live {
                    send_rt(&state, &u, &m.package, &msg);
                }
            }
        }
        if n % 100 == 0 {
            idle_sweep(&state).await;
        }
    }
}

async fn idle_sweep(state: &Shared) {
    let now = now_ms();
    let mut idle: Vec<Arc<Proc>> = PROCS
        .iter()
        .filter(|p| p.alive())
        .filter(|p| p.matches.lock().unwrap().is_empty())
        .filter(|p| now - *p.idle_since.lock().unwrap() >= p.idle_s * 1000)
        .map(|p| p.clone())
        .collect();
    idle.sort_by_key(|p| p.n);
    // an open lobby keeps one process of its version warm (the oldest), not every idle one
    let mut kept = HashSet::new();
    idle.retain(|p| {
        let k = key(&p.package, &p.version);
        let held = HOLDS.get(&k).map(|h| *h > 0).unwrap_or(false);
        let busy = PROCS.iter().any(|q| q.alive() && key(&q.package, &q.version) == k && !q.matches.lock().unwrap().is_empty());
        !(held && !busy && kept.insert(k))
    });
    for p in idle {
        tracing::info!("game server {}@{} #{} idle: shutting down", p.package, p.version, p.n);
        p.shutdown();
    }
    super::referee::idle_sweep(state).await;
}

// ---------------------------------------------------------------- admins

async fn rss_kb(pid: Option<u32>) -> Option<i64> {
    let pid = pid?;
    let s = tokio::fs::read_to_string(format!("/proc/{pid}/status")).await.ok()?;
    let line = s.lines().find(|l| l.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Settings → Games on this Llamble → Running game servers.
pub async fn servers(state: &Shared) -> Value {
    let procs: Vec<Arc<Proc>> = PROCS.iter().map(|p| p.clone()).collect();
    let mut out = vec![];
    for p in procs {
        // the process's own list (with each match's tick), briefly
        let listed = if p.alive() { p.call(json!({ "op": "list" }), 2).await } else { Value::Null };
        let ticks: HashMap<String, Value> = listed["matches"].as_array().map(|a| a.iter().filter_map(|x| x["match"].as_str().map(|m| (m.to_string(), x["tick"].clone()))).collect()).unwrap_or_default();
        let ms: Vec<String> = p.matches.lock().unwrap().iter().cloned().collect();
        let matches: Vec<Value> = ms
            .iter()
            .map(|mid| {
                let conns = MATCHES.get(mid).map(|m| m.conns.values().filter(|c| c.live).count()).unwrap_or(0);
                json!({ "match": mid, "conns": conns, "tick": ticks.get(mid).cloned().unwrap_or(Value::Null) })
            })
            .collect();
        out.push(json!({
            "kind": "dedicated", "process": p.n, "pid": p.pid, "package": p.package, "version": p.version,
            "engine": p.engine.lock().unwrap().clone(), "started": p.started, "matches": matches, "capacity": p.cap,
            "memory_kb": rss_kb(p.pid).await, "stopping": p.stopping.load(Ordering::Relaxed), "stderr": p.tail(STDERR_LINES),
        }));
    }
    for (package, version, pid, tables) in super::referee::running() {
        out.push(json!({ "kind": "referee", "pid": pid, "package": package, "version": version, "tables": tables, "memory_kb": rss_kb(pid).await }));
    }
    // every installed package with a server, and whether it's on
    let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT id, version, manifest FROM game_packages WHERE active = 1 ORDER BY id").fetch_all(&state.db).await.unwrap_or_default();
    let mut packages = vec![];
    for (id, version, manifest) in rows {
        let m: Value = serde_json::from_str(&manifest).unwrap_or(Value::Null);
        if !m["server"].is_object() {
            continue;
        }
        let off = DISABLED.get(&id).map(|x| x.clone());
        let crash = LAST_CRASH.get(&id).map(|x| x.clone());
        packages.push(json!({
            "id": id, "version": version, "name": m["name"], "kind": if is_dedicated(&m) { "dedicated" } else { "referee" },
            "on": off.is_none(), "off_since": off.as_ref().map(|x| x.0), "off_reason": off.map(|x| x.1),
            "last_crash": crash.as_ref().map(|x| x.0), "crash_stderr": crash.map(|x| x.1).unwrap_or_default(),
            "crashes_recent": CRASHES.get(&id).map(|c| c.iter().filter(|t| now_ms() - **t < CRASH_WINDOW_MS).count()).unwrap_or(0),
        }));
    }
    json!({ "servers": out, "packages": packages })
}

/// The switch: off stops the package's servers (their games end) and keeps them stopped;
/// on lets them start again.
pub async fn set_on(state: &Shared, package: &str, on: bool) {
    if on {
        enable(state, package).await;
    } else {
        disable(state, package, "Stopped by an admin").await;
        stop_package(package);
        super::referee::stop_package(package);
    }
}
