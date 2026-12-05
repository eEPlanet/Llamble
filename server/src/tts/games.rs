//! Games asking Llamble to speak (SDK: docs/SPEECH_PROTOCOL.md).
//!
//! A game server (llamble-rt/1) sends events on its stdout:
//!   voice_style {match, style, preset}       a name for a voice in this match
//!   say {match, line, style?, text, to?, priority?, ttl_s?, caption?}
//!   play {match, line, to?, at_ms?}          play a line made ahead
//!   cancel {match, line}
//! and gets one-way ops on its stdin:
//!   voice_ready {match, line, ms, cached}
//!   voice_failed {match, line?, style?, reason}
//!   voice_status {match, available, model, fast, reason?}   at the start and on every change
//!
//! Players get the clips through the same path as the game's other real-time messages
//! (`GAME_RT`): `voice_clip {session, line, text, ms, format, data?, play, delay_ms, volume}`,
//! `voice_play {session, line, delay_ms}` and `voice_stop {session, line}`. Llamble makes the
//! audio, so web players hear it too.
//!
//! Per match: clips are cached (the same voice and text again is instant), lines per minute,
//! characters per line, clips per player and engine time are capped (the owner's settings),
//! and lines a kid will hear are checked.
use super::lines::{self, Budget, LineGate};
use super::presets::{self, Preset};
use super::sched::Class;
use super::{settings, Clip};
use crate::error::now_ms;
use crate::games::rt;
use crate::state::Shared;
use base64::Engine as _;
use dashmap::DashMap;
use once_cell::sync::{Lazy, OnceCell};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const MAX_STYLES: usize = 32;
const MAX_PENDING: usize = 32;
const MAX_LINES: usize = 500;
const CACHE_CLIPS: usize = 200;
const CACHE_BYTES: usize = 32 * 1024 * 1024;
/// a clip bigger than this (encoded) isn't sent
const CLIP_MAX: usize = 1024 * 1024;
const NOW_TTL_S: i64 = 10;
const LINE_KEEP_MS: i64 = 10 * 60 * 1000;

pub struct GameClip {
    data: String,
    format: &'static str,
    ms: i64,
    bytes: usize,
}

struct Play {
    to: Value,
    at_ms: i64,
}

struct Line {
    key: String,
    text: String,
    to: Value,
    now: bool,
    caption: bool,
    kid_ok: bool,
    clip: Option<Arc<GameClip>>,
    failed: Option<String>,
    plays: Vec<Play>,
    /// conns that have its audio
    has: HashSet<String>,
    at: i64,
}

struct Pending {
    job: u64,
    est: i64,
    lines: Vec<String>,
}

struct MatchVoice {
    package: String,
    guild: Option<String>,
    guild_on: bool,
    styles: HashMap<String, Preset>,
    lines: HashMap<String, Line>,
    pending: HashMap<String, Pending>,
    cache: HashMap<String, Arc<GameClip>>,
    cache_order: VecDeque<String>,
    gate: LineGate,
    budget: Budget,
    per_conn: HashMap<String, u32>,
    kids: HashMap<String, bool>,
    manifest_voices: Vec<Preset>,
    sent: Option<(bool, &'static str, bool, Option<&'static str>)>,
}

enum Msg {
    Open { mid: String, package: String, version: String },
    Close { mid: String },
    Event { mid: String, v: Value },
    Done { mid: String, key: String, res: Result<(Arc<GameClip>, i64), String> },
    Health,
    Guild { gid: String, on: bool },
}

static TX: OnceCell<mpsc::UnboundedSender<Msg>> = OnceCell::new();
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// each person's "Game voices" volume (0..100)
static VOLUMES: Lazy<DashMap<String, i64>> = Lazy::new(Default::default);

fn send(m: Msg) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(m);
    }
}

/// A real-time match started (its game server answered `create`).
pub fn opened(mid: &str, package: &str, version: &str) {
    send(Msg::Open { mid: mid.into(), package: package.into(), version: version.into() });
}

