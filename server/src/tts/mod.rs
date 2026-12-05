//! Llamble's speech engine: one text-to-speech service for everything that talks.
//!
//! Ming-3.0-tts-0.5B is the default voice (the Rust port's `worker` mode: the model loads once,
//! then one JSON request per line). It runs on this computer's GPU through Vulkan when the
//! container can use one, else on the CPU. Kokoro (sherpa-onnx, CPU) stays as an optional
//! light voice: the fallback for live speech when Ming is busy or slow, and the only voice
//! when Ming isn't installed. With neither, speech is captions only.
//!
//! Everything that wants speech goes through one scheduler (sched.rs): game lines due now,
//! Llamble's live answers, game lines made ahead, then background work (voicemail greetings,
//! "Hear it"). The owner picks games first or Llamble first, and a max share for games. The
//! engine's real speed is measured on every line; when it can't keep up, Llamble's live
//! answers fall back (Kokoro, else text) and say so, and games are told (`voice_status`) so
//! they plan fewer lines or use captions. It recovers by itself.
//!
//! Games ask through their game server (games.rs, SPEECH_PROTOCOL.md in the SDK). Lines a
//! game marks shared, and its warm-up lines (warm.rs, made only when the engine is idle), are
//! kept on disk for every match (shared.rs).
pub mod audio;
pub mod games;
pub mod lines;
pub mod presets;
pub mod sched;
pub mod shared;
pub mod warm;

use crate::error::{new_id, now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use axum::Json;
use dashmap::DashMap;
use futures::StreamExt;
use once_cell::sync::Lazy;
use presets::Preset;
use sched::{Class, Health, Job, Policy, Sched};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex as StdMutex;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, Notify, RwLock};

// ---------------------------------------------------------------- settings

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct TtsSettings {
    /// generated voices (Ming): on downloads the model and uses it
    pub enabled: bool,
    /// the main voice: ming | kokoro
    pub engine: String,
    /// Kokoro installed as the light voice (fallback)
    pub kokoro: bool,
    /// where Ming runs: auto (this computer's GPU if the container has one, else CPU) | gpu | cpu | off (captions only)
    pub device: String,
    /// voice cloning in presets (with a permission confirmation each time)
    pub cloning: bool,
    /// who goes first when both wait: games | llamble
    pub first: String,
    /// the most of the engine games may use while Llamble's speech waits (percent)
    pub games_max_share: u32,
    /// games may ask for speech at all
    pub game_voices: bool,
    /// per match: new lines due now a minute
    pub lines_per_min: u32,
    /// per match: new lines made ahead a minute (lines already in a cache are free)
    pub ahead_lines_per_min: u32,
    pub max_chars: u32,
    /// engine time per match (seconds)
    pub match_budget_s: u32,
    /// clips each player gets per match (then captions)
    pub clips_per_player: u32,
    /// the preset Llamble's own voice uses ("Hey Llamble", greetings) with Ming
    pub assistant_preset: String,
    /// the shared voice cache on disk (game lines marked shared, and warm-up), in MB
    pub shared_cache_mb: u32,
    /// make games' fixed lines (their package's speech.warm) when the engine is idle (off
    /// unless the owner turns it on; it can't run when no lines are kept)
    pub warm_up: bool,
    /// how long saved voice lines (the shared cache) are kept: until_full (the least recently
    /// used go when it's full) | days (lines not used in keep_days go) | none (nothing is kept)
    pub keep_lines: String,
    /// with keep_lines = days: 1..365
    pub keep_days: u32,
}

impl Default for TtsSettings {
    fn default() -> Self {
        TtsSettings {
            enabled: false,
            engine: "ming".into(),
            kokoro: true,
            device: "auto".into(),
            cloning: false,
            first: "games".into(),
            games_max_share: 70,
            game_voices: true,
            lines_per_min: 20,
            ahead_lines_per_min: 120,
            max_chars: 200,
            match_budget_s: 300,
            clips_per_player: 400,
            assistant_preset: "calm".into(),
            shared_cache_mb: 500,
            warm_up: false,
            keep_lines: "until_full".into(),
            keep_days: 30,
        }
    }
}

pub const MAX_CHARS: u32 = 200;

static SETTINGS: Lazy<StdMutex<TtsSettings>> = Lazy::new(Default::default);

pub fn settings() -> TtsSettings {
    SETTINGS.lock().unwrap().clone()
}

