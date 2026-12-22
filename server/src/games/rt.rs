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
//! per match, the same after a reconnect). Snaps, messages and inputs are forwarded the moment
//! they arrive: the manifest's rates are what the game recommends, never a pace the instance
//! holds them to. The instance only protects: sizes, a generous abuse ceiling (3 x the game's
//! rate or 128 a second, whichever is higher), slots (a conn only sends for its own slot;
//! spectators can't send), the spectator delay, and away players get nothing until they're
//! back (then a full snap first). A member whose socket is backed up gets only the newest
//! unreliable snap per sender and stream (see state::RtOut); one-shot input events are never
//! coalesced away.
//!
//! If a process dies, its matches end with `{"aborted": "server_stopped"}`. Three crashes in
//! ten minutes stop the package's server until an admin turns it back on.

use super::{game_of, package_dir, platform_key};
use base64::Engine;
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
/// tick_hz, input_hz and snap_hz may go up to this, and it's the abuse ceiling's floor
pub const HZ_MAX: u32 = 128;
/// the abuse ceiling: this many times the game's rate (or HZ_MAX, whichever is higher)
const CEIL_X: u32 = 3;
/// one-shot input events held for a member over the ceiling, at most (the oldest go past this)
const EVENTS_MAX: usize = 256;
/// binary inputs with events held per stream over the ceiling, at most
const EVENT_FRAMES_MAX: usize = 64;
/// the round-trip ping for members in a match (the gateway sends it)
pub const RTT_PING_MS: u64 = 2000;
/// tick rates the instance steps down through (within a game's range)
const TICK_STEPS: [u32; 20] = [5, 8, 10, 12, 15, 16, 20, 24, 25, 30, 32, 40, 48, 50, 60, 64, 90, 100, 120, 128];
const INPUT_MAX: usize = 2 * 1024;
const SEND_MAX: usize = 8 * 1024;
const SNAP_MAX: usize = 16 * 1024;
const MSG_MAX: usize = 16 * 1024;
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
/// per member: reliable messages (rt_send) a second, and the burst on top
const REL_HZ: f64 = 128.0;
const REL_BURST: f64 = 64.0;
/// per member: bytes a second, everything they send
const BYTES_S: f64 = 96.0 * 1024.0;
/// a binary payload a member sends
const BIN_MAX: usize = 1200;
/// streams 0-15
const STREAMS: u64 = 16;
/// the host's stop (and max_minutes): the server has this long to send ended
const STOP_MS: i64 = 10_000;
/// standings at most once a second, this big
const STANDINGS_ROWS: usize = 64;
const STANDINGS_MAX: usize = 8 * 1024;
/// a game server's log lines: kept 7 days, this much per match
pub const LOG_KEEP_MS: i64 = 7 * 24 * 3600 * 1000;
const LOG_PER_MATCH: usize = 64 * 1024;
/// a player-hosted match's checkpoint (the state a new host resumes from), at most
const CHECKPOINT_MAX: usize = 48 * 1024;

/// Binary frames (see docs/REALTIME_PROTOCOL.md section 10): the version byte, then flags.
pub const BIN_VER: u8 = 1;
pub const F_RELIABLE: u8 = 1;
pub const F_FULL: u8 = 2;
/// app -> instance, byte 3: the input carries one-shot events (never replaced or dropped for
/// being over the ceiling; held in order instead)
pub const B_EVENTS: u8 = 1;
/// from: the server itself
pub const FROM_SERVER: u8 = 255;