/// The match is gone: its lines and clips go.
pub fn closed(mid: &str) {
    send(Msg::Close { mid: mid.into() });
}

/// A speech event from a match's game server.
pub fn event(mid: &str, v: &Value) {
    send(Msg::Event { mid: mid.into(), v: v.clone() });
}

/// The engine's state may have changed: games hear about it (voice_status) if it did.
pub fn health_changed() {
    send(Msg::Health);
}

pub fn guild_changed(gid: &str, on: bool) {
    send(Msg::Guild { gid: gid.into(), on });
}

pub fn volume_changed(uid: &str, v: i64) {
    VOLUMES.insert(uid.into(), v);
}

pub fn open_count() -> usize {
    OPEN.load(Ordering::Relaxed)
}

pub fn start(state: Shared) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    if TX.set(tx).is_err() {
        return;
    }
    tokio::spawn(async move {
        let mut matches: HashMap<String, MatchVoice> = HashMap::new();
        while let Some(m) = rx.recv().await {
            handle(&state, &mut matches, m).await;
            OPEN.store(matches.len(), Ordering::Relaxed);
        }
    });
    // recovery happens with no lines too (the speed estimate drifts back): look every 2 s
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            send(Msg::Health);
        }
    });
}

fn to_server(mid: &str, op: &str, mut v: Value) {
    v["op"] = json!(op);
    v["match"] = json!(mid);
    rt::to_server(mid, v);
}

fn failed(mid: &str, line: Option<&str>, reason: &str) {
    let mut v = json!({ "reason": reason });
    if let Some(l) = line {
        v["line"] = json!(l);
    }
    to_server(mid, "voice_failed", v);
}

fn status_of(state: &Shared, mv: &MatchVoice) -> (bool, &'static str, bool, Option<&'static str>) {
    let engine = super::engine_now(state);
    if !settings().game_voices {
        return (false, engine, false, Some("off"));
    }
    if !mv.guild_on {
        return (false, engine, false, Some("off_here"));
    }
    if engine == "none" {
        return (false, engine, false, Some("no_voice"));
    }
    if !mv.budget.left() {
        return (false, engine, false, Some("budget"));
    }
    let h = super::health();
    if !h.games_ok {
        return (false, engine, false, Some("busy"));
    }
    (true, engine, h.fast, None)
}

fn push_status(state: &Shared, mid: &str, mv: &mut MatchVoice) {
    mv.budget.max_ms = settings().match_budget_s as i64 * 1000;
    let st = status_of(state, mv);
    if mv.sent == Some(st) {
        return;
    }
    mv.sent = Some(st);
    let mut v = json!({ "available": st.0, "model": st.1, "fast": st.2 });
    if let Some(r) = st.3 {
        v["reason"] = json!(r);
    }
    to_server(mid, "voice_status", v);
}