async fn load_settings(state: &Shared) -> TtsSettings {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'tts'").fetch_optional(&state.db).await.ok().flatten();
    v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

fn policy(s: &TtsSettings) -> Policy {
    Policy { games_first: s.first != "llamble", games_max_share: (s.games_max_share.clamp(10, 100) as f64) / 100.0, ..Default::default() }
}

fn tidy(mut s: TtsSettings) -> Result<TtsSettings, String> {
    if !["ming", "kokoro"].contains(&s.engine.as_str()) {
        return Err("engine is ming or kokoro".into());
    }
    if !["auto", "gpu", "cpu", "off"].contains(&s.device.as_str()) {
        return Err("device is auto, gpu, cpu or off".into());
    }
    if !["games", "llamble"].contains(&s.first.as_str()) {
        return Err("first is games or llamble".into());
    }
    s.games_max_share = s.games_max_share.clamp(10, 100);
    s.lines_per_min = s.lines_per_min.clamp(1, 120);
    s.ahead_lines_per_min = s.ahead_lines_per_min.clamp(1, 600);
    s.max_chars = s.max_chars.clamp(20, MAX_CHARS);
    s.match_budget_s = s.match_budget_s.clamp(1, 3600);
    s.clips_per_player = s.clips_per_player.clamp(10, 5000);
    s.shared_cache_mb = s.shared_cache_mb.clamp(10, 100_000);
    if !["until_full", "days", "none"].contains(&s.keep_lines.as_str()) {
        return Err("keep_lines is until_full, days or none".into());
    }
    s.keep_days = s.keep_days.clamp(1, 365);
    if presets::default_by_id(&s.assistant_preset).is_none() && !s.assistant_preset.starts_with("i:") {
        s.assistant_preset = "calm".into();
    }
    Ok(s)
}

pub async fn migrate(pool: &sqlx::SqlitePool) -> anyhow::Result<()> {
    sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS voice_presets (
    id TEXT PRIMARY KEY,
    scope TEXT NOT NULL,
    owner TEXT,
    preset TEXT NOT NULL,
    kid_safe INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS voice_presets_scope ON voice_presets(scope, owner);
"#,
    )
    .execute(pool)
    .await?;
    // "Game voices" for each person: 0 = muted, 100 = full
    crate::db::add_column(pool, "users", "game_voice_volume", "INTEGER NOT NULL DEFAULT 100").await?;
    Ok(())
}

// ---------------------------------------------------------------- models on disk

pub const MING_REPO: &str = "inclusionAI/Ming-3.0-tts-0.5b";

fn ming_bin() -> PathBuf {
    std::env::var("LLAMBLE_MING_BIN").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/opt/ming/ming-tts-wgpu"))
}
fn hf() -> String {
    std::env::var("LLAMBLE_HF_ENDPOINT").unwrap_or_else(|_| "https://huggingface.co".into()).trim_end_matches('/').to_string()
}
fn ming_dir(state: &Shared) -> PathBuf {
    state.cfg.data_dir.join("voice").join("ming-3.0-tts-0.5b")
}
pub fn ming_ready(state: &Shared) -> bool {
    let d = ming_dir(state);
    d.join(".complete").exists() && d.join("model.safetensors").exists()
}
fn kokoro_ok(state: &Shared) -> bool {
    settings().kokoro && crate::voicebot::tts_available(state)
}

#[derive(Serialize, Clone, Default)]
pub struct Status {
    /// idle | downloading | ready | error
    pub ming: String,
    pub file: Option<String>,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub error: Option<String>,
    /// stopped | loading | ready | failed
    pub worker: String,
    /// where Ming runs now (gpu, cpu)
    pub device: Option<String>,
    pub worker_error: Option<String>,
}
static STATUS: Lazy<RwLock<Status>> = Lazy::new(|| RwLock::new(Status { ming: "idle".into(), worker: "stopped".into(), ..Default::default() }));
static DONE: AtomicU64 = AtomicU64::new(0);
static DL: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));

/// Files in the model repo we don't need (docs, pictures, sample audio).
fn skip_file(p: &str) -> bool {
    let l = p.to_lowercase();
    [".md", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".mp4", ".mp3", ".gitattributes", ".pdf"].iter().any(|e| l.ends_with(e)) || l.starts_with("assets/") || l.starts_with("examples/")
}

/// Download Ming when it's turned on (in the background), and Kokoro when it's wanted.
pub fn ensure_models(state: Shared) {
    tokio::spawn(async move {
        let s = settings();
        if s.kokoro && s.enabled {
            crate::voicebot::ensure_models(state.clone());
        }
        let _g = DL.lock().await;
        if !(s.enabled && s.engine == "ming") || ming_ready(&state) {
            let mut st = STATUS.write().await;
            st.ming = if ming_ready(&state) { "ready" } else { "idle" }.into();
            return;
        }
        let mut result = fetch_ming(&state).await;
        for wait in [5u64, 30, 120] {
            match &result {
                Err(e) if transient(e) => {
                    tracing::info!("speech model download hiccup ({e:#}); retrying in {wait}s");
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    result = fetch_ming(&state).await;
                }
                _ => break,
            }
        }
        let mut st = STATUS.write().await;
        st.file = None;
        match result {
            Ok(()) => {
                st.ming = "ready".into();
                st.error = None;
                drop(st);
                games::health_changed();
            }
            Err(e) => {
                tracing::warn!("speech model download failed: {e:#}");
                st.ming = "error".into();
                st.error = Some(format!("couldn't download the voice model: {e:#}"));
            }
        }
    });
}

fn transient(e: &anyhow::Error) -> bool {
    match e.downcast_ref::<reqwest::Error>() {
        Some(r) => r.is_timeout() || r.is_connect() || r.is_body() || r.is_request() || r.status().is_some_and(|s| s.is_server_error() || s.as_u16() == 429),
        None => false,
    }
}

async fn fetch_ming(state: &Shared) -> anyhow::Result<()> {
    let dir = ming_dir(state);
    tokio::fs::create_dir_all(&dir).await?;
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).build()?;
    let mut req = client.get(format!("{}/api/models/{MING_REPO}/tree/main?recursive=1", hf()));
    if let Ok(t) = std::env::var("HF_TOKEN") {
        req = req.bearer_auth(t);
    }
    let list: Vec<Value> = req.send().await?.error_for_status()?.json().await?;
    let files: Vec<(String, u64)> = list
        .iter()
        .filter(|f| f["type"] == "file")
        .filter_map(|f| Some((f["path"].as_str()?.to_string(), f["lfs"]["size"].as_u64().or(f["size"].as_u64()).unwrap_or(0))))
        .filter(|(p, _)| !skip_file(p) && !p.contains("..") && !p.starts_with('/'))
        .collect();
    if !files.iter().any(|f| f.0 == "model.safetensors") {
        anyhow::bail!("the model repo has no model.safetensors");
    }
    let total: u64 = files.iter().map(|f| f.1).sum();
    {
        let mut st = STATUS.write().await;
        st.ming = "downloading".into();
        st.total_bytes = total;
        st.error = None;
    }
    DONE.store(0, Ordering::Relaxed);
    for (path, size) in files {
        let dst = dir.join(&path);
        if let Some(p) = dst.parent() {
            tokio::fs::create_dir_all(p).await?;
        }
        if tokio::fs::metadata(&dst).await.map(|m| m.len() == size || size == 0).unwrap_or(false) {
            DONE.fetch_add(size, Ordering::Relaxed);
            continue;
        }
        STATUS.write().await.file = Some(path.clone());
        download(&client, &format!("{}/{MING_REPO}/resolve/main/{path}", hf()), &dst).await?;
    }
    tokio::fs::write(dir.join(".complete"), b"ok").await?;
    Ok(())
}