const B64S: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// The 32-bit FNV-1a hash of a session (match) id: binary frames name their session with it.
pub fn session_hash(s: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for b in s.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

// ---------------------------------------------------------------- the manifest

/// A real-time game's settings, from its package's manifest.
#[derive(Clone, Debug)]
pub struct Conf {
    /// the game's recommended rates (the admin's tick rate may lower them, see `rates`)
    pub input_hz: u32,
    pub snap_hz: u32,
    pub tick_hz: u32,
    /// the tick rates the game can run at
    pub tick_min: u32,
    pub tick_max: u32,
    /// the game's name, for admins
    pub name: String,
    pub max_conns: usize,
    pub warm_on_lobby: bool,
    pub lobby_world: bool,
    pub join_in_progress: bool,
    /// 0: no limit
    pub max_minutes: i64,
    /// the server gets a blob's bytes with its notice
    pub want_data: bool,
}

/// The package's dedicated game server settings: `server.dedicated` (a package that also has
/// a referee, described by `server` itself), or `server` when its type is "dedicated" (the
/// first form, still accepted).
pub fn dconf(m: &Value) -> Option<&Value> {
    if m["server"]["dedicated"].is_object() {
        return Some(&m["server"]["dedicated"]);
    }
    // a server that only runs on players' PCs has the same settings (and protocol)
    if matches!(m["server"]["type"].as_str(), Some("dedicated") | Some("player_hosted")) {
        return Some(&m["server"]);
    }
    None
}

/// Does the package ship a dedicated game server?
pub fn is_dedicated(m: &Value) -> bool {
    dconf(m).is_some()
}

/// Does the package ship a referee (`server` itself, when it isn't the dedicated server)?
pub fn has_referee(m: &Value) -> bool {
    m["server"].is_object() && !matches!(m["server"]["type"].as_str(), Some("dedicated") | Some("player_hosted") | Some("coordinated")) && m["server"]["builds"].is_object()
}

/// Is this game played on the dedicated server: its own `server` says so (or, in the first
/// form, the whole package is dedicated).
pub fn game_dedicated(m: &Value, game: &str) -> bool {
    if dconf(m).is_none() {
        return false;
    }
    match game_of(m, game).and_then(|g| g["server"].as_str()) {
        Some(k) => k == "dedicated" || k == "player_hosted",
        None => matches!(m["server"]["type"].as_str(), Some("dedicated") | Some("player_hosted")),
    }
}

/// The game's real-time settings, if it runs on its package's dedicated server.
pub fn conf_for(m: &Value, game: &str) -> Option<Conf> {
    if !game_dedicated(m, game) {
        return None;
    }
    let s = dconf(m)?;
    let g = game_of(m, game).cloned().unwrap_or(Value::Null);
    let hz = |v: &Value| v.as_u64().map(|x| x as u32).unwrap_or(30).clamp(1, HZ_MAX);
    let warm_on_lobby = s["warm"].as_str() == Some("on_lobby");
    let (input_hz, snap_hz) = (hz(&s["rt"]["input_hz"]), hz(&s["rt"]["snap_hz"]));
    // tick_hz: recommended (default: the higher of the two rates); tick_range: [min, max]
    let tick_hz = s["rt"]["tick_hz"].as_u64().map(|x| (x as u32).clamp(1, HZ_MAX)).unwrap_or(input_hz.max(snap_hz));
    let range = s["rt"]["tick_range"].as_array();
    let at = |i: usize| range.and_then(|r| r.get(i)).and_then(|v| v.as_u64()).map(|x| (x as u32).clamp(1, HZ_MAX));
    let (lo, hi) = (at(0).unwrap_or(tick_hz), at(1).unwrap_or(tick_hz));
    let (lo, hi) = (lo.min(hi), lo.max(hi));
    let name = match (m["name"].as_str(), g["name"].as_str()) {
        (Some(p), Some(n)) if m["games"].as_array().map(|a| a.len() > 1).unwrap_or(false) && p != n => format!("{p}: {n}"),
        (Some(p), _) => p.to_string(),
        (None, Some(n)) => n.to_string(),
        _ => game.to_string(),
    };
    Some(Conf {
        input_hz,
        snap_hz,
        tick_hz: tick_hz.clamp(lo, hi),
        tick_min: lo,
        tick_max: hi,
        name,
        max_conns: s["rt"]["max_conns_per_match"].as_u64().unwrap_or(64).clamp(1, 1000) as usize,
        warm_on_lobby,
        // a pre-game world needs the process running while the lobby is open
        lobby_world: g["lobby_world"].as_bool().unwrap_or(false) && warm_on_lobby,
        join_in_progress: g["join_in_progress"].as_bool().unwrap_or(false),
        max_minutes: s["max_minutes"].as_i64().unwrap_or(0).clamp(0, 24 * 60),
        want_data: s["want_data"].as_bool().unwrap_or(false),
    })
}

/// A minute, for max_minutes (tests shorten it with LLAMBLE_GAME_MINUTE_MS).
fn minute_ms() -> i64 {
    std::env::var("LLAMBLE_GAME_MINUTE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60_000)
}

// ---------------------------------------------------------------- tick rate settings

/// The rates a match runs at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rates {
    pub tick_hz: u32,
    pub snap_hz: u32,
    pub input_hz: u32,
}

impl Rates {
    fn json(&self) -> Value {
        json!({ "tick_hz": self.tick_hz, "snap_hz": self.snap_hz, "input_hz": self.input_hz })
    }
}

/// The instance admin's tick rate per game (Settings → Games on this Llamble): package|game ->
/// (tick_hz, or None for the game's recommended one; auto: step down when it falls behind)
static TICK_SET: Lazy<DashMap<String, (Option<u32>, bool)>> = Lazy::new(Default::default);

fn set_key(package: &str, game: &str) -> String {
    format!("{package}|{game}")
}

/// The rates for a game here: the admin's tick rate (within the game's range) or the game's
/// recommended one; snaps and inputs never faster than the tick. Also whether auto is on.
pub fn rates(package: &str, game: &str, c: &Conf) -> (Rates, bool) {
    let (chosen, auto) = TICK_SET.get(&set_key(package, game)).map(|x| *x).unwrap_or((None, false));
    let tick = chosen.unwrap_or(c.tick_hz).clamp(c.tick_min, c.tick_max);
    (Rates { tick_hz: tick, snap_hz: c.snap_hz.min(tick), input_hz: c.input_hz.min(tick) }, auto)
}

fn rates_for(tick: u32, c_snap: u32, c_input: u32) -> Rates {
    Rates { tick_hz: tick, snap_hz: c_snap.min(tick), input_hz: c_input.min(tick) }
}

/// The next tick rate down within [min, current), if any.
fn step_down(cur: u32, min: u32) -> Option<u32> {
    TICK_STEPS.iter().rev().copied().find(|t| *t < cur && *t >= min).or(if cur > min { Some(min) } else { None })
}

/// An admin sets a game's tick rate (None: the game's recommended one) and auto.
pub async fn set_tick(state: &Shared, package: &str, game: &str, c: &Conf, tick: Option<u32>, auto: bool) -> Result<Rates, String> {
    if let Some(t) = tick {
        if t < c.tick_min || t > c.tick_max {
            return Err(format!("This game runs at {} to {} ticks a second", c.tick_min, c.tick_max));
        }
    }
    let tick = tick.filter(|t| *t != c.tick_hz);
    TICK_SET.insert(set_key(package, game), (tick, auto));
    WARNINGS.remove(&set_key(package, game));
    let _ = sqlx::query("INSERT OR REPLACE INTO game_rt_rates (package_id, game, tick_hz, auto) VALUES (?, ?, ?, ?)")
        .bind(package)
        .bind(game)
        .bind(tick.map(|t| t as i64))
        .bind(auto)
        .execute(&state.db)
        .await;
    Ok(rates(package, game, c).0)
}

/// What the admin has chosen for a game: (tick_hz or None, auto).
pub fn tick_setting(package: &str, game: &str) -> (Option<u32>, bool) {
    TICK_SET.get(&set_key(package, game)).map(|x| *x).unwrap_or((None, false))
}

/// The newest "can't keep up" warning per package|game: (when, text, the tick it was at,
/// the suggested tick)
static WARNINGS: Lazy<DashMap<String, (i64, String, u32, Option<u32>)>> = Lazy::new(Default::default);

fn per_process(s: &Value) -> usize {
    s["matches_per_process"].as_u64().or(s["max_sessions_per_process"].as_u64()).unwrap_or(8).clamp(1, 1000) as usize
}

/// How long a game server (or referee) may sit with nothing to do: `conf` is its own section
/// of the manifest (tests shorten it with LLAMBLE_GAME_IDLE_S).
pub fn idle_s(conf: &Value) -> i64 {
    if let Some(v) = std::env::var("LLAMBLE_GAME_IDLE_S").ok().and_then(|v| v.parse::<i64>().ok()) {
        return v.max(1);
    }
    conf["idle_shutdown_s"].as_i64().unwrap_or(60).clamp(10, 600)
}

// ---------------------------------------------------------------- no network

/// Whether game server processes can be put in their own network namespace here (learned the
/// first time one starts): None not tried yet.
#[cfg(target_os = "linux")]
static NETNS: Lazy<StdMutex<Option<bool>>> = Lazy::new(|| StdMutex::new(None));
/// Whether the last package process that started here was locked into its own folders
/// (sandbox.rs): None, none started yet.
static FILES_LOCKED: Lazy<StdMutex<Option<bool>>> = Lazy::new(|| StdMutex::new(None));
/// Whether the last one had no network (a namespace or the socket filter): None, none yet.
static NET_LOCKED: Lazy<StdMutex<Option<bool>>> = Lazy::new(|| StdMutex::new(None));

/// For the admin pages: whether package servers are locked into their own folders here.
pub fn files_locked() -> bool {
    FILES_LOCKED.lock().unwrap().unwrap_or_else(crate::sandbox::files_lock_available)
}

/// Start a game server, referee or app server locked in as far as this system allows, and
/// return whether its network is blocked.
/// - Files: it reaches only the folders in `jail` (its own package, its scratch folder, an
///   app's data folder) and the system's libraries, never the rest of Llamble's data.
/// - Network: on Linux its own network namespace (no interfaces but a loopback that's down)
///   where that's allowed, and in any case a seccomp filter that refuses network sockets, so
///   it has none in Docker either.
/// If a lock can't be put on, it starts without it, the log says why and admins see "not
/// blocked on this system" (the Windows server has no locks yet).
pub fn spawn_isolated(make: impl Fn() -> tokio::process::Command, jail: crate::sandbox::Jail) -> std::io::Result<(Child, bool)> {
    let jail = std::sync::Arc::new(jail);
    let make = || {
        let mut cmd = make();
        if let Some(t) = &jail.scratch {
            cmd.env("TMPDIR", crate::apps::abs(t));
        }
        cmd
    };
    #[cfg(target_os = "linux")]
    {
        let known = *NETNS.lock().unwrap();
        let off = std::env::var("LLAMBLE_GAME_NO_NETNS").as_deref() == Ok("1");
        let with = |netns: bool| {
            let mut cmd = make();
            let j = jail.clone();
            // SAFETY: only async-signal-safe calls (unshare, prctl, landlock) between fork and exec
            unsafe {
                cmd.pre_exec(move || {
                    if netns && libc::unshare(libc::CLONE_NEWNET) != 0 && libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    j.apply()
                });
            }
            cmd.spawn()
        };
        if known != Some(false) && !off {
            match with(true) {
                Ok(c) => {
                    *NETNS.lock().unwrap() = Some(true);
                    *FILES_LOCKED.lock().unwrap() = Some(jail.files_locked());
                    *NET_LOCKED.lock().unwrap() = Some(true);
                    return Ok((c, true));
                }
                Err(e) => {
                    tracing::warn!("game and app servers can't be put in their own network namespace here ({e}): the socket filter blocks their network instead");
                    *NETNS.lock().unwrap() = Some(false);
                }
            }
        }
        match with(false) {
            Ok(c) => {
                *FILES_LOCKED.lock().unwrap() = Some(jail.files_locked());
                *NET_LOCKED.lock().unwrap() = Some(jail.network_locked());
                return Ok((c, jail.network_locked()));
            }
            Err(e) => {
                tracing::warn!("couldn't lock a game or app server in here ({e}): it runs with Llamble's files and the network");
            }
        }
    }
    #[cfg(windows)]
    if let Some(w) = jail.wrap(&make()) {
        // the helper refuses to start the program if the lock can't be put on (fails closed)
        let c = w?.spawn()?;
        *FILES_LOCKED.lock().unwrap() = Some(true);
        *NET_LOCKED.lock().unwrap() = Some(true);
        return Ok((c, true));
    }
    // (not Linux or Windows, or the locks failed): runs like any program; admins are told
    let c = make().spawn()?;
    *FILES_LOCKED.lock().unwrap() = Some(false);
    *NET_LOCKED.lock().unwrap() = Some(false);
    Ok((c, false))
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
    /// started with no network (its own network namespace)
    pub netns: bool,
    /// log bytes kept for lines without a match
    log_bytes: std::sync::atomic::AtomicUsize,
    /// player-hosted: the server runs on this person's PC (their Windows app), and its lines
    /// come and go over their gateway connection (hostlink.rs). None: a child process here.
    pub link: Option<HostLink>,
}

/// Where a player-hosted server runs: the host, their app's gateway connection, the lobby.
#[derive(Clone, Debug)]
pub struct HostLink {
    pub user: String,
    pub conn: u64,
    pub lobby: String,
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
        if let Some(l) = &self.link {
            // the host's app stops its server; its lines stop counting here
            super::hostlink::to_host(l.conn, json!({ "op": "stop", "proc": self.n }));
            HOSTED_IN.remove(&self.n);
        }
    }

    /// Player-hosted (the host's PC runs it).
    pub fn hosted(&self) -> bool {
        self.link.is_some()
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
    /// the server's standings, for Llamble's lobby page (at most once a second)
    Standings { m: String, rows: Value },
    /// the server flagged a player (cheating, say): warn the host, remove them the second time
    ServerKick { m: String, user: String, reason: String },
    /// who may read a blob, the server's answer
    BlobShare { m: String, id: String, share: String },
    /// the host's stop (or max_minutes) ran out of time: the match is closed
    Stopped { m: String, why: String },
    /// team voice: slots out of the match (true) or back in (false); no slot is everyone
    VoiceState { m: String, changes: Vec<(Option<usize>, bool)> },
    /// a player-hosted match's host is gone (their app or their server): a new host takes the
    /// match over from the last checkpoint, or it ends cleanly
    HostLost { m: String, checkpoint: Option<Value> },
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
CREATE TABLE IF NOT EXISTS game_server_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    package_id TEXT NOT NULL,
    version TEXT NOT NULL,
    match_id TEXT,
    at INTEGER NOT NULL,
    level TEXT NOT NULL,
    text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_game_server_logs ON game_server_logs(package_id, at);
CREATE TABLE IF NOT EXISTS game_rt_rates (
    package_id TEXT NOT NULL,
    game TEXT NOT NULL,
    tick_hz INTEGER,
    auto INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (package_id, game)
);
"#,
    )
    .execute(&state.db)
    .await;
    let rows: Vec<(String, i64, String)> = sqlx::query_as("SELECT package_id, at, reason FROM game_server_off").fetch_all(&state.db).await.unwrap_or_default();
    for (p, at, why) in rows {
        DISABLED.insert(p, (at, why));
    }
    let rows: Vec<(String, String, Option<i64>, bool)> = sqlx::query_as("SELECT package_id, game, tick_hz, auto FROM game_rt_rates").fetch_all(&state.db).await.unwrap_or_default();
    for (p, g, t, auto) in rows {
        TICK_SET.insert(set_key(&p, &g), (t.map(|t| t.clamp(1, HZ_MAX as i64) as u32), auto));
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
            .filter(|p| p.package == package && p.version == version && p.alive() && !p.hosted())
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
    let d = dconf(&m).ok_or("this game has no dedicated server")?.clone();
    if d["protocol"].as_str().unwrap_or(PROTOCOL) != PROTOCOL {
        return Err("this game's server speaks a protocol this Llamble doesn't know".into());
    }
    let dir = package_dir(state, package, version).join("files");
    let rel = d["builds"][platform_key()].as_str().ok_or("this game has no server for this computer")?.to_string();
    let bin: PathBuf = dir.join(&rel);
    if rel.contains("..") || !bin.starts_with(&dir) || !bin.exists() {
        return Err("the game's server is missing".into());
    }
    let make = || {
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.env_clear()
            .current_dir(&dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        cmd
    };
    // its own package (read only) and a scratch folder: never the rest of Llamble's data
    let scratch = crate::sandbox::scratch_dir(&state.cfg.data_dir, "rt", &key(package, version));
    let jail = crate::sandbox::Jail::new(&crate::sandbox::Places::package(&package_dir(state, package, version), &scratch));
    let (mut child, netns) = spawn_isolated(make, jail).map_err(|e| format!("couldn't start the game's server: {e}"))?;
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
        cap: per_process(&d),
        idle_s: idle_s(&d),
        engine: StdMutex::new(String::new()),
        netns,
        log_bytes: Default::default(),
        link: None,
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
        let (ltx, lrx) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if ltx.send(line).is_err() {
                    break;
                }
            }
        });
        read_lines(state.clone(), p.clone(), lrx);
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

