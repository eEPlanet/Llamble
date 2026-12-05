//! Warm-up: a game's fixed lines (its package's `speech.warm`, a JSON file in the package)
//! made into the shared cache in the background after it's installed or updated, so matches
//! find them ready. Lowest priority: a line is asked for only when nothing else is waiting
//! (the scheduler is idle), one at a time. It picks up where it was (what's in the shared cache
//! is done), pauses while the shared cache is full. It's off unless the owner turns it on, and
//! it can't run when the owner keeps no voice lines (there'd be nowhere to put them).
//!
//! The file: `{"styles": {"host": "announcer", ...}, "lines": [{"line", "text", "style"}...]}`
//! (or just the list of lines). A style is a preset id (the game's own `voices`, Llamble's
//! defaults, the instance's `i:...`) or a preset object, as in `voice_style`; a line's style
//! not in `styles` is taken as a preset id (default `narrator`).
use super::presets::{self, Preset};
use super::sched::Class;
use super::{settings, shared};
use crate::state::Shared;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex as StdMutex;
use std::time::Duration;
use tokio::sync::Notify;

/// lines a package may warm, at most
pub const MAX_LINES: usize = 5000;
/// the file, at most
const MAX_FILE: u64 = 4 * 1024 * 1024;

#[derive(Clone)]
struct WarmLine {
    key: String,
    preset: Preset,
    text: String,
}

struct Pkg {
    version: String,
    name: String,
    lines: Vec<WarmLine>,
    /// lines the engine couldn't make (not tried again until the game changes)
    failed: HashSet<String>,
    /// lines the file had that can't be warmed (bad style, too long, ...)
    skipped: usize,
    running: bool,
}

static PKGS: Lazy<StdMutex<HashMap<String, Pkg>>> = Lazy::new(Default::default);
static WAKE: Lazy<Notify> = Lazy::new(Notify::new);

fn poll_ms() -> u64 {
    std::env::var("LLAMBLE_TTS_WARM_POLL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Warm-up may run: the owner turned it on and voice lines are kept.
pub fn may_run(s: &super::TtsSettings) -> bool {
    s.warm_up && s.keep_lines != "none"
}

/// Something changed (settings, a game, the engine got free): look again.
pub fn wake() {
    WAKE.notify_one();
}

/// A style's preset outside a match: the game's own, Llamble's, the instance's, or an object.
async fn preset_of(state: &Shared, voices: &[Preset], p: &Value) -> Option<Preset> {
    match p {
        Value::String(id) => {
            if let Some(x) = voices.iter().find(|x| &x.id == id) {
                return Some(x.clone());
            }
            if id.starts_with("p:") || id.starts_with("s:") {
                return None;
            }
            super::resolve(state, id, None, None).await
        }
        Value::Object(_) => presets::clean(p).ok().filter(|x| x.mode != "clone"),
        _ => None,
    }
}

async fn read_lines(state: &Shared, package: &str, version: &str, m: &Value) -> (Vec<WarmLine>, usize) {
    let Some(rel) = m["speech"]["warm"].as_str().map(|s| s.trim_start_matches("./").to_string()) else { return (vec![], 0) };
    if rel.contains("..") || rel.starts_with('/') || rel.contains('\\') {
        return (vec![], 0);
    }
    let path = crate::games::package_dir(state, package, version).join("files").join(&rel);
    let Ok(meta) = tokio::fs::metadata(&path).await else { return (vec![], 0) };
    if meta.len() > MAX_FILE {
        return (vec![], 0);
    }
    let Some(file) = tokio::fs::read(&path).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return (vec![], 0) };
    let (styles, list) = match &file {
        Value::Array(a) => (Value::Null, a.clone()),
        Value::Object(_) => (file["styles"].clone(), file["lines"].as_array().cloned().unwrap_or_default()),
        _ => return (vec![], 0),
    };
    let voices = super::games::manifest_voices(m);
    let max = settings().max_chars as usize;
    let mut cache: HashMap<String, Option<Preset>> = HashMap::new();
    let mut seen = HashSet::new();
    let (mut out, mut skipped) = (vec![], 0usize);
    for l in list.iter().take(MAX_LINES) {
        let style = l["style"].as_str().unwrap_or("narrator").to_string();
        if !cache.contains_key(&style) {
            let want = if styles[&style].is_null() { json!(style) } else { styles[&style].clone() };
            let p = preset_of(state, &voices, &want).await;
            cache.insert(style.clone(), p);
        }
        let (Some(preset), Ok(text)) = (cache[&style].clone(), super::lines::clean_text(l["text"].as_str().unwrap_or(""), max)) else {
            skipped += 1;
            continue;
        };
        let (key, speak) = super::games::line_key(&preset, &text);
        if seen.insert(key.clone()) {
            out.push(WarmLine { key, preset, text: speak });
        }
    }
    skipped += list.len().saturating_sub(MAX_LINES);
    (out, skipped)
}

/// A game was installed or updated: its other versions' shared lines go, and its warm lines
/// (if any) are made in the background.
pub async fn package_changed(state: &Shared, package: &str) {
    let Some((version, m)) = crate::games::active(state, package).await else {
        package_removed(package).await;
        return;
    };
    shared::set_active(package, Some(&version)).await;
    let (lines, skipped) = read_lines(state, package, &version, &m).await;
    let mut g = PKGS.lock().unwrap();
    if lines.is_empty() && skipped == 0 {
        g.remove(package);
    } else {
        let name = m["name"].as_str().unwrap_or(package).to_string();
        g.insert(package.to_string(), Pkg { version, name, lines, failed: HashSet::new(), skipped, running: false });
    }
    drop(g);
    wake();
}

/// A game was removed: its shared lines and warm-up go.
pub async fn package_removed(package: &str) {
    PKGS.lock().unwrap().remove(package);
    shared::set_active(package, None).await;
}

/// The next line to warm: (package, version, line). Games in name order.
fn next() -> Option<(String, String, WarmLine)> {
    let g = PKGS.lock().unwrap();
    let mut pkgs: Vec<(&String, &Pkg)> = g.iter().collect();
    pkgs.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.0.cmp(b.0)));
    for (id, p) in pkgs {
        if let Some(l) = p.lines.iter().find(|l| !p.failed.contains(&l.key) && !shared::has(id, &p.version, &l.key)) {
            return Some((id.clone(), p.version.clone(), l.clone()));
        }
    }
    None
}