async fn download(client: &reqwest::Client, url: &str, dst: &std::path::Path) -> anyhow::Result<()> {
    let part = dst.with_extension("part");
    let have = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
    let mut req = client.get(url);
    if let Ok(t) = std::env::var("HF_TOKEN") {
        req = req.bearer_auth(t);
    }
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let res = req.send().await?.error_for_status()?;
    let resume = have > 0 && res.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    if resume {
        DONE.fetch_add(have, Ordering::Relaxed);
    }
    let mut out = tokio::fs::OpenOptions::new().create(true).write(true).append(resume).truncate(!resume).open(&part).await?;
    let mut stream = res.bytes_stream();
    while let Some(c) = stream.next().await {
        let c = c?;
        out.write_all(&c).await?;
        DONE.fetch_add(c.len() as u64, Ordering::Relaxed);
    }
    out.flush().await?;
    tokio::fs::rename(&part, dst).await?;
    Ok(())
}

// ---------------------------------------------------------------- the Ming worker

struct Worker {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    rx: mpsc::UnboundedReceiver<Value>,
    next: u64,
    last_used: i64,
}

static WORKER: Lazy<tokio::sync::Mutex<Option<Worker>>> = Lazy::new(|| tokio::sync::Mutex::new(None));
/// what the worker was started with (a change restarts it)
static WORKER_KEY: Lazy<StdMutex<String>> = Lazy::new(Default::default);

fn idle_unload_ms() -> i64 {
    std::env::var("LLAMBLE_TTS_IDLE_UNLOAD_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(15 * 60 * 1000)
}

/// The device to ask the worker for.
fn device_for(s: &TtsSettings) -> String {
    match s.device.as_str() {
        "cpu" => "cpu".into(),
        "gpu" => "gpu".into(),
        // a GPU the container can open (the NAS's graphics or a card), else the CPU
        _ => {
            let dev = std::path::Path::new("/dev/dri/renderD128");
            if dev.exists() && std::fs::OpenOptions::new().read(true).write(true).open(dev).is_ok() {
                "gpu".into()
            } else {
                "cpu".into()
            }
        }
    }
}

async fn spawn_worker(state: &Shared, device: &str) -> anyhow::Result<Worker> {
    let bin = ming_bin();
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.arg("worker").arg("--model_path").arg(ming_dir(state)).arg("--device").arg(device);
    if let Some(tn) = bin.parent().map(|p| p.join("tn_data")).filter(|p| p.exists()) {
        cmd.env("MING_TN_DIR", tn);
    }
    cmd.env("MING_PIPELINE_CACHE_DIR", state.cfg.data_dir.join("voice").join("ming-cache"));
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| anyhow::anyhow!("no stderr"))?;
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            // protocol lines carry the marker; the rest is the inference log
            if let Some(j) = l.trim().strip_prefix("@@MING@@") {
                if let Ok(v) = serde_json::from_str::<Value>(j) {
                    let _ = tx.send(v);
                }
            }
        }
    });
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            tracing::debug!("ming: {l}");
        }
    });
    {
        let mut st = STATUS.write().await;
        st.worker = "loading".into();
        st.worker_error = None;
    }
    let load_s = std::env::var("LLAMBLE_TTS_LOAD_S").ok().and_then(|v| v.parse().ok()).unwrap_or(600u64);
    let ready = tokio::time::timeout(Duration::from_secs(load_s), async {
        while let Some(v) = rx.recv().await {
            if v["event"] == "ready" {
                return true;
            }
        }
        false
    })
    .await;
    if !matches!(ready, Ok(true)) {
        let _ = child.start_kill();
        anyhow::bail!("the voice engine didn't start on {device}");
    }
    let mut st = STATUS.write().await;
    st.worker = "ready".into();
    st.device = Some(device.to_string());
    Ok(Worker { child, stdin, rx, next: 1, last_used: now_ms() })
}

async fn stop_worker() {
    if let Some(mut w) = WORKER.lock().await.take() {
        let _ = w.stdin.write_all(b"{\"cmd\":\"shutdown\"}\n").await;
        let _ = tokio::time::timeout(Duration::from_secs(3), w.child.wait()).await;
        let _ = w.child.start_kill();
    }
    let mut st = STATUS.write().await;
    st.worker = "stopped".into();
    st.device = None;
}