/// A server's lines (its stdout here, or the host's app for a player-hosted one): answers and
/// events. When they end, the server is gone.
fn read_lines(st: Shared, p2: Arc<Proc>, mut rx: mpsc::UnboundedReceiver<String>) {
    tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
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

/// Player-hosted servers' incoming lines: proc -> the channel its reader reads (closing it
/// ends the server here).
static HOSTED_IN: Lazy<DashMap<u64, mpsc::UnboundedSender<String>>> = Lazy::new(Default::default);

/// A new process number (player-hosted referees share the numbering).
pub fn next_proc() -> u64 {
    NEXT_PROC.fetch_add(1, Ordering::Relaxed)
}

/// Start a player-hosted game server: the host's app downloads the game's server build (and
/// checks it against the store's signed manifest), starts it on their PC and passes its lines
/// over its gateway connection. Everything else (matches, conns, limits, results) is the same
/// as for a server here. `start` is what the host's app is told (the build's address, ...).
pub async fn spawn_hosted(state: &Shared, package: &str, version: &str, link: HostLink, start: Value) -> Result<Arc<Proc>, String> {
    let m = super::manifest_of(state, package, version).await.ok_or("the game isn't installed")?;
    let d = dconf(&m).ok_or("this game has no game server")?.clone();
    if d["protocol"].as_str().unwrap_or(PROTOCOL) != PROTOCOL {
        return Err("this game's server speaks a protocol this Llamble doesn't know".into());
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let n = next_proc();
    let conn = link.conn;
    let p = Arc::new(Proc {
        n,
        package: package.to_string(),
        version: version.to_string(),
        tx,
        pending: Default::default(),
        next: AtomicU64::new(1),
        pid: None,
        child: StdMutex::new(None),
        alive: Arc::new(AtomicBool::new(true)),
        stopping: AtomicBool::new(false),
        started: now_ms(),
        stderr: Default::default(),
        // one lobby's matches only
        matches: Default::default(),
        idle_since: StdMutex::new(now_ms()),
        cap: 1,
        idle_s: idle_s(&d),
        engine: StdMutex::new(String::new()),
        netns: false,
        log_bytes: Default::default(),
        link: Some(link),
    });
    // writer: every line to the host's app, in order
    tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if !super::hostlink::to_host(conn, json!({ "op": "line", "proc": n, "line": line.trim_end() })) {
                break;
            }
        }
    });
    let (ltx, lrx) = mpsc::unbounded_channel::<String>();
    HOSTED_IN.insert(n, ltx);
    read_lines(state.clone(), p.clone(), lrx);
    PROCS.insert(n, p.clone());
    let mut s = start;
    s["op"] = json!("start");
    s["proc"] = json!(n);
    s["kind"] = json!("rt");
    if !super::hostlink::to_host(conn, s) {
        p.kill();
        PROCS.remove(&n);
        return Err("the host's app isn't connected".into());
    }
    // the host's app may need to download the server build first
    let hello = p.call(json!({ "op": "hello", "protocol": PROTOCOL }), super::hostlink::host_start_s()).await;
    if hello["ok"].as_bool() != Some(true) || hello["protocol"].as_str().map(|x| x != PROTOCOL).unwrap_or(false) {
        p.note("the host's server didn't answer hello".into());
        p.kill();
        PROCS.remove(&n);
        return Err(hello["error"]["message"].as_str().unwrap_or("the game's server didn't start on the host's PC").to_string());
    }
    *p.engine.lock().unwrap() = hello["engine"].as_str().unwrap_or("").chars().take(60).collect();
    tracing::info!("player-hosted game server {}@{} #{} started", package, version, n);
    Ok(p)
}

/// A line from a player-hosted server (the host's app, over its gateway connection).
pub fn host_line(n: u64, user: &str, conn: u64, line: String) {
    let ok = PROCS.get(&n).map(|p| p.link.as_ref().map(|l| l.user == user && l.conn == conn).unwrap_or(false)).unwrap_or(false);
    if !ok || line.len() > 64 * 1024 {
        return;
    }
    if let Some(tx) = HOSTED_IN.get(&n) {
        let _ = tx.send(line);
    }
}

/// The host's server stopped, or their app went away: its matches go to the lobby as host
/// lost (a handoff, or a clean end).
pub fn host_gone(n: u64) {
    HOSTED_IN.remove(&n);
}

/// The player-hosted processes on one gateway connection (it closed).
pub fn hosted_on(conn: u64) -> Vec<u64> {
    PROCS.iter().filter(|p| p.link.as_ref().map(|l| l.conn == conn).unwrap_or(false)).map(|p| p.n).collect()
}

pub fn proc_of(n: u64) -> Option<Arc<Proc>> {
    PROCS.get(&n).map(|p| p.clone()).filter(|p| p.alive())
}

/// Stop a player-hosted server for good (the lobby closed, or a new host took over).
pub fn end_hosted(n: u64) {
    if let Some(p) = PROCS.get(&n).map(|p| p.clone()) {
        p.kill();
    }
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
        if p.hosted() {
            // the lobby hands the match to a new host, or ends it cleanly
            let cp = MATCHES.get(&m).and_then(|x| x.checkpoint.clone());
            if forget(&m).is_some() {
                let _ = EVENTS.0.send(Ev::HostLost { m, checkpoint: cp });
            }
        } else if forget(&m).is_some() {
            let _ = EVENTS.0.send(Ev::Aborted { m });
        }
    }
    if p.hosted() {
        tracing::info!("player-hosted game server {}@{} #{} gone", p.package, p.version, p.n);
        return;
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
    for p in PROCS.iter().filter(|p| p.package == package && p.version == version && !p.hosted()) {
        *p.idle_since.lock().unwrap() = now_ms();
    }
}

/// How many open lobbies keep this package version warm (read-only, for What's running).
pub fn warm_holds(package: &str, version: &str) -> usize {
    HOLDS.get(&key(package, version)).map(|h| *h).unwrap_or(0)
}

/// The versions of a package with a server running here (not on players' PCs).
pub fn versions_running(package: &str) -> Vec<String> {
    let mut v: Vec<String> = PROCS.iter().filter(|p| p.package == package && !p.hosted()).map(|p| p.version.clone()).collect();
    v.sort();
    v.dedup();
    v
}

/// Stop one version's servers (a game update: nobody plays on it any more, or its files changed).
pub fn stop_version(package: &str, version: &str) {
    for p in PROCS.iter().filter(|p| p.package == package && p.version == version && !p.hosted()) {
        p.kill();
    }
}