async fn volume_of(state: &Shared, uid: &str) -> i64 {
    if let Some(v) = VOLUMES.get(uid) {
        return *v;
    }
    let v: i64 = sqlx::query_scalar("SELECT game_voice_volume FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten().unwrap_or(100);
    VOLUMES.insert(uid.into(), v);
    v
}

async fn is_kid(state: &Shared, mv: &mut MatchVoice, uid: &str) -> bool {
    if let Some(k) = mv.kids.get(uid) {
        return *k;
    }
    let k = crate::kids::is_kid(state, uid).await;
    mv.kids.insert(uid.into(), k);
    k
}

fn style_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn line_id(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() && s.len() <= 64 => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A style's preset: the game's own (`voices` in its manifest, used as shipped), Llamble's
/// defaults, the instance's (`i:...`), the lobby's server's (`s:...`), or one described
/// right there (an object; no clones).
async fn preset_for(state: &Shared, mv: &MatchVoice, p: &Value) -> Option<Preset> {
    match p {
        Value::String(id) => {
            if let Some(x) = mv.manifest_voices.iter().find(|x| &x.id == id) {
                return Some(x.clone());
            }
            if id.starts_with("p:") {
                return None;
            }
            super::resolve(state, id, mv.guild.as_deref(), None).await
        }
        Value::Object(_) => presets::clean(p).ok().filter(|x| x.mode != "clone"),
        _ => None,
    }
}

/// Send a line to players: the clip (or its caption), to play now or keep.
async fn deliver(state: &Shared, mid: &str, mv: &mut MatchVoice, line_id: &str, to: &Value, play: bool, at_ms: i64) {
    let Some(line) = mv.lines.get(line_id) else { return };
    let (text, kid_ok, clip, has) = (line.text.clone(), line.kid_ok, line.clip.clone(), line.has.clone());
    // a voice that isn't kid-safe (a preset not marked so): kids get the words only
    let voice_kid_safe = !line.key.starts_with('!');
    let delay = rt::spectator_delay_ms(mid);
    let cap = settings().clips_per_player;
    let mut got: Vec<String> = vec![];
    for t in rt::voice_targets(mid, to) {
        let kid = is_kid(state, mv, &t.user).await;
        if kid && !kid_ok {
            // a line that isn't for kids: kids get nothing (not even the words)
            continue;
        }
        let mut d = (at_ms - rt::rtt(&t.user).unwrap_or(0) / 2).max(0);
        if t.spectator {
            d += delay;
        }
        let vol = volume_of(state, &t.user).await;
        let kid_voice_ok = !kid || voice_kid_safe;
        if play && has.contains(&t.conn) {
            rt::send_member(state, &t.user, &mv.package, &json!({ "op": "voice_play", "session": mid, "line": line_id, "delay_ms": d }));
            continue;
        }
        let mut m = json!({
            "op": "voice_clip", "session": mid, "line": line_id, "text": text, "play": play, "delay_ms": d,
            "volume": (vol as f64) / 100.0,
        });
        let sent_n = mv.per_conn.get(&t.conn).copied().unwrap_or(0);
        match &clip {
            Some(c) if vol > 0 && kid_voice_ok && sent_n < cap => {
                m["data"] = json!(c.data);
                m["format"] = json!(c.format);
                m["ms"] = json!(c.ms);
                *mv.per_conn.entry(t.conn.clone()).or_default() += 1;
                got.push(t.conn.clone());
            }
            _ => {
                // captions only: no voice here, muted, the player's clip limit, or no audio
                if !play {
                    continue;
                }
                m["ms"] = json!((text.chars().count() as i64) * 60);
                m["caption_only"] = json!(true);
            }
        }
        rt::send_member(state, &t.user, &mv.package, &m);
    }
    if let Some(l) = mv.lines.get_mut(line_id) {
        l.has.extend(got);
    }
}

fn gc(mv: &mut MatchVoice) {
    let now = now_ms();
    let pending: HashSet<String> = mv.pending.values().flat_map(|p| p.lines.iter().cloned()).collect();
    mv.lines.retain(|id, l| pending.contains(id) || now - l.at < LINE_KEEP_MS);
    while mv.lines.len() > MAX_LINES {
        let Some(old) = mv.lines.iter().filter(|(id, _)| !pending.contains(*id)).min_by_key(|(_, l)| l.at).map(|(k, _)| k.clone()) else { break };
        mv.lines.remove(&old);
    }
}

fn cache_put(mv: &mut MatchVoice, key: &str, c: Arc<GameClip>) {
    mv.cache.insert(key.to_string(), c);
    mv.cache_order.push_back(key.to_string());
    let mut bytes: usize = mv.cache.values().map(|c| c.bytes).sum();
    while mv.cache.len() > CACHE_CLIPS || bytes > CACHE_BYTES {
        let Some(k) = mv.cache_order.pop_front() else { break };
        if let Some(c) = mv.cache.remove(&k) {
            bytes -= c.bytes;
        }
    }
}

async fn on_say(state: &Shared, mid: &str, mv: &mut MatchVoice, v: &Value) {
    let Some(id) = line_id(&v["line"]) else {
        failed(mid, None, "bad_line");
        return;
    };
    if mv.pending.values().any(|p| p.lines.contains(&id)) {
        failed(mid, Some(&id), "duplicate");
        return;
    }
    let now_class = v["priority"].as_str() != Some("ahead");
    let caption = v["caption"].as_bool() != Some(false);
    let to = if v["to"].is_null() { json!("all") } else { v["to"].clone() };
    let s = settings();
    let text = match lines::clean_text(v["text"].as_str().unwrap_or(""), s.max_chars as usize) {
        Ok(t) => t,
        Err(r) => {
            failed(mid, Some(&id), r);
            return;
        }
    };
    let style = v["style"].as_str().unwrap_or("narrator");
    let preset = match mv.styles.get(style) {
        Some(p) => p.clone(),
        None => match presets::default_by_id(style) {
            Some(p) => p,
            None => {
                failed(mid, Some(&id), "unknown_style");
                return;
            }
        },
    };
    let speak_text = presets::strip_tags(&text, &preset.allowed_tags);
    let fp = presets::fingerprint(&preset);
    let key = format!("{}{}", if preset.kid_safe { "" } else { "!" }, lines::cache_key(&fp, &speak_text));
    // a line kids hear: checked
    let kid_ok = lines::kid_safe(&text);
    if !kid_ok {
        // everyone it's for is a kid: not made at all
        let targets = rt::voice_targets(mid, &to);
        let mut adult = false;
        for t in &targets {
            if !is_kid(state, mv, &t.user).await {
                adult = true;
            }
        }
        if !targets.is_empty() && !adult {
            failed(mid, Some(&id), "kid_safe");
            return;
        }
    }
    mv.lines.insert(
        id.clone(),
        Line { key: key.clone(), text: text.clone(), to: to.clone(), now: now_class, caption, kid_ok, clip: None, failed: None, plays: vec![], has: HashSet::new(), at: now_ms() },
    );
    gc(mv);
    // the same voice and words again: instant
    if let Some(c) = mv.cache.get(&key).cloned() {
        mv.lines.get_mut(&id).unwrap().clip = Some(c.clone());
        to_server(mid, "voice_ready", json!({ "line": id, "ms": c.ms, "cached": true }));
        deliver(state, mid, mv, &id, &to, now_class, 0).await;
        return;
    }
    // already being made for another line: ride along
    if let Some(p) = mv.pending.get_mut(&key) {
        p.lines.push(id.clone());
        if now_class {
            super::hurry(p.job, Some(now_ms() + v["ttl_s"].as_i64().unwrap_or(NOW_TTL_S).clamp(1, 120) * 1000));
        }
        return;
    }
    // the owner's limits as they are now
    mv.gate.per_min = s.lines_per_min as usize;
    mv.budget.max_ms = s.match_budget_s as i64 * 1000;
    let st = status_of(state, mv);
    let refuse = if !st.0 {
        Some(st.3.unwrap_or("not_available"))
    } else if mv.pending.len() >= MAX_PENDING {
        Some("busy")
    } else if !mv.gate.allow(now_ms()) {
        Some("rate_limited")
    } else {
        None
    };
    let est = super::estimate(speak_text.chars().count());
    let refuse = refuse.or_else(|| (!mv.budget.reserve(est)).then_some("budget"));
    if let Some(r) = refuse {
        fail_line(state, mid, mv, &id, r).await;
        return;
    }
    let ttl = v["ttl_s"].as_i64().map(|t| t.clamp(1, 600));
    let deadline = if now_class { Some(now_ms() + ttl.unwrap_or(NOW_TTL_S) * 1000) } else { ttl.map(|t| now_ms() + t * 1000) };
    let (job, rx) = super::submit(super::Req { class: if now_class { Class::GameNow } else { Class::GameAhead }, owner: Some(mid.to_string()), preset, text: speak_text, deadline });
    mv.pending.insert(key.clone(), Pending { job, est, lines: vec![id] });
    let (mid2, key2) = (mid.to_string(), key);
    tokio::spawn(async move {
        let res = match rx.await {
            Ok(Ok(c)) => encode(c).await,
            Ok(Err(e)) => Err(e),
            Err(_) => Err("engine_error".to_string()),
        };
        send(Msg::Done { mid: mid2, key: key2, res });
    });
}

async fn encode(c: Clip) -> Result<(Arc<GameClip>, i64), String> {
    let (bytes, format) = super::audio::for_games(&c.wav).await;
    if bytes.len() > CLIP_MAX {
        return Err("too_long".into());
    }
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok((Arc::new(GameClip { data, format, ms: c.ms, bytes: bytes.len() }), c.took_ms))
}

/// A line that won't be spoken: the server hears why; a line due now still shows its words.
async fn fail_line(state: &Shared, mid: &str, mv: &mut MatchVoice, id: &str, reason: &str) {
    failed(mid, Some(id), reason);
    let Some(l) = mv.lines.get_mut(id) else { return };
    l.failed = Some(reason.to_string());
    let mut plays: Vec<(Value, i64)> = l.plays.drain(..).map(|p| (p.to, p.at_ms)).collect();
    if l.now && l.caption {
        plays.push((l.to.clone(), 0));
    }
    for (to, at) in plays {
        deliver(state, mid, mv, id, &to, true, at).await;
    }
}

async fn on_done(state: &Shared, mid: &str, mv: &mut MatchVoice, key: &str, res: Result<(Arc<GameClip>, i64), String>) {
    let Some(p) = mv.pending.remove(key) else { return };
    match res {
        Ok((clip, took)) => {
            mv.budget.settle(p.est, took);
            cache_put(mv, key, clip.clone());
            for id in p.lines {
                let Some(l) = mv.lines.get_mut(&id) else { continue };
                l.clip = Some(clip.clone());
                let mut plays: Vec<(Value, i64, bool)> = l.plays.drain(..).map(|p| (p.to, p.at_ms, true)).collect();
                // due now: plays when ready; made ahead: players keep it for `play`
                plays.insert(0, (l.to.clone(), 0, l.now));
                to_server(mid, "voice_ready", json!({ "line": id, "ms": clip.ms, "cached": false }));
                for (to, at, play) in plays {
                    deliver(state, mid, mv, &id, &to, play, at).await;
                }
            }
        }
        Err(reason) => {
            mv.budget.settle(p.est, 0);
            let reason = match reason.as_str() {
                "late" | "canceled" | "not_available" | "too_long" => reason,
                _ => "engine_error".into(),
            };
            for id in p.lines {
                fail_line(state, mid, mv, &id, &reason).await;
            }
        }
    }
    push_status(state, mid, mv);
}

async fn on_play(state: &Shared, mid: &str, mv: &mut MatchVoice, v: &Value) {
    let Some(id) = line_id(&v["line"]) else { return };
    let Some(l) = mv.lines.get_mut(&id) else {
        failed(mid, Some(&id), "unknown_line");
        return;
    };
    let to = if v["to"].is_null() { l.to.clone() } else { v["to"].clone() };
    let at = v["at_ms"].as_i64().unwrap_or(0).clamp(0, 60_000);
    if l.clip.is_some() || l.failed.is_some() {
        deliver(state, mid, mv, &id, &to, true, at).await;
        return;
    }
    // not made yet: it's wanted now
    l.plays.push(Play { to, at_ms: at });
    l.now = true;
    let key = l.key.clone();
    if let Some(p) = mv.pending.get(&key) {
        super::hurry(p.job, Some(now_ms() + NOW_TTL_S * 1000));
    }
}

fn on_cancel(state: &Shared, mid: &str, mv: &mut MatchVoice, v: &Value) {
    let Some(id) = line_id(&v["line"]) else { return };
    let Some(l) = mv.lines.remove(&id) else { return };
    if let Some(p) = mv.pending.get_mut(&l.key) {
        p.lines.retain(|x| x != &id);
        if p.lines.is_empty() {
            let p = mv.pending.remove(&l.key).unwrap();
            if super::cancel(p.job) {
                mv.budget.settle(p.est, 0);
            } else {
                // already being made: it finishes into the cache
                mv.pending.insert(l.key.clone(), Pending { job: p.job, est: p.est, lines: vec![] });
            }
        }
    }
    for t in rt::voice_targets(mid, &json!("all")) {
        if l.has.contains(&t.conn) {
            rt::send_member(state, &t.user, &mv.package, &json!({ "op": "voice_stop", "session": mid, "line": id }));
        }
    }
}

async fn on_style(state: &Shared, mid: &str, mv: &mut MatchVoice, v: &Value) {
    let Some(name) = v["style"].as_str().filter(|s| style_ok(s)) else {
        failed(mid, None, "bad_style");
        return;
    };
    if !mv.styles.contains_key(name) && mv.styles.len() >= MAX_STYLES {
        to_server(mid, "voice_failed", json!({ "style": name, "reason": "too_many_styles" }));
        return;
    }
    match preset_for(state, mv, &v["preset"]).await {
        Some(p) => {
            mv.styles.insert(name.to_string(), p);
        }
        None => to_server(mid, "voice_failed", json!({ "style": name, "reason": "unknown_preset" })),
    }
}

async fn handle(state: &Shared, matches: &mut HashMap<String, MatchVoice>, m: Msg) {
    match m {
        Msg::Open { mid, package, version } => {
            let guild = crate::games::lobby::match_guild(&mid).await;
            let guild_on = match &guild {
                Some(g) => super::guild_on(state, g).await,
                None => true,
            };
            let manifest_voices: Vec<Preset> = crate::games::manifest_of(state, &package, &version)
                .await
                .and_then(|m| m["voices"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|v| presets::clean(v).ok().filter(|p| p.mode != "clone" && !p.id.is_empty()))
                .take(MAX_STYLES)
                .collect();
            let s = settings();
            let mut mv = MatchVoice {
                package,
                guild,
                guild_on,
                styles: HashMap::new(),
                lines: HashMap::new(),
                pending: HashMap::new(),
                cache: HashMap::new(),
                cache_order: VecDeque::new(),
                gate: LineGate::new(s.lines_per_min as usize),
                budget: Budget::new(s.match_budget_s as i64 * 1000),
                per_conn: HashMap::new(),
                kids: HashMap::new(),
                manifest_voices,
                sent: None,
            };
            push_status(state, &mid, &mut mv);
            matches.insert(mid, mv);
        }
        Msg::Close { mid } => {
            matches.remove(&mid);
            super::drop_owner(&mid);
        }
        Msg::Event { mid, v } => {
            let Some(mv) = matches.get_mut(&mid) else { return };
            match v["event"].as_str().unwrap_or("") {
                "voice_style" => on_style(state, &mid, mv, &v).await,
                "say" => on_say(state, &mid, mv, &v).await,
                "play" => on_play(state, &mid, mv, &v).await,
                "cancel" => on_cancel(state, &mid, mv, &v),
                _ => {}
            }
            push_status(state, &mid, mv);
        }
        Msg::Done { mid, key, res } => {
            if let Some(mv) = matches.get_mut(&mid) {
                on_done(state, &mid, mv, &key, res).await;
            }
        }
        Msg::Health => {
            for (mid, mv) in matches.iter_mut() {
                push_status(state, mid, mv);
            }
        }
        Msg::Guild { gid, on } => {
            for (mid, mv) in matches.iter_mut() {
                if mv.guild.as_deref() == Some(gid.as_str()) {
                    mv.guild_on = on;
                    push_status(state, mid, mv);
                }
            }
        }
    }
}