/// Text -> WAV with Ming.
async fn ming_say(state: &Shared, p: &Preset, text: &str, est_ms: i64) -> Result<Vec<u8>, String> {
    let s = settings();
    let want = device_for(&s);
    let key = format!("{}|{want}", ming_dir(state).display());
    let mut g = WORKER.lock().await;
    let alive = g.as_mut().map(|w| w.child.try_wait().map(|x| x.is_none()).unwrap_or(false)).unwrap_or(false);
    if !alive || *WORKER_KEY.lock().unwrap() != key {
        if let Some(mut w) = g.take() {
            let _ = w.child.start_kill();
        }
        let w = match spawn_worker(state, &want).await {
            Ok(w) => w,
            // no usable GPU after all: the CPU
            Err(e) if want != "cpu" => {
                tracing::info!("speech: {e:#}; trying the CPU");
                spawn_worker(state, "cpu").await.map_err(|e| e.to_string())?
            }
            Err(e) => {
                let mut st = STATUS.write().await;
                st.worker = "failed".into();
                st.worker_error = Some(e.to_string());
                return Err("engine_error".into());
            }
        };
        *WORKER_KEY.lock().unwrap() = key;
        *g = Some(w);
    }
    let w = g.as_mut().unwrap();
    let clone_path = if p.mode == "clone" { Some(crate::api::files::file_path(state, &p.clone_file).display().to_string()) } else { None };
    let mut req = presets::ming_request(p, text, clone_path.as_deref());
    let out = std::env::temp_dir().join(format!("llamble-ming-{}.wav", new_id()));
    let id = w.next.to_string();
    w.next += 1;
    req["id"] = json!(id);
    req["output"] = json!(out.display().to_string());
    if w.stdin.write_all(format!("{req}\n").as_bytes()).await.is_err() {
        g.take();
        return Err("engine_error".into());
    }
    let limit = Duration::from_millis((est_ms * 6).clamp(30_000, 300_000) as u64);
    let answer = tokio::time::timeout(limit, async {
        while let Some(v) = w.rx.recv().await {
            if v["id"].as_str() == Some(&id) {
                return Some(v);
            }
        }
        None
    })
    .await;
    w.last_used = now_ms();
    let v = match answer {
        Ok(Some(v)) => v,
        _ => {
            // stuck or gone: start it fresh next time
            if let Some(mut w) = g.take() {
                let _ = w.child.start_kill();
            }
            STATUS.write().await.worker = "stopped".into();
            let _ = tokio::fs::remove_file(&out).await;
            return Err("engine_error".into());
        }
    };
    let bytes = tokio::fs::read(&out).await;
    let _ = tokio::fs::remove_file(&out).await;
    if v["ok"] != true {
        tracing::info!("speech: the engine refused a line: {}", v["error"]);
        return Err("engine_error".into());
    }
    bytes.map_err(|_| "engine_error".to_string())
}

// ---------------------------------------------------------------- the queue

#[derive(Clone)]
pub struct Clip {
    /// 16-bit PCM mono WAV
    pub wav: Vec<u8>,
    pub ms: i64,
    /// ming | kokoro
    pub engine: &'static str,
    /// engine time it took (ms)
    pub took_ms: i64,
}

pub struct Req {
    pub class: Class,
    pub owner: Option<String>,
    pub preset: Preset,
    pub text: String,
    pub deadline: Option<i64>,
    /// made-ahead lines: wanted by then (ordering only)
    pub need_by: Option<i64>,
}

struct Want {
    req: Req,
    tx: oneshot::Sender<Result<Clip, String>>,
}

fn recover_ms() -> i64 {
    std::env::var("LLAMBLE_TTS_RECOVER_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(30_000)
}

static SCHED: Lazy<StdMutex<Sched>> = Lazy::new(|| StdMutex::new(Sched::new(Policy::default(), recover_ms())));
static WANTS: Lazy<DashMap<u64, Want>> = Lazy::new(Default::default);
static NEXT: AtomicU64 = AtomicU64::new(1);
static WAKE: Lazy<Notify> = Lazy::new(Notify::new);

/// What does the work: ming | kokoro | none (captions only).
pub fn engine_now(state: &Shared) -> &'static str {
    let s = settings();
    if s.device == "off" {
        return "none";
    }
    if s.enabled && s.engine == "ming" && ming_ready(state) && ming_bin().exists() {
        return "ming";
    }
    if kokoro_ok(state) {
        return "kokoro";
    }
    "none"
}

pub fn estimate(chars: usize) -> i64 {
    SCHED.lock().unwrap().estimate(now_ms(), chars)
}

pub fn health() -> Health {
    SCHED.lock().unwrap().health(now_ms())
}

/// Put a line in the queue. The answer comes on the receiver.
pub fn submit(req: Req) -> (u64, oneshot::Receiver<Result<Clip, String>>) {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    let now = now_ms();
    {
        let mut s = SCHED.lock().unwrap();
        let est = s.estimate(now, req.text.chars().count());
        s.push(Job { id, class: req.class, owner: req.owner.clone(), est_ms: est, enq: now, deadline: req.deadline, need_by: req.need_by });
    }
    WANTS.insert(id, Want { req, tx });
    WAKE.notify_one();
    (id, rx)
}

/// Take a queued line out (it hasn't started). Its receiver gets "canceled".
pub fn cancel(id: u64) -> bool {
    let gone = SCHED.lock().unwrap().remove(id).is_some();
    if gone {
        if let Some((_, w)) = WANTS.remove(&id) {
            let _ = w.tx.send(Err("canceled".into()));
        }
    }
    gone
}

/// A line made ahead is wanted now: move it up.
pub fn hurry(id: u64, deadline: Option<i64>) {
    if SCHED.lock().unwrap().reclass(id, Class::GameNow, deadline) {
        WAKE.notify_one();
    }
}

/// A line riding along with a queued one wants it by `at`: the earlier wins.
pub fn need_by(id: u64, at: i64) {
    SCHED.lock().unwrap().need_by(id, at);
}

/// Nothing queued or running: the warm-up may ask for a line.
pub fn idle() -> bool {
    SCHED.lock().unwrap().idle()
}

/// When a match's queued lines should all be made, from now (ms).
pub fn eta_owner(owner: &str) -> i64 {
    SCHED.lock().unwrap().eta_owner(now_ms(), owner)
}

/// A match closed: its queued lines go.
pub fn drop_owner(owner: &str) {
    let gone = SCHED.lock().unwrap().remove_owner(owner);
    for j in gone {
        if let Some((_, w)) = WANTS.remove(&j.id) {
            let _ = w.tx.send(Err("canceled".into()));
        }
    }
}