/// Stop every server of a package (uninstall, admin): their matches are aborted.
pub fn stop_package(package: &str) {
    for p in PROCS.iter().filter(|p| p.package == package && !p.hosted()) {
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
    fn refill(&mut self, now: i64) {
        self.tokens = (self.tokens + (now - self.last).max(0) as f64 * self.rate / 1000.0).min(self.cap);
        self.last = now;
    }
    /// Are there `n` tokens (without taking them)?
    fn has(&mut self, now: i64, n: f64) -> bool {
        self.refill(now);
        self.tokens >= n
    }
    fn take_n(&mut self, now: i64, n: f64) -> bool {
        if self.has(now, n) {
            self.tokens -= n;
            true
        } else {
            false
        }
    }
    fn take(&mut self, now: i64) -> bool {
        self.take_n(now, 1.0)
    }
}

/// The abuse ceiling for a rate: 3 x the game's rate, or HZ_MAX, whichever is higher.
fn ceiling(hz: u32) -> f64 {
    (CEIL_X * hz).max(HZ_MAX) as f64
}

/// One input stream of a conn. Inputs go straight on; only over the abuse ceiling do they wait
/// here: the newest continuous input (latest wins, carrying every one-shot event of the ones it
/// replaced) and binary inputs flagged "has events" (kept in order, never replaced).
struct InStream {
    ceil: Bucket,
    /// (the input line, its size, its events)
    pending: Option<(Value, usize)>,
    event_frames: VecDeque<(Value, usize)>,
}

impl InStream {
    fn new(input_hz: u32) -> Self {
        let r = ceiling(input_hz);
        // a burst of two seconds' worth: a stalled connection catching up isn't abuse
        InStream { ceil: Bucket::new(r, 2.0 * r), pending: None, event_frames: VecDeque::new() }
    }
    fn waiting(&self) -> bool {
        self.pending.is_some() || !self.event_frames.is_empty()
    }
}

/// Counters for the live readout (totals; `rate` holds the last second's).
#[derive(Default, Clone, Copy)]
struct Count {
    snaps: u64,
    msgs: u64,
    inputs: u64,
    sends: u64,
    bytes_in: u64,
    bytes_out: u64,
    drop_backed: u64,
    drop_abuse: u64,
    drop_size: u64,
}

impl Count {
    fn minus(&self, o: &Count) -> Count {
        Count {
            snaps: self.snaps.saturating_sub(o.snaps),
            msgs: self.msgs.saturating_sub(o.msgs),
            inputs: self.inputs.saturating_sub(o.inputs),
            sends: self.sends.saturating_sub(o.sends),
            bytes_in: self.bytes_in.saturating_sub(o.bytes_in),
            bytes_out: self.bytes_out.saturating_sub(o.bytes_out),
            drop_backed: self.drop_backed.saturating_sub(o.drop_backed),
            drop_abuse: self.drop_abuse.saturating_sub(o.drop_abuse),
            drop_size: self.drop_size.saturating_sub(o.drop_size),
        }
    }
    fn dropped(&self) -> Value {
        json!({ "backed_up": self.drop_backed, "abuse": self.drop_abuse, "size": self.drop_size })
    }
}

/// Live counters: totals, the totals a second ago, and the last second's.
#[derive(Default)]
struct Meter {
    total: Count,
    prev: Count,
    rate: Count,
}

impl Meter {
    fn roll(&mut self) {
        self.rate = self.total.minus(&self.prev);
        self.prev = self.total;
    }
}

struct Conn {
    user: String,
    name: String,
    slot: Option<usize>,
    team: Option<usize>,
    role: Option<String>,
    /// joined and not away: gets snaps and messages
    live: bool,
    /// non-full snaps wait for a full one after every join
    needs_full: bool,
    /// snaps to this conn per stream: only the abuse ceiling
    snaps: HashMap<u8, Bucket>,
    /// inputs from this conn, per stream
    streams: HashMap<u8, InStream>,
    unrel: Bucket,
    rel: Bucket,
    bytes: Bucket,
    win_start: i64,
    win_drops: u32,
    warned_at: Option<i64>,
    drops_since_warn: u32,
    told_watching: bool,
    told_rate: i64,
    meter: Meter,
    /// the person's backed-up-socket drops when this conn started (the hub counts per person;
    /// set on the first readout tick)
    backed_base: Option<u64>,
    /// player-hosted: connected straight to the host (who sends them everything); false: relayed
    direct: bool,
}

impl Conn {
    fn new(user: &str, name: &str, slot: Option<usize>, input_hz: u32) -> Self {
        let now = now_ms();
        // every stream together: 4 streams' worth of the ceiling
        let all = 4.0 * ceiling(input_hz);
        Conn {
            user: user.to_string(), name: name.to_string(), slot, team: None, role: None, live: false, needs_full: true,
            snaps: HashMap::new(), streams: HashMap::new(), unrel: Bucket::new(all, all), rel: Bucket::new(REL_HZ, REL_BURST),
            bytes: Bucket::new(BYTES_S, BYTES_S), win_start: now, win_drops: 0,
            warned_at: None, drops_since_warn: 0, told_watching: false, told_rate: 0, meter: Meter::default(), backed_base: None, direct: false,
        }
    }
    fn clear_pending(&mut self) {
        for s in self.streams.values_mut() {
            s.pending = None;
            s.event_frames.clear();
        }
    }
    /// Can one more input of `size` go now (the stream's and the member's ceilings, bytes)?
    fn room(st: &mut InStream, unrel: &mut Bucket, bytes: &mut Bucket, now: i64, size: usize) -> bool {
        if !st.ceil.has(now, 1.0) || !unrel.has(now, 1.0) || !bytes.has(now, size as f64) {
            return false;
        }
        st.ceil.take(now);
        unrel.take(now);
        bytes.take_n(now, size as f64);
        true
    }
    /// Send what waited over the ceiling, as room comes: event frames in order, then the newest
    /// continuous input.
    fn flush(&mut self, p: &Proc, now: i64) {
        let Conn { streams, unrel, bytes, meter, .. } = self;
        let mut keys: Vec<u8> = streams.iter().filter(|(_, s)| s.waiting()).map(|(k, _)| *k).collect();
        keys.sort();
        for k in keys {
            let st = streams.get_mut(&k).unwrap();
            while let Some(size) = st.event_frames.front().map(|x| x.1) {
                if !Conn::room(st, unrel, bytes, now, size) {
                    break;
                }
                let (line, size) = st.event_frames.pop_front().unwrap();
                meter.total.inputs += 1;
                meter.total.bytes_in += size as u64;
                p.oneway(&line);
            }
            if !st.event_frames.is_empty() {
                continue;
            }
            if let Some(size) = st.pending.as_ref().map(|x| x.1) {
                if Conn::room(st, unrel, bytes, now, size) {
                    let (line, size) = st.pending.take().unwrap();
                    meter.total.inputs += 1;
                    meter.total.bytes_in += size as u64;
                    p.oneway(&line);
                }
            }
        }
    }
}

/// Merge the one-shot events of an input that's being replaced into its replacement (theirs
/// first), so none is lost; past EVENTS_MAX the oldest go (and count as dropped).
fn merge_events(older: &Value, newer: &mut Value) -> u64 {
    let Some(old) = older["events"].as_array().filter(|a| !a.is_empty()) else { return 0 };
    let mut all = old.clone();
    if let Some(n) = newer["events"].as_array() {
        all.extend(n.iter().cloned());
    }
    let over = all.len().saturating_sub(EVENTS_MAX);
    all.drain(..over);
    newer["events"] = Value::Array(all);
    over as u64
}

/// What a member gets: a JSON message (GAME_RT) or a binary frame (on the gateway socket).
/// Both go through the member's real-time queue, in order; `key` (sender and stream; JSON
/// above 0xffff) is what a backed-up socket keeps only the newest unreliable one of.
#[derive(Clone)]
pub enum Out {
    Json { msg: Value, key: u32, reliable: bool },
    /// key: from << 8 | stream (the newest unreliable frame per key wins in a backed-up socket)
    Bin { key: u16, reliable: bool, bytes: axum::body::Bytes },
}

struct Match {
    package: String,
    game: String,
    /// the game's name, for admins
    name: String,
    proc: u64,
    conns: HashMap<String, Conn>,
    by_user: HashMap<String, String>,
    /// what it runs at now, and the game's own recommendations and range
    rates: Rates,
    conf: Conf,
    auto: bool,
    /// the game server's last perf report: (when, the report)
    perf: Option<(i64, Value)>,
    /// perf reports in a row that fell behind
    behind_n: u32,
    /// the tick it was warned about (once per tick rate)
    warned_tick: Option<u32>,
    /// from the game server: snaps and messages in, and what was dropped
    meter: Meter,
    /// the last note for admins about the abuse ceiling (at most one every 5 s)
    noted_at: i64,
    max_conns: usize,
    delay_ms: i64,
    delayed: VecDeque<(i64, String, Out)>,
    msgs: Bucket,
    /// the session id's hash (binary frames carry it)
    hash: u32,
    /// max_minutes, from when play started (0: no limit)
    max_ms: i64,
    play_from: Option<i64>,
    /// the host stopped it (or time ran out): closed at this time if the server sends no ended
    stop_at: Option<i64>,
    stop_why: String,
    last_standings: i64,
    log_bytes: usize,
    want_data: bool,
    /// player-hosted: the server's latest state to hand to a new host (`checkpoint` events)
    checkpoint: Option<Value>,
}

static MATCHES: Lazy<DashMap<String, Match>> = Lazy::new(Default::default);
/// user -> their match (one lobby at a time, so one match)
static USER_MATCH: Lazy<DashMap<String, String>> = Lazy::new(Default::default);

fn conn_id() -> String {
    let b: [u8; 12] = rand::random();
    format!("c{}", hex::encode(b))
}

/// Start a match on a process. `phase: Some("lobby")` for a pre-game world. `teams` (games
/// with teams): `[{index, slots}]`; the slots carry their team and role.
#[allow(clippy::too_many_arguments)]
pub async fn create(p: &Arc<Proc>, mid: &str, conf: &Conf, game: &str, options: Value, settings: Value, slots: Value, phase: Option<&str>, teams: Option<Value>) -> Result<(), (String, String)> {
    create_from(p, mid, conf, game, options, settings, slots, phase, teams, None).await
}

/// `resume`: a player-hosted match handed to a new host: the state the old one gave
/// (`handoff`) or its last checkpoint. The server picks up from there.
#[allow(clippy::too_many_arguments)]
pub async fn create_from(p: &Arc<Proc>, mid: &str, conf: &Conf, game: &str, options: Value, settings: Value, slots: Value, phase: Option<&str>, teams: Option<Value>, resume: Option<Value>) -> Result<(), (String, String)> {
    let (rates, auto) = rates(&p.package, game, conf);
    let msg_ceil = ceiling(rates.snap_hz);
    MATCHES.insert(
        mid.to_string(),
        Match {
            package: p.package.clone(),
            game: game.to_string(),
            name: conf.name.clone(),
            proc: p.n,
            conns: HashMap::new(),
            by_user: HashMap::new(),
            rates,
            conf: conf.clone(),
            auto,
            perf: None,
            behind_n: 0,
            warned_tick: None,
            meter: Meter::default(),
            noted_at: 0,
            max_conns: conf.max_conns,
            delay_ms: settings["delay_s"].as_i64().unwrap_or(0) * 1000,
            delayed: VecDeque::new(),
            msgs: Bucket::new(msg_ceil, msg_ceil),
            hash: session_hash(mid),
            max_ms: conf.max_minutes * minute_ms(),
            play_from: if phase == Some("lobby") { None } else { Some(now_ms()) },
            stop_at: None,
            stop_why: String::new(),
            last_standings: 0,
            log_bytes: 0,
            want_data: conf.want_data,
            checkpoint: None,
        },
    );
    p.matches.lock().unwrap().insert(mid.to_string());
    // the lobby's speech id is the match now
    PRE.remove(mid);
    let seed: u32 = rand::random();
    // the rates to run at (the admin's tick rate here, or the game's recommended ones)
    let mut req = json!({
        "op": "create", "match": mid, "game": game, "options": options, "settings": settings, "seed": seed, "slots": slots,
        "tick_hz": rates.tick_hz, "snap_hz": rates.snap_hz, "input_hz": rates.input_hz,
    });
    if let Some(ph) = phase {
        req["phase"] = json!(ph);
    }
    if let Some(t) = teams {
        req["teams"] = t;
    }
    if let Some(r) = resume {
        req["resume"] = r;
    }
    // the match's add-ons (Llamble checked everyone is covered)
    if let Some(a) = settings.get("addons").filter(|a| a.as_array().map(|x| !x.is_empty()).unwrap_or(false)) {
        req["addons"] = a.clone();
    }
    let resp = p.call(req, CALL_S).await;
    if resp["ok"].as_bool() != Some(true) {
        forget(mid);
        return Err((resp["error"]["code"].as_str().unwrap_or("server").to_string(), resp["error"]["message"].as_str().unwrap_or("The game couldn't start").to_string()));
    }
    // speech for this match (it hears voice_status now)
    crate::tts::games::opened(mid, &p.package, &p.version);
    Ok(())
}

/// The pre-game world's match starts playing (Start and Rematch).
pub async fn begin(mid: &str, slots: Value, teams: Option<Value>) -> Result<(), (String, String)> {
    let p = MATCHES.get(mid).and_then(|m| PROCS.get(&m.proc).map(|p| p.clone())).ok_or(("server_stopped".to_string(), "The game's server stopped".to_string()))?;
    // the admin may have changed the tick rate since the world opened
    let r = {
        let Some(mut m) = MATCHES.get_mut(mid) else { return Err(("server_stopped".to_string(), "The game's server stopped".to_string())) };
        let (r, auto) = rates(&m.package, &m.game.clone(), &m.conf.clone());
        m.rates = r;
        m.auto = auto;
        m.behind_n = 0;
        r
    };
    let mut req = json!({ "op": "begin", "match": mid, "slots": slots, "tick_hz": r.tick_hz, "snap_hz": r.snap_hz, "input_hz": r.input_hz });
    if let Some(t) = teams {
        req["teams"] = t;
    }
    let resp = p.call(req, CALL_S).await;
    if resp["ok"].as_bool() != Some(true) {
        return Err((resp["error"]["code"].as_str().unwrap_or("server").to_string(), resp["error"]["message"].as_str().unwrap_or("The game couldn't start").to_string()));
    }
    if let Some(mut m) = MATCHES.get_mut(mid) {
        m.play_from = Some(now_ms());
        m.stop_at = None;
    }
    Ok(())
}

pub fn exists(mid: &str) -> bool {
    MATCHES.contains_key(mid)
}

/// Out of the tables (no message to the process).
fn forget(mid: &str) -> Option<u64> {
    let (_, m) = MATCHES.remove(mid)?;
    crate::tts::games::closed(mid);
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

/// A person in a match, as the lobby sees them.
pub struct Want {
    pub user: String,
    pub name: String,
    pub slot: Option<usize>,
    pub away: bool,
    pub team: Option<usize>,
    pub role: Option<String>,
}

fn join_line(mid: &str, cid: &str, c: &Conn) -> Value {
    let mut j = json!({ "op": "join", "match": mid, "conn": cid, "slot": c.slot, "name": c.name });
    if c.slot.is_some() {
        if let Some(t) = c.team {
            j["team"] = json!(t);
        }
        if let Some(r) = &c.role {
            j["role"] = json!(r);
        }
    }
    j
}

/// Make the match's conns match the lobby: everyone in it. New people join, people gone leave,
/// away people leave with "away" and join again on return (the same conn). `freeze`: between
/// matches, slots stay as they were (newcomers watch).
pub fn sync(mid: &str, delay_s: i64, want: &[Want], freeze: bool) {
    let Some(mut m) = MATCHES.get_mut(mid) else { return };
    let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return };
    m.delay_ms = delay_s * 1000;
    // gone
    let gone: Vec<String> = m.by_user.keys().filter(|u| !want.iter().any(|w| &w.user == *u)).cloned().collect();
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
    for w in want {
        let cid = match m.by_user.get(&w.user) {
            Some(c) => c.clone(),
            None => {
                if m.conns.len() >= m.max_conns {
                    continue;
                }
                let c = conn_id();
                m.by_user.insert(w.user.clone(), c.clone());
                let conn = Conn::new(&w.user, &w.name, if freeze { None } else { w.slot }, m.rates.input_hz);
                m.conns.insert(c.clone(), conn);
                c
            }
        };
        USER_MATCH.insert(w.user.clone(), mid.to_string());
        let conn = m.conns.get_mut(&cid).unwrap();
        let slot: Option<usize> = if freeze { conn.slot } else { w.slot };
        let (team, role) = if freeze { (conn.team, conn.role.clone()) } else { (w.team, w.role.clone()) };
        if conn.live && (w.away || conn.slot != slot || conn.team != team || conn.role != role) {
            // away: nothing until they're back; a new slot: leave and join again
            p.fire(json!({ "op": "leave", "match": mid, "conn": cid, "reason": if w.away { "away" } else { "left" } }));
            conn.live = false;
            conn.clear_pending();
        }
        conn.slot = slot;
        conn.team = team;
        conn.role = role;
        if !conn.live && !w.away {
            conn.live = true;
            conn.needs_full = true;
            p.fire(join_line(mid, &cid, conn));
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
    p.fire(join_line(mid, &c, conn));
    conn.needs_full = true;
    conn.clear_pending();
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

/// The host stops the match (or max_minutes passed): the server gets `stop` and has 10 s to
/// send ended; then the match is closed (aborted).
pub fn stop(mid: &str, by: Option<&str>, why: &str) -> bool {
    let Some(mut m) = MATCHES.get_mut(mid) else { return false };
    if m.stop_at.is_some() {
        return true;
    }
    let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return false };
    let by_conn = by.and_then(|u| m.by_user.get(u).cloned());
    m.stop_at = Some(now_ms() + STOP_MS);
    m.stop_why = why.to_string();
    p.fire(json!({ "op": "stop", "match": mid, "by": by_conn, "reason": why }));
    true
}

/// Tell the match's server about a blob a member stored (with its bytes if it asked for them).
/// It answers with a blob_share event.
pub fn blob_notice(mid: &str, user: &str, id: &str, kind: &str, size: usize, sha: &str, data: Option<&[u8]>) {
    let Some(m) = MATCHES.get(mid) else { return };
    let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return };
    let Some(c) = m.by_user.get(user).cloned() else { return };
    let slot = m.conns.get(&c).and_then(|x| x.slot);
    let mut line = json!({ "op": "blob", "match": mid, "conn": c, "slot": slot, "id": id, "kind": kind, "size": size, "sha256": sha });
    if m.want_data {
        if let Some(d) = data {
            line["data"] = json!(B64S.encode(d));
        }
    }
    p.oneway(&line);
}

// ---------------------------------------------------------------- player-hosted links

/// A conn as the host's app needs to know it (player-hosted matches).
#[derive(Clone, Debug)]
pub struct ConnInfo {
    pub user: String,
    pub conn: String,
    pub slot: Option<usize>,
    pub live: bool,
    pub direct: bool,
}

pub fn conns_of(mid: &str) -> Vec<ConnInfo> {
    MATCHES
        .get(mid)
        .map(|m| m.conns.iter().map(|(k, c)| ConnInfo { user: c.user.clone(), conn: k.clone(), slot: c.slot, live: c.live, direct: c.direct }).collect())
        .unwrap_or_default()
}

/// The process a match runs on.
pub fn proc_of_match(mid: &str) -> Option<u64> {
    MATCHES.get(mid).map(|m| m.proc)
}

/// A member's link to a player-hosted match changed: direct (the host sends them everything
/// itself, so the relay skips them) or back on the relay. Moving back to the relay mid-match
/// joins them again with the same conn (the server sends a full snap; they never leave the
/// lobby or the match). Returns whether anything changed.
pub fn set_direct(mid: &str, conn: &str, direct: bool) -> bool {
    let Some(mut m) = MATCHES.get_mut(mid) else { return false };
    let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return false };
    if !p.hosted() {
        // Llamble-run matches: everyone is on this Llamble, as always
        return false;
    }
    let Some(c) = m.conns.get_mut(conn) else { return false };
    if c.direct == direct {
        return false;
    }
    c.direct = direct;
    if !direct && c.live {
        p.fire(json!({ "op": "leave", "match": mid, "conn": conn, "reason": "away" }));
        p.fire(join_line(mid, conn, c));
        c.needs_full = true;
        c.clear_pending();
    }
    true
}

/// Ask a player-hosted match's server for its state, to hand the match to a new host
/// (`handoff {match}` -> `{ok, state}`; games that can't answer `ok: false`). Falls back to
/// the last checkpoint.
pub async fn handoff_state(mid: &str) -> Option<Value> {
    let (p, cp) = {
        let m = MATCHES.get(mid)?;
        (PROCS.get(&m.proc).map(|p| p.clone()), m.checkpoint.clone())
    };
    if let Some(p) = p.filter(|p| p.alive()) {
        let r = p.call(json!({ "op": "handoff", "match": mid }), 5).await;
        if r["ok"].as_bool() == Some(true) && !r["state"].is_null() && r["state"].to_string().len() <= CHECKPOINT_MAX {
            return Some(r["state"].clone());
        }
    }
    cp
}

// ---------------------------------------------------------------- speech (tts/games.rs)

/// Someone a speech line goes to.
pub struct VoiceTarget {
    pub conn: String,
    pub user: String,
    pub spectator: bool,
}

/// The live conns a `to` names (the same targets as snaps and messages).
pub fn voice_targets(mid: &str, to: &Value) -> Vec<VoiceTarget> {
    let Some(m) = MATCHES.get(mid) else { return vec![] };
    let mut seen = HashSet::new();
    targets(&m, to)
        .into_iter()
        .filter(|c| seen.insert(c.clone()))
        .filter_map(|c| m.conns.get(&c).filter(|x| x.live).map(|x| VoiceTarget { conn: c.clone(), user: x.user.clone(), spectator: x.slot.is_none() }))
        .collect()
}

/// A one-way line to the match's game server (voice_ready, voice_failed, voice_status), or to
/// the server holding a lobby's speech before its match starts.
pub fn to_server(mid: &str, v: Value) {
    let n = match MATCHES.get(mid).map(|m| m.proc) {
        Some(n) => n,
        None => match PRE.get(mid).and_then(|p| p.proc) {
            Some(n) => n,
            None => return,
        },
    };
    if let Some(p) = PROCS.get(&n) {
        p.oneway(&v);
    }
}

// ---------------------------------------------------------------- speech in the lobby

/// A lobby's speech before its match (manifest `speech.lobby`): the id the next match will
/// have, the server that hears about it, and who's in the lobby.
struct Pre {
    proc: Option<u64>,
    players: Value,
    game: String,
}

/// match id (not created yet) -> its lobby's speech
static PRE: Lazy<DashMap<String, Pre>> = Lazy::new(Default::default);

fn send_pre(mid: &str) {
    let Some(pre) = PRE.get(mid) else { return };
    let Some(p) = pre.proc.and_then(|n| PROCS.get(&n).map(|p| p.clone())) else { return };
    p.oneway(&json!({ "op": "voice_lobby", "match": mid, "game": pre.game, "players": pre.players }));
}

/// The lobby is waiting: its game server (started for it) gets `voice_lobby {match, game,
/// players}` now and whenever the players change, so it can make lines ahead (names, say).
#[allow(clippy::too_many_arguments)]
pub fn pre_sync(state: &Shared, mid: &str, package: &str, version: &str, game: &str, lobby: &str, guild: Option<String>, players: Value) {
    let start = match PRE.get_mut(mid) {
        Some(mut p) => {
            let alive = p.proc.map(|n| proc_of(n).is_some()).unwrap_or(true);
            if p.players == players && alive {
                return;
            }
            p.players = players;
            if !alive {
                p.proc = None;
            }
            !alive
        }
        None => {
            PRE.insert(mid.to_string(), Pre { proc: None, players, game: game.to_string() });
            true
        }
    };
    if !start {
        send_pre(mid);
        return;
    }
    let (st, mid, package, version, lobby) = (state.clone(), mid.to_string(), package.to_string(), version.to_string(), lobby.to_string());
    tokio::spawn(async move {
        let p = match proc_for(&st, &package, &version, false).await {
            Ok(p) => p,
            Err((_, e)) => {
                tracing::info!("lobby speech for {package}: no game server ({e})");
                return;
            }
        };
        match PRE.get_mut(&mid) {
            Some(mut x) => x.proc = Some(p.n),
            None => return,
        }
        crate::tts::games::pre_opened(&mid, &package, &version, &lobby, guild);
        send_pre(&mid);
    });
}

/// The lobby closed (or moved to another version) before its match: the server hears so.
pub fn pre_close(mid: &str) {
    if let Some((_, pre)) = PRE.remove(mid) {
        if let Some(p) = pre.proc.and_then(|n| PROCS.get(&n).map(|p| p.clone())) {
            p.oneway(&json!({ "op": "voice_lobby", "match": mid, "game": pre.game, "players": [], "closed": true }));
        }
        crate::tts::games::closed(mid);
    }
}

/// The server that heard about the lobby's speech, if it's still there with room: the match
/// starts on it, so its lines are where it expects them.
pub fn pre_proc(mid: &str) -> Option<Arc<Proc>> {
    let n = PRE.get(mid)?.proc?;
    proc_of(n).filter(|p| p.matches.lock().unwrap().len() < p.cap)
}

/// The spectator delay (ms).
pub fn spectator_delay_ms(mid: &str) -> i64 {
    MATCHES.get(mid).map(|m| m.delay_ms).unwrap_or(0)
}

/// A message to a member's game (GAME_RT).
pub fn send_member(state: &Shared, uid: &str, package: &str, msg: &Value) {
    send_rt(state, uid, package, msg);
}

// ---------------------------------------------------------------- server -> players

fn send_rt(state: &Shared, uid: &str, package: &str, msg: &Value) {
    state.hub.send_user(uid, "GAME_RT", &json!({ "package": package, "msg": msg }));
}

pub fn deliver(state: &Shared, uid: &str, package: &str, out: &Out) {
    match out {
        Out::Json { msg, key, reliable } => state.hub.send_rt_text(uid, *key, *reliable, "GAME_RT", &json!({ "package": package, "msg": msg })),
        Out::Bin { key, reliable, bytes } => state.hub.send_bin(uid, *key, *reliable, bytes.clone()),
    }
}

fn targets(m: &Match, to: &Value) -> Vec<String> {
    match to {
        Value::String(s) if s == "all" => m.conns.keys().cloned().collect(),
        Value::String(s) if s == "players" => m.conns.iter().filter(|(_, c)| c.slot.is_some()).map(|(k, _)| k.clone()).collect(),
        Value::String(s) if s == "spectators" => m.conns.iter().filter(|(_, c)| c.slot.is_none()).map(|(k, _)| k.clone()).collect(),
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        // a team's players: {"team": n}
        Value::Object(o) => match o.get("team").and_then(|t| t.as_u64()) {
            Some(t) => m.conns.iter().filter(|(_, c)| c.slot.is_some() && c.team == Some(t as usize)).map(|(k, _)| k.clone()).collect(),
            None => vec![],
        },
        _ => vec![],
    }
}

/// A binary frame for members: version, flags, stream, from, the session's hash, the tick.
pub fn bin_frame(flags: u8, stream: u8, from: u8, hash: u32, tick: u32, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(12 + payload.len());
    b.extend_from_slice(&[BIN_VER, flags, stream, from]);
    b.extend_from_slice(&hash.to_le_bytes());
    b.extend_from_slice(&tick.to_le_bytes());
    b.extend_from_slice(payload);
    b
}

fn on_event(state: &Shared, p: &Arc<Proc>, v: &Value) {
    let ev = v["event"].as_str().unwrap_or("");
    let mid = v["match"].as_str().unwrap_or("").to_string();
    // a process only speaks for its own matches (and, for speech, a lobby's before its match)
    let speech = matches!(ev, "voice_style" | "say" | "say_many" | "play" | "cancel" | "voice_progress_ask" | "media_play" | "media_stop");
    let mine = MATCHES.get(&mid).map(|m| m.proc == p.n).unwrap_or(false) || (speech && PRE.get(&mid).and_then(|x| x.proc) == Some(p.n));
    if ev == "log" {
        log_line(state, p, if mine { Some(&mid) } else { None }, v);
        return;
    }
    if ev == "perf" {
        // how the server keeps up: one match's, or (no match) the whole process's
        let mids: Vec<String> = if mine { vec![mid.clone()] } else if v["match"].is_null() { p.matches.lock().unwrap().iter().cloned().collect() } else { vec![] };
        for m in mids {
            on_perf(state, p, &m, v);
        }
        return;
    }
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
            if let Some(mut m) = MATCHES.get_mut(&mid) {
                m.stop_at = None;
                m.play_from = None;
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
        "standings" => {
            let Some(rows) = clean_rows(&v["rows"]) else {
                p.note(format!("standings for {mid} dropped: a list of up to 64 rows of short fields, 8 KB"));
                return;
            };
            {
                let Some(mut m) = MATCHES.get_mut(&mid) else { return };
                let now = now_ms();
                if now - m.last_standings < 1000 {
                    return;
                }
                m.last_standings = now;
            }
            let _ = EVENTS.0.send(Ev::Standings { m: mid, rows });
        }
        "kick" => {
            let Some(m) = MATCHES.get(&mid) else { return };
            let slot = v["slot"].as_u64().map(|x| x as usize);
            let by_conn = v["conn"].as_str().and_then(|c| m.conns.get(c));
            let target = by_conn.or_else(|| slot.and_then(|s| m.conns.values().find(|c| c.slot == Some(s))));
            let Some(c) = target else { return };
            let reason: String = v["reason"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(80).collect();
            let _ = EVENTS.0.send(Ev::ServerKick { m: mid.clone(), user: c.user.clone(), reason });
        }
        "blob_share" => {
            let share = v["share"].as_str().unwrap_or("");
            let Some(id) = v["id"].as_str() else { return };
            if !["all", "team", "none"].contains(&share) {
                p.note(format!("blob_share for {mid}: share is all, team or none"));
                return;
            }
            let _ = EVENTS.0.send(Ev::BlobShare { m: mid, id: id.chars().take(40).collect(), share: share.to_string() });
        }
        "checkpoint" => {
            // a player-hosted match's state for a new host, if this one goes (kept, not read)
            if !p.hosted() {
                return;
            }
            if v["state"].is_null() || v["state"].to_string().len() > CHECKPOINT_MAX {
                p.note(format!("a checkpoint for {mid} dropped: state is required, up to 48 KB"));
                return;
            }
            if let Some(mut m) = MATCHES.get_mut(&mid) {
                m.checkpoint = Some(v["state"].clone());
            }
        }
        "voice_style" | "say" | "say_many" | "play" | "cancel" | "voice_progress_ask" | "media_play" | "media_stop" => {
            // speech: Llamble's voice engine makes the lines (tts/games.rs)
            crate::tts::games::event(&mid, v);
        }
        "voice_state" => {
            // a player is out (dead) or back in (alive); no slot: everyone (a new round)
            let dead = match v["state"].as_str() {
                Some("dead") => true,
                Some("alive") => false,
                _ => {
                    p.note(format!("voice_state for {mid}: state is alive or dead"));
                    return;
                }
            };
            let slot = match (&v["slot"], v["conn"].as_str()) {
                (Value::Number(n), _) => n.as_u64().map(|x| x as usize),
                (_, Some(c)) => match slot_of(&mid, c) {
                    Some(s) => Some(s),
                    None => return,
                },
                _ => None,
            };
            let _ = EVENTS.0.send(Ev::VoiceState { m: mid, changes: vec![(slot, dead)] });
        }
        other => p.note(format!("unknown event {}", other.chars().take(40).collect::<String>())),
    }
}

/// A perf report `{match?, tick_hz, frame_ms_avg, frame_ms_max, late_ticks}` (late ticks since
/// the last report). Falling behind twice in a row warns the admins once per tick rate
/// ("... can't keep 64 ticks here; try 32"); with auto on, three in a row lower the match (and
/// the game's setting here) to the next step in its range, and the admins are told.
fn on_perf(state: &Shared, p: &Arc<Proc>, mid: &str, v: &Value) {
    let Some(mut m) = MATCHES.get_mut(mid) else { return };
    let now = now_ms();
    let num = |k: &str| v[k].as_f64().filter(|x| x.is_finite() && *x >= 0.0);
    let cur = m.rates.tick_hz;
    let tick = num("tick_hz").filter(|t| *t >= 1.0).unwrap_or(cur as f64).min(1000.0);
    let avg = num("frame_ms_avg").unwrap_or(0.0).min(1e6);
    let max = num("frame_ms_max").unwrap_or(avg).min(1e6);
    let late = num("late_ticks").unwrap_or(0.0).min(1e9);
    let window_s = m.perf.as_ref().map(|(at, _)| ((now - at) as f64 / 1000.0).clamp(1.0, 30.0)).unwrap_or(5.0);
    let budget = 1000.0 / tick;
    let behind = avg > 0.9 * budget || late > 0.1 * tick * window_s;
    m.perf = Some((now, json!({ "tick_hz": tick, "frame_ms_avg": avg, "frame_ms_max": max, "late_ticks": late, "budget_ms": budget, "behind": behind })));
    m.behind_n = if behind { m.behind_n + 1 } else { 0 };
    let key = set_key(&m.package, &m.game);
    let suggest = step_down(cur, m.conf.tick_min);
    let mut tell: Option<String> = None;
    if m.behind_n >= 2 && m.warned_tick != Some(cur) {
        m.warned_tick = Some(cur);
        let text = match suggest {
            Some(t) => format!("{} can't keep {cur} ticks here; try {t}", m.name),
            None => format!("{} can't keep {cur} ticks here, the lowest it runs at. This computer may be too busy for it.", m.name),
        };
        p.note(text.clone());
        WARNINGS.insert(key.clone(), (now, text.clone(), cur, suggest));
        tell = Some(text);
    }
    if m.auto && m.behind_n >= 3 {
        if let Some(t) = suggest {
            // lower it now: the server and the players hear the new rates
            let r = rates_for(t, m.conf.snap_hz, m.conf.input_hz);
            m.rates = r;
            m.behind_n = 0;
            m.warned_tick = None;
            p.fire(json!({ "op": "rates", "match": mid, "tick_hz": r.tick_hz, "snap_hz": r.snap_hz, "input_hz": r.input_hz }));
            let mut msg = r.json();
            msg["op"] = json!("rt_rates");
            msg["session"] = json!(mid);
            let out = Out::Json { msg, key: 0, reliable: true };
            for c in m.conns.values().filter(|c| c.live) {
                deliver(state, &c.user, &m.package, &out);
            }
            let text = format!("{} couldn't keep {cur} ticks here, so it was lowered to {t} (auto)", m.name);
            p.note(text.clone());
            WARNINGS.insert(key.clone(), (now, text.clone(), cur, None));
            let tick = if t == m.conf.tick_hz { None } else { Some(t) };
            TICK_SET.insert(key.clone(), (tick, true));
            let (st, pkg, game) = (state.clone(), m.package.clone(), m.game.clone());
            tokio::spawn(async move {
                let _ = sqlx::query("INSERT OR REPLACE INTO game_rt_rates (package_id, game, tick_hz, auto) VALUES (?, ?, ?, 1)").bind(pkg).bind(game).bind(tick.map(|t| t as i64)).execute(&st.db).await;
            });
            tell = Some(text);
        }
    }
    if let Some(text) = tell {
        let note = json!({ "package": m.package, "game": m.game, "match": mid, "text": text, "tick_hz": m.rates.tick_hz, "suggest": suggest });
        let st = state.clone();
        tokio::spawn(async move {
            let ids = super::store::manager_ids(&st).await;
            st.hub.send_users(&ids, "GAME_SERVER_WARNING", &note);
        });
    }
}

/// Round trips for members in a match (the gateway's ping): user -> (when, ms)
static RTT: Lazy<DashMap<String, (i64, i64)>> = Lazy::new(Default::default);

pub fn in_match(uid: &str) -> bool {
    USER_MATCH.contains_key(uid)
}

pub fn set_rtt(uid: &str, ms: i64) {
    if (0..60_000).contains(&ms) {
        RTT.insert(uid.to_string(), (now_ms(), ms));
    }
}

fn rtt_of(uid: &str) -> Option<i64> {
    RTT.get(uid).filter(|x| now_ms() - x.0 < 3 * RTT_PING_MS as i64 + 1000).map(|x| x.1)
}

/// A member's round trip to this Llamble (to pick the host with the best connection).
pub fn rtt(uid: &str) -> Option<i64> {
    rtt_of(uid)
}

/// Is there room here for another Llamble-run match ("Both, Llamble chooses"): the game's
/// server isn't stopped, fewer matches than LLAMBLE_GAME_LOCAL_MAX (default 64) run here, and
/// this computer isn't overloaded (load under its CPUs).
pub fn has_room(package: &str) -> bool {
    if disabled(package) {
        return false;
    }
    let max: usize = std::env::var("LLAMBLE_GAME_LOCAL_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let local = MATCHES.iter().filter(|m| PROCS.get(&m.proc).map(|p| !p.hosted()).unwrap_or(false)).count();
    if local >= max {
        return false;
    }
    let h = host_info();
    let cpus = h["cpus"].as_f64().unwrap_or(1.0);
    h["load"][0].as_f64().map(|l| l < cpus).unwrap_or(true)
}

/// Keep a state for a player-hosted match's next host (from `handoff`).
pub fn set_checkpoint(mid: &str, st: Value) {
    if let Some(mut m) = MATCHES.get_mut(mid) {
        m.checkpoint = Some(st);
    }
}

/// The rates a match runs at (for the players' `start`).
pub fn rates_of(mid: &str) -> Option<Rates> {
    MATCHES.get(mid).map(|m| m.rates)
}

/// Standings rows: up to 64 objects of up to 12 short scalar fields, 8 KB in all.
pub fn clean_rows(v: &Value) -> Option<Value> {
    let a = v.as_array()?;
    if a.len() > STANDINGS_ROWS {
        return None;
    }
    let mut out = vec![];
    for r in a {
        let o = r.as_object()?;
        let mut row = serde_json::Map::new();
        for (k, x) in o.iter().take(12) {
            let k: String = k.chars().take(24).collect();
            let x = match x {
                Value::String(s) => json!(s.chars().take(40).collect::<String>()),
                Value::Number(_) | Value::Bool(_) | Value::Null => x.clone(),
                _ => continue,
            };
            row.insert(k, x);
        }
        out.push(Value::Object(row));
    }
    let out = Value::Array(out);
    if out.to_string().len() > STANDINGS_MAX {
        return None;
    }
    Some(out)
}

/// A log line from a game server: kept 7 days for staff, 64 KB per match.
fn log_line(state: &Shared, p: &Arc<Proc>, mid: Option<&str>, v: &Value) {
    let level: String = v["level"].as_str().unwrap_or("info").chars().filter(|c| c.is_ascii_alphanumeric()).take(10).collect();
    let text: String = v["text"].as_str().unwrap_or("").chars().take(2000).collect();
    if text.is_empty() {
        return;
    }
    let n = text.len() + level.len();
    let over = match mid.and_then(|m| MATCHES.get_mut(m)) {
        Some(mut m) => {
            m.log_bytes += n;
            m.log_bytes > LOG_PER_MATCH
        }
        None => p.log_bytes.fetch_add(n, Ordering::Relaxed) + n > LOG_PER_MATCH,
    };
    if over {
        return;
    }
    let (st, pkg, ver, mid) = (state.clone(), p.package.clone(), p.version.clone(), mid.map(String::from));
    tokio::spawn(async move {
        let _ = sqlx::query("INSERT INTO game_server_logs (package_id, version, match_id, at, level, text) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(pkg)
            .bind(ver)
            .bind(mid)
            .bind(now_ms())
            .bind(level)
            .bind(text)
            .execute(&st.db)
            .await;
    });
}

fn out_size(o: &Out) -> u64 {
    match o {
        Out::Json { msg, .. } => msg["d"].to_string().len() as u64,
        Out::Bin { bytes, .. } => bytes.len().saturating_sub(12) as u64,
    }
}

/// A snap or message from the game server to its members: forwarded at once. Only sizes and the
/// abuse ceiling (per member and stream for snaps, per match for messages) stop one.
fn route(state: &Shared, p: &Arc<Proc>, mid: &str, v: &Value, snap: bool) {
    let Some(mut m) = MATCHES.get_mut(mid) else { return };
    let cap = if snap { SNAP_MAX } else { MSG_MAX };
    let what = if snap { "a snap" } else { "a message" };
    let stream = v["stream"].as_u64();
    if stream.map(|s| s >= STREAMS).unwrap_or(false) {
        p.note(format!("{what} for match {mid} dropped: stream is 0 to 15"));
        return;
    }
    // binary (b: base64) or JSON (d)
    let bin: Option<Vec<u8>> = match v["b"].as_str() {
        Some(b64) => match B64S.decode(b64) {
            Ok(b) => Some(b),
            Err(_) => {
                p.note(format!("{what} for match {mid} dropped: b isn't base64"));
                return;
            }
        },
        None => None,
    };
    let size = bin.as_ref().map(|b| b.len()).unwrap_or_else(|| v["d"].to_string().len());
    if snap {
        m.meter.total.snaps += 1;
    } else {
        m.meter.total.msgs += 1;
    }
    m.meter.total.bytes_in += size as u64;
    if size > cap {
        m.meter.total.drop_size += 1;
        p.note(format!("{what} for match {mid} dropped: {size} bytes is over the {} KB cap", cap / 1024));
        return;
    }
    let now = now_ms();
    if !snap && !m.msgs.take(now) {
        m.meter.total.drop_abuse += 1;
        if now - m.noted_at >= 5000 {
            m.noted_at = now;
            p.note(format!("messages for match {mid} dropped: over {} a second", ceiling(m.rates.snap_hz)));
        }
        return;
    }
    let full = snap && v["full"].as_bool() == Some(true);
    let st = stream.unwrap_or(0) as u8;
    let out = match &bin {
        Some(b) => {
            let from = v["from"].as_u64().filter(|f| *f < 255).map(|f| f as u8).unwrap_or(FROM_SERVER);
            let flags = (if snap { 0 } else { F_RELIABLE }) | (if full { F_FULL } else { 0 });
            let tick = if snap { v["tick"].as_u64().unwrap_or(0) as u32 } else { 0 };
            // a full snap must arrive: it's never replaced by a newer frame in a slow socket
            Out::Bin { key: (from as u16) << 8 | st as u16, reliable: !snap || full, bytes: bin_frame(flags, st, from, m.hash, tick, b).into() }
        }
        None => {
            let mut msg = if snap {
                json!({ "op": "rt_snap", "session": mid, "tick": v["tick"], "d": v["d"], "full": full })
            } else {
                json!({ "op": "rt_msg", "session": mid, "d": v["d"] })
            };
            if let Some(s) = stream {
                msg["stream"] = json!(s);
            }
            Out::Json { msg, key: 0x1_0000 | (FROM_SERVER as u32) << 8 | st as u32, reliable: !snap || full }
        }
    };
    let osize = out_size(&out);
    let package = m.package.clone();
    let delay = m.delay_ms;
    let snap_ceil = ceiling(m.rates.snap_hz);
    let mut late = vec![];
    let mut over = false;
    for c in targets(&m, &v["to"]) {
        let Some(conn) = m.conns.get_mut(&c) else { continue };
        if !conn.live || conn.direct {
            // direct: the host sends it to them itself
            continue;
        }
        if snap {
            if full {
                conn.needs_full = false;
            } else if conn.needs_full {
                continue;
            } else if !conn.snaps.entry(st).or_insert_with(|| Bucket::new(snap_ceil, snap_ceil)).take(now) {
                // past the abuse ceiling (a full snap always goes)
                conn.meter.total.drop_abuse += 1;
                over = true;
                continue;
            }
            conn.meter.total.snaps += 1;
        } else {
            conn.meter.total.msgs += 1;
        }
        conn.meter.total.bytes_out += osize;
        if conn.slot.is_none() && delay > 0 {
            late.push((now + delay, conn.user.clone(), out.clone()));
        } else {
            deliver(state, &conn.user, &package, &out);
        }
    }
    if over {
        m.meter.total.drop_abuse += 1;
        if now - m.noted_at >= 5000 {
            m.noted_at = now;
            p.note(format!("snaps for match {mid} dropped: over {snap_ceil} a second to one player on one stream"));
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

/// What a member sent: JSON (`d`) or a binary payload.
enum Payload {
    Json(Value),
    Bin(Vec<u8>),
}

/// The gateway's `game_rt {package, msg}`: rt_input (continuous state plus one-shot `events`)
/// or rt_send (reliable).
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
    if let Some(s) = msg["session"].as_str() {
        if s != mid {
            // an older game's message
            return;
        }
    }
    let stream = match &msg["stream"] {
        Value::Null => None,
        x => match x.as_u64().filter(|s| *s < STREAMS) {
            Some(s) => Some(s as u8),
            None => return,
        },
    };
    let slot_claim = msg.get("slot").filter(|s| !s.is_null()).map(|s| s.as_u64());
    // one-shot actions ride along as an events array; never coalesced away
    let events = msg["events"].as_array().filter(|a| !a.is_empty()).map(|a| Value::Array(a.clone()));
    accept(state, &auth.id, &mid, Some(package), op == "rt_send", stream, msg["seq"].clone(), slot_claim, Payload::Json(msg["d"].clone()), events, false);
}

/// A binary frame on the gateway socket (docs/REALTIME_PROTOCOL.md section 10):
/// version 1, flags (bit 0 reliable), stream, byte 3 (bit 0: has events, a one-shot action
/// that must never be replaced), u32 session hash, u32 seq, payload.
pub async fn from_app_bin(state: &Shared, auth: &AuthUser, b: &[u8]) {
    if !super::enabled(state) || b.len() < 12 || b[0] != BIN_VER || b[2] as u64 >= STREAMS {
        return;
    }
    let Some(mid) = USER_MATCH.get(&auth.id).map(|x| x.clone()) else { return };
    let hash = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    if hash != session_hash(&mid) {
        // an older game's frame
        return;
    }
    let seq = u32::from_le_bytes([b[8], b[9], b[10], b[11]]);
    accept(state, &auth.id, &mid, None, b[1] & F_RELIABLE != 0, Some(b[2]), json!(seq), None, Payload::Bin(b[12..].to_vec()), None, b[3] & B_EVENTS != 0);
}

#[allow(clippy::too_many_arguments)]
fn accept(state: &Shared, uid: &str, mid: &str, package: Option<&str>, reliable: bool, stream: Option<u8>, seq: Value, slot_claim: Option<Option<u64>>, payload: Payload, events: Option<Value>, bin_events: bool) {
    let mut kick = None;
    {
        let Some(mut guard) = MATCHES.get_mut(mid) else { return };
        let m = &mut *guard;
        if package.map(|p| p != m.package).unwrap_or(false) {
            return;
        }
        let Some(p) = PROCS.get(&m.proc).map(|p| p.clone()) else { return };
        let Some(cid) = m.by_user.get(uid).cloned() else { return };
        let (input_hz, pkg) = (m.rates.input_hz, m.package.clone());
        let Some(conn) = m.conns.get_mut(&cid) else { return };
        if !conn.live {
            return;
        }
        let err = |code: &str, message: &str| send_rt(state, uid, &pkg, &json!({ "op": "error", "session": mid, "code": code, "message": message }));
        let Some(slot) = conn.slot else {
            if !conn.told_watching {
                conn.told_watching = true;
                err("watching", "You're watching this game");
            }
            return;
        };
        if let Some(s) = slot_claim {
            if s != Some(slot as u64) {
                err("bad_slot", "That isn't your slot");
                return;
            }
        }
        let now = now_ms();
        if now - conn.win_start >= 1000 {
            conn.win_start = now;
            conn.win_drops = 0;
        }
        let is_bin = matches!(payload, Payload::Bin(_));
        let (mut size, data) = match payload {
            Payload::Json(d) => (d.to_string().len(), ("d", d)),
            Payload::Bin(b) => (b.len(), ("b", json!(B64S.encode(&b)))),
        };
        if let Some(e) = &events {
            size += e.to_string().len();
        }
        // abuse: one count per input over the ceiling (or too big)
        let mut abuse = 0u32;
        if !reliable {
            if size > (if is_bin { BIN_MAX } else { INPUT_MAX }) {
                conn.meter.total.drop_size += 1;
                abuse += 1;
            } else {
                let mut line = json!({ "op": "input", "match": mid, "conn": cid, "seq": seq });
                line[data.0] = data.1;
                if let Some(s) = stream {
                    line["stream"] = json!(s);
                }
                if let Some(e) = events {
                    line["events"] = e;
                }
                if bin_events {
                    line["has_events"] = json!(true);
                }
                let Conn { streams, unrel, bytes, meter, .. } = conn;
                let st = streams.entry(stream.unwrap_or(0)).or_insert_with(|| InStream::new(input_hz));
                if !st.waiting() && Conn::room(st, unrel, bytes, now, size) {
                    // the normal case: straight on
                    meter.total.inputs += 1;
                    meter.total.bytes_in += size as u64;
                    p.oneway(&line);
                } else {
                    // over the ceiling: it waits; continuous state is latest-wins, events never go
                    abuse += 1;
                    if bin_events {
                        st.event_frames.push_back((line, size));
                        if st.event_frames.len() > EVENT_FRAMES_MAX {
                            st.event_frames.pop_front();
                            meter.total.drop_abuse += 1;
                        }
                    } else {
                        if let Some((old, _)) = st.pending.take() {
                            meter.total.drop_abuse += 1 + merge_events(&old, &mut line);
                        }
                        let size = line.to_string().len().min(size + EVENTS_MAX * 64);
                        st.pending = Some((line, size));
                    }
                    conn.flush(&p, now);
                }
            }
        } else if size > (if is_bin { BIN_MAX } else { SEND_MAX }) {
            conn.meter.total.drop_size += 1;
            if is_bin {
                err("too_big", "That message is too big");
            }
            abuse += 1;
        } else if !conn.rel.has(now, 1.0) || !conn.bytes.has(now, size as f64) {
            conn.meter.total.drop_abuse += 1;
            if now - conn.told_rate >= 1000 {
                conn.told_rate = now;
                err("rt_rate", "Too many messages: that one wasn't sent");
            }
            abuse += 1;
        } else {
            conn.rel.take(now);
            conn.bytes.take_n(now, size as f64);
            conn.meter.total.sends += 1;
            conn.meter.total.bytes_in += size as u64;
            let mut line = json!({ "op": "msg", "match": mid, "conn": cid });
            line[data.0] = data.1;
            if let Some(s) = stream {
                line["stream"] = json!(s);
            }
            p.oneway(&line);
        }
        if abuse > 0 {
            conn.win_drops += abuse;
            let warned = conn.warned_at.map(|t| now - t < WARN_MS).unwrap_or(false);
            if !warned {
                if conn.win_drops >= WARN_DROPS {
                    conn.warned_at = Some(now);
                    conn.drops_since_warn = 0;
                    err("rate_limited", "The game is sending too much. Slow down or you'll be removed.");
                }
            } else {
                conn.drops_since_warn += abuse;
                if conn.drops_since_warn >= KICK_DROPS {
                    kick = Some(p);
                }
            }
        }
    }
    if let Some(p) = kick {
        p.note(format!("a player in match {mid} was removed for sending too much"));
        leave(mid, uid, "kicked");
        let _ = EVENTS.0.send(Ev::Kick { m: mid.to_string(), user: uid.to_string() });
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
        let mut stopped = vec![];
        let mut timed_out = vec![];
        // every second: the live readout's rates
        let second = n % 100 == 0;
        // inputs that waited over the abuse ceiling, and delayed spectator messages
        for mut e in MATCHES.iter_mut() {
            let key = e.key().clone();
            let m = e.value_mut();
            let p = PROCS.get(&m.proc).map(|p| p.clone());
            if let Some(p) = &p {
                for c in m.conns.values_mut() {
                    if c.streams.values().any(|s| s.waiting()) {
                        c.flush(p, now);
                    }
                }
            }
            if second {
                m.meter.roll();
                for c in m.conns.values_mut() {
                    let d = state.hub.rt_dropped(&c.user);
                    let base = *c.backed_base.get_or_insert(d);
                    c.meter.total.drop_backed = d.saturating_sub(base);
                    c.meter.roll();
                }
            }
            while m.delayed.front().map(|x| x.0 <= now).unwrap_or(false) {
                let (_, u, msg) = m.delayed.pop_front().unwrap();
                // still in the match and not away
                let live = m.by_user.get(&u).and_then(|c| m.conns.get(c)).map(|c| c.live).unwrap_or(false);
                if live {
                    deliver(&state, &u, &m.package, &msg);
                }
            }
            if m.stop_at.map(|t| t <= now).unwrap_or(false) {
                stopped.push((key.clone(), m.stop_why.clone()));
            } else if m.stop_at.is_none() && m.max_ms > 0 && m.play_from.map(|t| now - t >= m.max_ms).unwrap_or(false) {
                timed_out.push(key);
            }
        }
        for mid in timed_out {
            stop(&mid, None, "time");
        }
        for (mid, why) in stopped {
            if let Some(n) = forget(&mid) {
                if let Some(p) = PROCS.get(&n) {
                    p.note(format!("match {mid} didn't end within 10 s of stop: closed"));
                    p.fire(json!({ "op": "close", "match": mid }));
                }
                let _ = EVENTS.0.send(Ev::Stopped { m: mid, why });
            }
        }
        if n % 100 == 0 {
            idle_sweep(&state).await;
        }
        if n % 360_000 == 1 {
            let _ = sqlx::query("DELETE FROM game_server_logs WHERE at < ?").bind(now - LOG_KEEP_MS).execute(&state.db).await;
        }
    }
}

async fn idle_sweep(state: &Shared) {
    let now = now_ms();
    let mut idle: Vec<Arc<Proc>> = PROCS
        .iter()
        .filter(|p| p.alive() && !p.hosted())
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

/// This computer: how many CPUs, and the load (1, 5 and 15 minutes; Linux).
fn host_info() -> Value {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let load: Option<Vec<f64>> = std::fs::read_to_string("/proc/loadavg").ok().map(|s| s.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect());
    json!({ "cpus": cpus, "load": load })
}

/// A process's CPU use since the last look, in percent of one CPU (Linux): pid -> (when, ticks)
static CPU: Lazy<DashMap<u32, (i64, u64)>> = Lazy::new(Default::default);

fn cpu_pct(pid: Option<u32>) -> Option<f64> {
    let pid = pid?;
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &s[s.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    let ticks: u64 = f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?;
    #[cfg(target_os = "linux")]
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    #[cfg(not(target_os = "linux"))]
    let hz = 100.0;
    let now = now_ms();
    let prev = CPU.insert(pid, (now, ticks));
    let (at, t0) = prev?;
    let dt = (now - at) as f64 / 1000.0;
    if dt < 0.2 {
        return None;
    }
    Some(((ticks.saturating_sub(t0)) as f64 / hz / dt * 1000.0).round() / 10.0)
}

fn rate_json(c: &Count) -> Value {
    json!({
        "snaps": c.snaps, "msgs": c.msgs, "inputs": c.inputs, "sends": c.sends, "bytes_in": c.bytes_in, "bytes_out": c.bytes_out,
        "dropped": c.dropped(),
    })
}

/// The live readout of one match: its rates, the server's perf, what came from the server and,
/// per member, round trip, what they got and sent each second, and what was dropped and why.
fn match_readout(mid: &str, m: &Match) -> Value {
    let mut members: Vec<Value> = m
        .conns
        .values()
        .map(|c| {
            json!({
                "name": c.name, "slot": c.slot, "live": c.live, "rtt_ms": rtt_of(&c.user),
                "per_s": rate_json(&c.meter.rate), "total": rate_json(&c.meter.total),
            })
        })
        .collect();
    members.sort_by_key(|x| x["slot"].as_u64().unwrap_or(u64::MAX));
    let warning = WARNINGS.get(&set_key(&m.package, &m.game)).map(|w| json!({ "at": w.0, "text": w.1, "tick_hz": w.2, "suggest": w.3 }));
    let fresh = m.perf.as_ref().filter(|(at, _)| now_ms() - at < 20_000);
    json!({
        "match": mid, "package": m.package, "game": m.game, "name": m.name, "process": m.proc,
        "rates": m.rates.json(), "auto": m.auto,
        "recommended": { "tick_hz": m.conf.tick_hz, "snap_hz": m.conf.snap_hz, "input_hz": m.conf.input_hz, "tick_range": [m.conf.tick_min, m.conf.tick_max] },
        "perf": fresh.map(|x| x.1.clone()), "perf_at": fresh.map(|x| x.0),
        "behind": fresh.map(|x| x.1["behind"].as_bool() == Some(true)).unwrap_or(false),
        "warning": warning,
        "server": { "per_s": rate_json(&m.meter.rate), "total": rate_json(&m.meter.total) },
        "members": members,
    })
}

/// The live readout for every running real-time match, and this computer's CPUs and load.
pub fn readout() -> Value {
    let mut ms: Vec<Value> = MATCHES.iter().map(|e| match_readout(e.key(), e.value())).collect();
    ms.sort_by(|a, b| a["match"].as_str().cmp(&b["match"].as_str()));
    json!({ "matches": ms, "host": host_info() })
}

/// A game's tick rate settings here, for the admin panel.
fn game_rates(package: &str, m: &Value) -> Vec<Value> {
    let games = m["games"].as_array().cloned().unwrap_or_default();
    games
        .iter()
        .filter_map(|g| {
            let id = g["id"].as_str()?;
            let c = conf_for(m, id)?;
            let (chosen, auto) = tick_setting(package, id);
            let (r, _) = rates(package, id, &c);
            let warning = WARNINGS.get(&set_key(package, id)).map(|w| json!({ "at": w.0, "text": w.1, "tick_hz": w.2, "suggest": w.3 }));
            Some(json!({
                "id": id, "name": g["name"].as_str().unwrap_or(id), "tick_hz": c.tick_hz, "tick_range": [c.tick_min, c.tick_max],
                "snap_hz": c.snap_hz, "input_hz": c.input_hz, "chosen": chosen, "auto": auto, "rates": r.json(), "warning": warning,
                "steps": TICK_STEPS.iter().copied().filter(|t| *t >= c.tick_min && *t <= c.tick_max).chain([c.tick_min, c.tick_max, c.tick_hz]).collect::<std::collections::BTreeSet<u32>>(),
            }))
        })
        .collect()
}

/// The admin sets a game's tick rate (null: the recommended one) and auto.
pub async fn set_rates(state: &Shared, package: &str, game: &str, tick: Option<u32>, auto: bool) -> Result<Value, String> {
    let manifest: Option<String> = sqlx::query_scalar("SELECT manifest FROM game_packages WHERE id = ? AND active = 1").bind(package).fetch_optional(&state.db).await.ok().flatten();
    let m: Value = manifest.and_then(|s| serde_json::from_str(&s).ok()).ok_or("That game isn't installed")?;
    let c = conf_for(&m, game).ok_or("That game has no real-time server")?;
    let r = set_tick(state, package, game, &c, tick, auto).await?;
    // the pre-game worlds and the next matches pick it up; running matches keep theirs
    Ok(json!({ "ok": true, "rates": r.json(), "chosen": tick_setting(package, game).0, "auto": auto }))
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
                let mut r = MATCHES.get(mid).map(|m| match_readout(mid, &m)).unwrap_or_else(|| json!({ "match": mid }));
                let conns = MATCHES.get(mid).map(|m| m.conns.values().filter(|c| c.live).count()).unwrap_or(0);
                r["conns"] = json!(conns);
                r["tick"] = ticks.get(mid).cloned().unwrap_or(Value::Null);
                r
            })
            .collect();
        out.push(json!({
            "kind": if p.hosted() { "player_hosted" } else { "dedicated" }, "host": p.link.as_ref().map(|l| l.user.clone()), "lobby": p.link.as_ref().map(|l| l.lobby.clone()), "process": p.n, "pid": p.pid, "package": p.package, "version": p.version,
            "engine": p.engine.lock().unwrap().clone(), "started": p.started, "matches": matches, "capacity": p.cap,
            "memory_kb": rss_kb(p.pid).await, "stopping": p.stopping.load(Ordering::Relaxed), "stderr": p.tail(STDERR_LINES),
            "network_blocked": p.netns, "cpu_pct": cpu_pct(p.pid),
        }));
    }
    for (package, version, pid, tables, netns) in super::referee::running() {
        out.push(json!({ "kind": "referee", "pid": pid, "package": package, "version": version, "tables": tables, "memory_kb": rss_kb(pid).await, "network_blocked": netns, "cpu_pct": cpu_pct(pid) }));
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
            "referee": has_referee(&m), "dedicated": is_dedicated(&m),
            "on": off.is_none(), "off_since": off.as_ref().map(|x| x.0), "off_reason": off.map(|x| x.1),
            "last_crash": crash.as_ref().map(|x| x.0), "crash_stderr": crash.map(|x| x.1).unwrap_or_default(),
            "crashes_recent": CRASHES.get(&id).map(|c| c.iter().filter(|t| now_ms() - **t < CRASH_WINDOW_MS).count()).unwrap_or(0),
            "games": game_rates(&id, &m),
        }));
    }
    // has this system been able to block a game server's network and lock it out of
    // Llamble's files (None: none started yet)
    let net = *NET_LOCKED.lock().unwrap();
    let files = *FILES_LOCKED.lock().unwrap();
    json!({ "servers": out, "packages": packages, "network_blocked": net, "files_locked": files, "host": host_info() })
}

/// A package's game server log lines (the last 7 days, newest first), for staff.
pub async fn logs(state: &Shared, package: &str) -> Value {
    let rows: Vec<(String, Option<String>, i64, String, String)> = sqlx::query_as("SELECT version, match_id, at, level, text FROM game_server_logs WHERE package_id = ? AND at >= ? ORDER BY id DESC LIMIT 1000")
        .bind(package)
        .bind(now_ms() - LOG_KEEP_MS)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
    let lines: Vec<Value> = rows.into_iter().map(|(v, m, at, level, text)| json!({ "version": v, "match": m, "at": at, "level": level, "text": text })).collect();
    json!({ "lines": lines })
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