fn set_running(package: &str, on: bool) {
    if let Some(p) = PKGS.lock().unwrap().get_mut(package) {
        p.running = on;
    }
}

pub fn start(state: Shared) {
    tokio::spawn(async move {
        // every installed game: resume where each was
        let rows: Vec<String> = sqlx::query_scalar("SELECT DISTINCT id FROM game_packages WHERE active = 1").fetch_all(&state.db).await.unwrap_or_default();
        for id in rows {
            package_changed(&state, &id).await;
        }
        loop {
            tokio::select! {
                _ = WAKE.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(poll_ms())) => {}
            }
            if !may_run(&settings()) || super::engine_now(&state) == "none" || shared::full() || !super::idle() {
                continue;
            }
            let Some((package, version, line)) = next() else { continue };
            set_running(&package, true);
            let (job, rx) = super::submit(super::Req { class: Class::Warm, owner: None, preset: line.preset.clone(), text: line.text.clone(), deadline: None, need_by: None });
            let res = tokio::time::timeout(Duration::from_secs(600), rx).await;
            set_running(&package, false);
            let res = match res {
                Ok(Ok(r)) => r,
                Ok(Err(_)) => Err("engine_error".to_string()),
                Err(_) => {
                    super::cancel(job);
                    Err("late".to_string())
                }
            };
            match res {
                Ok(c) => match super::games::encode_bytes(&c.wav).await {
                    Ok((bytes, fmt)) => shared::put(&package, &version, &line.key, &bytes, fmt, c.ms).await,
                    Err(_) => {
                        if let Some(p) = PKGS.lock().unwrap().get_mut(&package) {
                            p.failed.insert(line.key.clone());
                        }
                    }
                },
                // the engine went away or got busy: tried again later
                Err(e) if e == "not_available" || e == "canceled" || e == "late" => {}
                Err(_) => {
                    if let Some(p) = PKGS.lock().unwrap().get_mut(&package) {
                        p.failed.insert(line.key.clone());
                    }
                }
            }
            // straight on to the next one if still idle
            wake();
        }
    });
}

/// A game's warm lines: (ready, total), for voice_progress. None: it has none (or that
/// version isn't the installed one, or no voice lines are kept).
pub fn progress_for(package: &str, version: &str) -> Option<(usize, usize)> {
    if shared::off() {
        return None;
    }
    let g = PKGS.lock().unwrap();
    let p = g.get(package).filter(|p| p.version == version && !p.lines.is_empty())?;
    let done = p.lines.iter().filter(|l| shared::has(package, version, &l.key)).count();
    Some((done, p.lines.len()))
}

/// For admins (Settings → AI Model → Generated voices).
pub fn summary() -> Value {
    let s = settings();
    let (on, kept) = (s.warm_up, s.keep_lines != "none");
    let full = shared::full();
    let g = PKGS.lock().unwrap();
    let mut out: Vec<Value> = g
        .iter()
        .map(|(id, p)| {
            let done = p.lines.iter().filter(|l| shared::has(id, &p.version, &l.key)).count();
            let total = p.lines.len();
            let state = if !kept {
                "not_kept"
            } else if done + p.failed.len() >= total {
                "done"
            } else if !on {
                "off"
            } else if full {
                "full"
            } else if p.running {
                "warming"
            } else {
                "waiting"
            };
            json!({ "package": id, "name": p.name, "version": p.version, "done": done, "total": total, "failed": p.failed.len(), "skipped": p.skipped, "state": state })
        })
        .collect();
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    json!(out)
}