async fn synth(state: &Shared, w: &Req, est_ms: i64) -> Result<Clip, String> {
    let engine = engine_now(state);
    let wav = match engine {
        "ming" => ming_say(state, &w.preset, &w.text, est_ms).await?,
        "kokoro" => crate::voicebot::speak(state, &presets::strip_tags(&w.text, &[]), w.preset.kokoro_voice, w.preset.speed).await.map_err(|_| "engine_error".to_string())?,
        _ => return Err("not_available".into()),
    };
    let (wav, ms) = audio::normalize(&wav).ok_or_else(|| "engine_error".to_string())?;
    Ok(Clip { wav, ms, engine: if engine == "ming" { "ming" } else { "kokoro" }, took_ms: 0 })
}

async fn executor(state: Shared) {
    loop {
        let now = now_ms();
        let (late, job) = {
            let mut s = SCHED.lock().unwrap();
            let late = s.expired(now);
            (late, s.start(now))
        };
        for j in late {
            if let Some((_, w)) = WANTS.remove(&j.id) {
                let _ = w.tx.send(Err("late".into()));
            }
        }
        let Some(job) = job else {
            tokio::select! {
                _ = WAKE.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
            // the model holds a lot of memory: let it go when nobody has talked for a while
            let idle = WORKER.try_lock().ok().and_then(|g| g.as_ref().map(|w| now_ms() - w.last_used > idle_unload_ms())).unwrap_or(false);
            if idle {
                stop_worker().await;
            }
            continue;
        };
        let Some((_, want)) = WANTS.remove(&job.id) else {
            SCHED.lock().unwrap().finish(now_ms(), None);
            continue;
        };
        let before = health();
        let mut res = synth(&state, &want.req, job.est_ms).await;
        let audio_ms = res.as_ref().ok().map(|c| c.ms);
        let took = SCHED.lock().unwrap().finish(now_ms(), audio_ms).map(|x| x.1).unwrap_or(0);
        if let Ok(c) = res.as_mut() {
            c.took_ms = took;
        }
        let _ = want.tx.send(res);
        let after = health();
        if (before.fast, before.live_ok, before.games_ok) != (after.fast, after.live_ok, after.games_ok) {
            tracing::info!("speech: rtf {:.2}, fast {}, live {}, games {}", after.rtf, after.fast, after.live_ok, after.games_ok);
        }
        games::health_changed();
    }
}

/// Speak and wait (background and previews).
pub async fn speak(req: Req, wait: Duration) -> Result<Clip, String> {
    let (id, rx) = submit(req);
    match tokio::time::timeout(wait, rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err("engine_error".into()),
        Err(_) => {
            cancel(id);
            Err("late".into())
        }
    }
}

/// The preset Llamble's own voice uses with Ming.
pub async fn assistant_preset(state: &Shared) -> Preset {
    let id = settings().assistant_preset;
    resolve(state, &id, None, None).await.unwrap_or_else(|| presets::default_by_id("calm").unwrap())
}

/// Kokoro voice (from the Voice AI settings or a greeting) -> Ming's closest built-in voice.
pub fn ming_voice_for_kokoro(v: i64) -> &'static str {
    match crate::voicebot::VOICES.get(v.max(0) as usize).map(|x| x.0).unwrap_or("af") {
        id if id.starts_with("bf") => "UK_Charlotte",
        id if id.starts_with("bm") || id.starts_with("am") => "UK_George",
        _ => "US_Emma",
    }
}

/// What live speech did: the WAV (if any), which voice, and a note to show when it fell back.
pub struct Live {
    pub wav: Option<Vec<u8>>,
    pub engine: &'static str,
    pub note: Option<String>,
}

/// Llamble's live answers ("Hey Llamble"): Ming when it can keep up; else Kokoro (if
/// installed), else text only, and it says so.
pub async fn speak_live(state: &Shared, text: &str, kokoro_voice: i64, speed: f64) -> Live {
    let engine = engine_now(state);
    let h = health();
    if engine == "ming" && h.live_ok {
        let mut p = assistant_preset(state).await;
        if settings().assistant_preset == "calm" {
            p.voice = ming_voice_for_kokoro(kokoro_voice).into();
        }
        p.speed = speed;
        p.kokoro_voice = kokoro_voice;
        let r = speak(Req { class: Class::Live, owner: None, preset: p, text: text.into(), deadline: Some(now_ms() + sched::LIVE_MAX_WAIT_MS + 1000), need_by: None }, Duration::from_secs(60)).await;
        if let Ok(c) = r {
            return Live { wav: Some(c.wav), engine: c.engine, note: None };
        }
    }
    // busy, slow or not there: the light voice, then text
    let why = if engine == "ming" { "My main voice is busy right now" } else { "" };
    if kokoro_ok(state) && settings().device != "off" {
        if let Ok(w) = crate::voicebot::speak(state, text, kokoro_voice, speed).await {
            let note = (!why.is_empty()).then(|| format!("{why}, so I'm using my light voice."));
            return Live { wav: audio::normalize(&w).map(|x| x.0).or(Some(w)), engine: "kokoro", note };
        }
    }
    let note = if why.is_empty() { None } else { Some(format!("{why}, so I'm answering in text.")) };
    Live { wav: None, engine: "none", note }
}

/// Is any voice ready (for greetings)?
pub fn any_ready(state: &Shared) -> bool {
    engine_now(state) != "none"
}

/// Background speech (greetings): the main voice in the assistant's preset (Ming's voice
/// picked from the Kokoro voice), or Kokoro. `wait`: how long the caller can wait.
pub async fn speak_bg(state: &Shared, text: &str, kokoro_voice: i64, speed: f64, class: Class, wait: Duration) -> Result<Clip, String> {
    let mut p = assistant_preset(state).await;
    p.voice = ming_voice_for_kokoro(kokoro_voice).into();
    p.mode = "builtin".into();
    p.kokoro_voice = kokoro_voice;
    p.speed = speed;
    speak(Req { class, owner: None, preset: p, text: text.into(), deadline: None, need_by: None }, wait).await
}

// ---------------------------------------------------------------- presets: where they live

/// A preset by id: Llamble's defaults, then the instance's (`i:<id>`), a server's (`s:<id>`,
/// when `guild` matches), a person's (`p:<id>`, when `user` matches).
pub async fn resolve(state: &Shared, id: &str, guild: Option<&str>, user: Option<&str>) -> Option<Preset> {
    if let Some(p) = presets::default_by_id(id) {
        return Some(p);
    }
    let row: Option<(String, Option<String>, String)> = sqlx::query_as("SELECT scope, owner, preset FROM voice_presets WHERE id = ?").bind(id).fetch_optional(&state.db).await.ok().flatten();
    let (scope, owner, preset) = row?;
    let ok = match scope.as_str() {
        "instance" => true,
        "server" => guild.is_some() && owner.as_deref() == guild,
        "personal" => user.is_some() && owner.as_deref() == user,
        _ => false,
    };
    if !ok {
        return None;
    }
    let mut p: Preset = serde_json::from_str(&preset).ok()?;
    p.id = id.to_string();
    Some(p)
}

#[derive(Deserialize)]
pub struct ListQ {
    pub guild: Option<String>,
}

/// GET /api/voices/presets?guild= — the presets you may use (kids: kid-safe only).
pub async fn list_presets(State(state): State<Shared>, auth: AuthUser, Query(q): Query<ListQ>) -> ApiResult<Json<Value>> {
    let mut out: Vec<Value> = presets::defaults().into_iter().map(|p| json!({ "scope": "llamble", "preset": p })).collect();
    let rows: Vec<(String, String, Option<String>, String)> = sqlx::query_as("SELECT id, scope, owner, preset FROM voice_presets ORDER BY created_at").fetch_all(&state.db).await?;
    for (id, scope, owner, preset) in rows {
        let mine = match scope.as_str() {
            "instance" => true,
            "server" => q.guild.is_some() && owner == q.guild && crate::perms::require_guild(&state.db, q.guild.as_deref().unwrap(), &auth.id, 0).await.is_ok(),
            "personal" => owner.as_deref() == Some(auth.id.as_str()),
            _ => false,
        };
        let Ok(mut p) = serde_json::from_str::<Preset>(&preset) else { continue };
        p.id = id;
        if mine {
            out.push(json!({ "scope": scope, "preset": p }));
        }
    }
    if auth.is_kid {
        out.retain(|x| x["preset"]["kid_safe"] == true);
    }
    let s = settings();
    Ok(Json(json!({ "presets": out, "cloning": s.cloning, "engine": engine_now(&state), "builtin_voices": presets::BUILTIN_VOICES.iter().map(|v| json!({"id": v.0, "label": v.1})).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
pub struct NewPreset {
    /// instance | server | personal
    pub scope: String,
    pub guild: Option<String>,
    pub preset: Value,
    /// cloning: "I have permission to use this voice"
    #[serde(default)]
    pub permission: bool,
}

/// POST /api/voices/presets
pub async fn create_preset(State(state): State<Shared>, auth: AuthUser, Json(req): Json<NewPreset>) -> ApiResult<Json<Value>> {
    let mut p = presets::clean(&req.preset).map_err(AppError::bad)?;
    let owner = match req.scope.as_str() {
        "instance" if auth.is_admin => None,
        "server" => {
            let g = req.guild.clone().ok_or_else(|| AppError::bad("which server?"))?;
            crate::perms::require_guild(&state.db, &g, &auth.id, crate::perms::MANAGE_GUILD).await?;
            Some(g)
        }
        "personal" => Some(auth.id.clone()),
        _ => return Err(AppError::forbidden()),
    };
    if auth.is_kid && !p.kid_safe {
        return Err(AppError::forbidden());
    }
    if p.mode == "clone" {
        if !settings().cloning {
            return Err(AppError::bad("voice cloning is off on this Llamble"));
        }
        if !req.permission {
            return Err(AppError::bad("confirm you have permission to use this person's voice"));
        }
        if auth.is_kid {
            return Err(AppError::forbidden());
        }
        let f: Option<(String, String)> = sqlx::query_as("SELECT uploader_id, mime FROM files WHERE id = ?").bind(&p.clone_file).fetch_optional(&state.db).await?;
        match f {
            Some((up, mime)) if up == auth.id && mime.starts_with("audio/") => {}
            _ => return Err(AppError::bad("use a recording you uploaded")),
        }
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voice_presets WHERE scope = ? AND owner IS ?").bind(&req.scope).bind(&owner).fetch_one(&state.db).await?;
    if n >= 50 {
        return Err(AppError::bad("that's the most presets here (50)"));
    }
    let id = format!("{}:{}", &req.scope[..1], new_id());
    p.id = id.clone();
    sqlx::query("INSERT INTO voice_presets (id, scope, owner, preset, kid_safe, created_by, created_at) VALUES (?,?,?,?,?,?,?)")
        .bind(&id)
        .bind(&req.scope)
        .bind(&owner)
        .bind(serde_json::to_string(&p).unwrap())
        .bind(p.kid_safe)
        .bind(&auth.id)
        .bind(now_ms())
        .execute(&state.db)
        .await?;
    Ok(Json(json!({ "scope": req.scope, "preset": p })))
}

/// DELETE /api/voices/presets/{id}
pub async fn delete_preset(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let row: Option<(String, Option<String>)> = sqlx::query_as("SELECT scope, owner FROM voice_presets WHERE id = ?").bind(&id).fetch_optional(&state.db).await?;
    let (scope, owner) = row.ok_or_else(AppError::not_found)?;
    match scope.as_str() {
        "instance" if auth.is_admin => {}
        "server" => {
            crate::perms::require_guild(&state.db, owner.as_deref().unwrap_or(""), &auth.id, crate::perms::MANAGE_GUILD).await?;
        }
        "personal" if owner.as_deref() == Some(auth.id.as_str()) => {}
        _ => return Err(AppError::forbidden()),
    }
    sqlx::query("DELETE FROM voice_presets WHERE id = ?").bind(&id).execute(&state.db).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Hear {
    /// a preset's id, or a preset to try before saving
    pub id: Option<String>,
    pub preset: Option<Value>,
    pub guild: Option<String>,
    pub text: Option<String>,
}

/// POST /api/voices/hear — "Hear it": the test line (or your words) in a preset (background).
pub async fn hear(State(state): State<Shared>, auth: AuthUser, Json(req): Json<Hear>) -> ApiResult<axum::response::Response> {
    let p = match (&req.id, &req.preset) {
        (Some(id), _) => resolve(&state, id, req.guild.as_deref(), Some(&auth.id)).await.ok_or_else(AppError::not_found)?,
        (None, Some(v)) => {
            let p = presets::clean(v).map_err(AppError::bad)?;
            if p.mode == "clone" {
                // a clone is heard only from a saved preset (it needed the permission)
                return Err(AppError::bad("save a cloned voice first"));
            }
            p
        }
        _ => return Err(AppError::bad("which voice?")),
    };
    if auth.is_kid && !p.kid_safe {
        return Err(AppError::forbidden());
    }
    let text = lines::clean_text(req.text.as_deref().unwrap_or(&p.test_line), MAX_CHARS as usize).map_err(|_| AppError::bad("write up to 200 characters"))?;
    if engine_now(&state) == "none" {
        return Err(AppError::bad("no voice is installed here yet (an admin turns them on in Voice AI)"));
    }
    let c = speak(Req { class: Class::Background, owner: None, preset: p, text, deadline: None, need_by: None }, Duration::from_secs(120)).await.map_err(|e| AppError::bad(format!("couldn't make it ({e})")))?;
    Ok(([("content-type", "audio/wav"), ("x-voice-engine", c.engine)], c.wav).into_response())
}

// ---------------------------------------------------------------- admin

fn status_json(state: &Shared, st: &Status) -> Value {
    let now = now_ms();
    let s = SCHED.lock().unwrap();
    let h = s.health(now);
    let (g, all) = s.usage(now);
    let queued: Vec<Value> = s.queued().map(|j| json!({ "class": j.class.name(), "est_ms": j.est_ms, "waited_ms": now - j.enq })).collect();
    json!({
        "download": st,
        "engine": engine_now(state),
        "installed": ming_bin().exists(),
        "kokoro_ready": crate::voicebot::tts_available(state),
        "rtf": (h.rtf * 100.0).round() / 100.0,
        "measured": s.rtf.measured(),
        "fast": h.fast,
        "live_ok": h.live_ok,
        "games_ok": h.games_ok,
        "games_share": if all > 0 { (g as f64 / all as f64 * 100.0).round() } else { 0.0 },
        "queue": queued,
        "queue_len": s.len(),
        "running": s.running().map(|j| j.class.name()),
        "matches": games::open_count(),
        "shared": shared::summary(),
        "warm": warm::summary(),
    })
}

/// GET /api/admin/voices
pub async fn get_admin(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let mut st = STATUS.read().await.clone();
    if st.ming == "downloading" {
        st.done_bytes = DONE.load(Ordering::Relaxed);
    } else if ming_ready(&state) {
        st.ming = "ready".into();
    }
    Ok(Json(json!({ "settings": settings(), "status": status_json(&state, &st), "defaults": presets::defaults() })))
}

/// PUT /api/admin/voices
pub async fn put_admin(State(state): State<Shared>, auth: AuthUser, Json(req): Json<Value>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let mut cur = serde_json::to_value(settings()).unwrap();
    if let (Some(c), Some(r)) = (cur.as_object_mut(), req.as_object()) {
        for (k, v) in r {
            if c.contains_key(k) {
                c.insert(k.clone(), v.clone());
            }
        }
    }
    let s: TtsSettings = serde_json::from_value(cur).map_err(|e| AppError::bad(e.to_string()))?;
    let s = tidy(s).map_err(AppError::bad)?;
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('tts', ?)").bind(serde_json::to_string(&s).unwrap()).execute(&state.db).await?;
    let (restart, keep) = {
        let old = settings();
        (old.device != s.device || old.engine != s.engine || (old.enabled && !s.enabled), old.keep_lines != s.keep_lines || old.keep_days != s.keep_days)
    };
    SCHED.lock().unwrap().policy = policy(&s);
    *SETTINGS.lock().unwrap() = s;
    if restart {
        stop_worker().await;
    }
    shared::set_cap(settings().shared_cache_mb as u64 * 1024 * 1024);
    if keep {
        let s = settings();
        tracing::info!("admin {}: keep voice lines set to {}{}", auth.id, s.keep_lines, if s.keep_lines == "days" { format!(" ({} days)", s.keep_days) } else { String::new() });
        shared::keep_changed().await;
    }
    warm::wake();
    ensure_models(state.clone());
    games::health_changed();
    get_admin(State(state), auth).await
}

/// GET /api/admin/voices/saved — saved voice lines (the shared cache) per game: how much
/// space each uses.
pub async fn saved(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let mut games = vec![];
    let (mut bytes, mut lines) = (0u64, 0usize);
    for (package, b, n) in shared::by_package() {
        let name = crate::games::active(&state, &package).await.and_then(|(_, m)| m["name"].as_str().map(String::from)).unwrap_or_else(|| package.clone());
        games.push(json!({ "package": package, "name": name, "bytes": b, "lines": n }));
        bytes += b;
        lines += n;
    }
    let s = settings();
    Ok(Json(json!({ "games": games, "bytes": bytes, "lines": lines, "keep_lines": s.keep_lines, "keep_days": s.keep_days })))
}

/// DELETE /api/admin/voices/saved/{package} — clear one game's saved voice lines. A match
/// playing them keeps what it has; lines asked for later are made again.
pub async fn clear_saved(auth: AuthUser, Path(package): Path<String>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let (n, b) = shared::clear(Some(&package)).await;
    tracing::info!("admin {}: cleared saved voice lines for {package} ({n} lines, {b} bytes)", auth.id);
    warm::wake();
    Ok(Json(json!({ "ok": true, "lines": n, "bytes": b })))
}

/// DELETE /api/admin/voices/saved — clear every game's saved voice lines.
pub async fn clear_all_saved(auth: AuthUser) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let (n, b) = shared::clear(None).await;
    tracing::info!("admin {}: cleared all saved voice lines ({n} lines, {b} bytes)", auth.id);
    warm::wake();
    Ok(Json(json!({ "ok": true, "lines": n, "bytes": b })))
}

#[derive(Deserialize)]
pub struct LiveTest {
    pub text: Option<String>,
}

/// POST /api/admin/voices/live-test — what "Hey Llamble" would sound like right now (which
/// voice it would use, and the note it shows when it falls back).
pub async fn live_test(State(state): State<Shared>, auth: AuthUser, Json(req): Json<LiveTest>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let text = lines::clean_text(req.text.as_deref().unwrap_or("Hi! This is how I sound right now."), MAX_CHARS as usize).map_err(|_| AppError::bad("write up to 200 characters"))?;
    let v = crate::voicebot::load_settings(&state).await;
    let l = speak_live(&state, &text, v.voice, v.speed).await;
    Ok(Json(json!({ "engine": l.engine, "note": l.note, "ms": l.wav.as_deref().map(audio::wav_ms) })))
}

#[derive(Deserialize)]
pub struct GuildVoices {
    pub game_voices: bool,
}

pub async fn guild_on(state: &Shared, gid: &str) -> bool {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?").bind(format!("tts_guild_off:{gid}")).fetch_optional(&state.db).await.ok().flatten();
    v.is_none()
}

/// PUT /api/guilds/{gid}/game-voices — a server's managers turn game voices off there.
pub async fn set_guild(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Json(req): Json<GuildVoices>) -> ApiResult<Json<Value>> {
    crate::perms::require_guild(&state.db, &gid, &auth.id, crate::perms::MANAGE_GUILD).await?;
    let key = format!("tts_guild_off:{gid}");
    if req.game_voices {
        sqlx::query("DELETE FROM settings WHERE key = ?").bind(&key).execute(&state.db).await?;
    } else {
        sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, '1')").bind(&key).execute(&state.db).await?;
    }
    games::guild_changed(&gid, req.game_voices);
    Ok(Json(json!({ "game_voices": req.game_voices })))
}

/// GET /api/guilds/{gid}/game-voices
pub async fn get_guild(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>) -> ApiResult<Json<Value>> {
    crate::perms::require_guild(&state.db, &gid, &auth.id, 0).await?;
    Ok(Json(json!({ "game_voices": guild_on(&state, &gid).await })))
}

#[derive(Deserialize)]
pub struct MyVolume {
    /// 0 (muted) .. 100
    pub volume: i64,
}

/// GET/PUT /api/users/@me/game-voices — your "Game voices" volume (0 mutes them: captions only).
pub async fn get_mine(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let v: i64 = sqlx::query_scalar("SELECT game_voice_volume FROM users WHERE id = ?").bind(&auth.id).fetch_one(&state.db).await?;
    Ok(Json(json!({ "volume": v })))
}
pub async fn set_mine(State(state): State<Shared>, auth: AuthUser, Json(req): Json<MyVolume>) -> ApiResult<Json<Value>> {
    let v = req.volume.clamp(0, 100);
    sqlx::query("UPDATE users SET game_voice_volume = ? WHERE id = ?").bind(v).bind(&auth.id).execute(&state.db).await?;
    games::volume_changed(&auth.id, v);
    Ok(Json(json!({ "volume": v })))
}

pub async fn boot(state: Shared) {
    let s = load_settings(&state).await;
    SCHED.lock().unwrap().policy = policy(&s);
    *SETTINGS.lock().unwrap() = s;
    {
        let mut st = STATUS.write().await;
        st.ming = if ming_ready(&state) { "ready" } else { "idle" }.into();
    }
    shared::load(state.cfg.data_dir.join("voice").join("shared"), settings().shared_cache_mb as u64 * 1024 * 1024).await;
    shared::start_expiry();
    tokio::spawn(executor(state.clone()));
    warm::start(state.clone());
    ensure_models(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_keep_settings() {
        let d = TtsSettings::default();
        // warm-up is off unless the owner turns it on; lines are kept until the cache is full
        assert!(!d.warm_up);
        assert_eq!((d.keep_lines.as_str(), d.keep_days), ("until_full", 30));
        // settings saved before these existed keep what they had and get the rest by default
        let old: TtsSettings = serde_json::from_str(r#"{"warm_up": true, "shared_cache_mb": 800}"#).unwrap();
        assert!(old.warm_up && old.shared_cache_mb == 800 && old.keep_lines == "until_full");
        let t = |k: &str, days: u32| tidy(TtsSettings { keep_lines: k.into(), keep_days: days, ..Default::default() });
        assert_eq!(t("days", 0).unwrap().keep_days, 1);
        assert_eq!(t("days", 9999).unwrap().keep_days, 365);
        assert!(t("none", 30).is_ok());
        assert!(t("forever", 30).is_err());
        // keep none: warm-up can't run, even when it's on
        assert!(!warm::may_run(&TtsSettings { warm_up: true, keep_lines: "none".into(), ..Default::default() }));
        assert!(warm::may_run(&TtsSettings { warm_up: true, ..Default::default() }));
        assert!(!warm::may_run(&TtsSettings::default()));
    }
}
