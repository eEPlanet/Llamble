//! Backups of the whole instance, restoring them, and moving to another machine.
//!
//! A backup is everything in the data folder that can't be made again: accounts, messages,
//! files, settings, the instance's own keys, apps and games with their saves. Left out are AI
//! models, voices and caches, which come back by themselves. The database is copied with
//! SQLite's own backup call first, so nobody is disconnected and the copy is whole.
//!
//! restic (one binary) does the storing: locked before it leaves this machine, and only what
//! changed is sent. rclone (one binary) carries it to shared folders, SFTP servers and cloud
//! storage. Both ship with Llamble. Every place holds complete backups of its own.
//!
//! - `engine`: running the two tools
//! - `pack`: the single locked file people download, and what a move sends
//! - `restore`: putting a backup in, at the next start
//! - `transfer`: moving to a new instance with a code
//! - `api`: the Backups page
//! - `duty`: who may do what
pub mod api;
pub mod duty;
pub mod engine;
pub mod pack;
pub mod restore;
pub mod transfer;

use crate::error::now_ms;
use crate::state::Shared;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Never in a backup: copied another way, able to come back by itself, or the backups
/// themselves. Anything starting with "backups" is left out too.
const SKIP: &[&str] = &[
    "llamble.db", "llamble.db-wal", "llamble.db-shm", "llamble.db-journal", SNAP, CACHE, WORK, "models", "voice", "images", "proxy_cache", "sandbox-tmp", "game_blobs",
    restore::INCOMING, restore::OLD, restore::MARK, transfer::MOVED, "ADMIN_INVITE.txt", "lost+found",
];
/// The copy of the databases, inside the data folder while a backup runs and inside every backup.
pub const SNAP: &str = "backup-snapshot";
const CACHE: &str = "backup-cache";
const WORK: &str = "backup-work";

pub fn skipped(top: &str) -> bool {
    top.starts_with("backups") || SKIP.contains(&top)
}

/// The top-level entries a backup holds.
pub fn tops(data: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(data).map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| !skipped(n)).collect()).unwrap_or_default();
    v.sort();
    v
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Place {
    pub id: String,
    /// local | smb (a PC or NAS) | sftp (another server) | s3 (cloud storage)
    pub kind: String,
    pub name: String,
    /// local: a folder on this machine ("" = in the data folder). smb: share/folder.
    /// sftp: folder. s3: bucket/folder.
    pub path: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// smb and sftp: the password as rclone wants it. s3: the secret key.
    pub secret: String,
    /// sftp: a private key instead of a password
    pub key: String,
    /// sftp: the server's own key, remembered when the place was added
    pub host_keys: String,
    pub endpoint: String,
    pub region: String,
    pub on: bool,
}

impl Default for Place {
    fn default() -> Self {
        Place { id: String::new(), kind: "local".into(), name: String::new(), path: String::new(), host: String::new(), port: 0, user: String::new(), secret: String::new(), key: String::new(), host_keys: String::new(), endpoint: String::new(), region: String::new(), on: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// back up by itself (off until the Master Admin turns it on)
    pub on: bool,
    /// day | week
    pub every: String,
    /// 0 = Sunday
    pub weekday: u8,
    /// minutes after midnight
    pub at: u16,
    pub tz: String,
    pub daily: u8,
    pub weekly: u8,
    pub password: String,
    /// the Master Admin has seen the password and said it's saved
    pub password_saved: bool,
    pub places: Vec<Place>,
}

impl Default for Config {
    fn default() -> Self {
        let here = Place { id: "here".into(), name: "This machine".into(), ..Default::default() };
        Config { on: false, every: "day".into(), weekday: 0, at: 4 * 60, tz: "UTC".into(), daily: 7, weekly: 4, password: String::new(), password_saved: false, places: vec![here] }
    }
}

/// One backup, as found in one place.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Snap {
    /// the same in every place one backup went to
    pub id: String,
    /// restic's own id in this place
    pub snap: String,
    pub at: i64,
    pub version: String,
    pub bytes: u64,
    /// made just before a restore, so it can be undone
    #[serde(default)]
    pub before: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct PlaceState {
    pub ok_at: i64,
    pub tried_at: i64,
    pub error: String,
    /// couldn't be reached (a PC that's off), rather than something to fix
    pub away: bool,
    pub told: bool,
    /// the last check found damage: the next backup repairs what it can
    pub damaged: bool,
    /// the parts restic named as damaged
    pub packs: Vec<String>,
    pub stored: u64,
    pub snaps: Vec<Snap>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct State {
    pub places: std::collections::HashMap<String, PlaceState>,
    /// the scheduled time last dealt with
    pub slot: i64,
    /// a restore or a move that finished, told once on the page
    pub note: String,
}

async fn get<T: serde::de::DeserializeOwned + Default>(s: &Shared, key: &str) -> T {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&s.db).await.ok().flatten();
    v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

async fn put<T: Serialize>(s: &Shared, key: &str, v: &T) -> sqlx::Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)").bind(key).bind(serde_json::to_string(v).unwrap()).execute(&s.db).await.map(|_| ())
}

pub async fn config(s: &Shared) -> Config {
    get(s, "backup.config").await
}

/// The settings with a password in them, made the first time it's needed.
pub async fn config_ready(s: &Shared) -> sqlx::Result<Config> {
    let mut c = config(s).await;
    if c.password.is_empty() {
        c = change_config(s, |c| {
            if c.password.is_empty() {
                c.password = new_password();
            }
        })
        .await?;
    }
    Ok(c)
}

static EDIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn change_config(s: &Shared, f: impl FnOnce(&mut Config)) -> sqlx::Result<Config> {
    let _g = EDIT.lock().await;
    let mut c = config(s).await;
    f(&mut c);
    put(s, "backup.config", &c).await?;
    Ok(c)
}

pub async fn state(s: &Shared) -> State {
    get(s, "backup.state").await
}

pub async fn change_state(s: &Shared, f: impl FnOnce(&mut State)) {
    let _g = EDIT.lock().await;
    let mut v = state(s).await;
    f(&mut v);
    if let Err(e) = put(s, "backup.state", &v).await {
        tracing::warn!("backup: couldn't save what happened: {e}");
    }
}

/// Six plain words (from the 2,048-word BIP 39 list): 66 random bits, and easy to write down.
pub fn new_password() -> String {
    use rand::seq::SliceRandom;
    let words: Vec<&str> = include_str!("words.txt").lines().collect();
    let mut r = rand::rngs::OsRng;
    (0..6).map(|_| *words.choose(&mut r).unwrap()).collect::<Vec<_>>().join("-")
}

/// Typed passwords: any mix of spaces, dashes and capitals.
pub fn tidy_password(p: &str) -> String {
    p.split(|c: char| c.is_whitespace() || c == '-').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-").to_lowercase()
}

// ---------------------------------------------------------------- what's going on right now

#[derive(Serialize, Clone, Debug, Default)]
pub struct Now {
    /// backup | restore | "" (nothing)
    pub what: String,
    pub step: String,
    pub done: u64,
    pub total: u64,
}

static NOW: RwLock<Option<Now>> = RwLock::new(None);
/// One backup or restore at a time.
pub static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn now() -> Option<Now> {
    NOW.read().unwrap().clone()
}

pub fn set_now(n: Option<Now>) {
    *NOW.write().unwrap() = n;
}

pub fn step(what: &str, step: impl Into<String>, done: u64, total: u64) {
    set_now(Some(Now { what: what.into(), step: step.into(), done, total }));
}

/// Clears "what's going on" however a job ends.
pub struct Clear;
impl Drop for Clear {
    fn drop(&mut self) {
        set_now(None);
    }
}

pub fn free_space(p: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        // SAFETY: a plain statvfs into zeroed memory.
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(c.as_ptr(), &mut s) == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: a zero-ended path and one out value.
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }
}

// ---------------------------------------------------------------- making a backup

pub fn snap_dir(data: &Path) -> PathBuf {
    data.join(SNAP)
}

/// Copy the databases next to everything else and write down what this backup is.
pub async fn stage(s: &Shared) -> anyhow::Result<Value> {
    let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_bot = 0").fetch_one(&s.db).await?;
    let servers: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM guilds").fetch_one(&s.db).await?;
    let data = s.cfg.data_dir.clone();
    let about = json!({ "format": 1, "version": crate::config::server_version(), "at": now_ms(), "accounts": accounts, "servers": servers, "platform": std::env::consts::OS });
    let a = about.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let snap = snap_dir(&data);
        let _ = std::fs::remove_dir_all(&snap);
        std::fs::create_dir_all(snap.join("dbs"))?;
        private(&snap);
        pack::copy_db(&data.join("llamble.db"), &snap.join("llamble.db"))?;
        // apps keep SQLite files of their own; one that can't be copied goes in as it is
        let mut dbs = vec![];
        for it in pack::list(&data, &["app-data".to_string()]) {
            if it.1 > 0 && !it.0.ends_with("-wal") && !it.0.ends_with("-shm") && pack::is_db(&data.join(&it.0)) {
                let name = format!("dbs/{}", dbs.len());
                match pack::copy_db(&data.join(&it.0), &snap.join(&name)) {
                    Ok(()) => dbs.push(it.0),
                    Err(e) => {
                        let _ = std::fs::remove_file(snap.join(&name));
                        tracing::warn!("backup: {e:#}");
                    }
                }
            }
        }
        let mut a = a;
        a["dbs"] = json!(dbs);
        std::fs::write(snap.join("backup.json"), a.to_string())?;
        Ok(())
    })
    .await??;
    Ok(about)
}

pub async fn unstage(s: &Shared) {
    let _ = tokio::fs::remove_dir_all(snap_dir(&s.cfg.data_dir)).await;
}

pub fn private(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = p;
}

pub struct Outcome {
    pub good: Vec<String>,
    pub bad: Vec<String>,
}

/// Back up to these places (all that are on, when `only` is empty). `BUSY` must be held.
pub async fn run(s: &Shared, only: &[String], before_restore: bool) -> anyhow::Result<Outcome> {
    let _clear = Clear;
    let c = config_ready(s).await?;
    step("backup", "Copying the database", 0, 0);
    let places: Vec<Place> = c.places.iter().filter(|p| p.on && (only.is_empty() || only.contains(&p.id))).cloned().collect();
    if places.is_empty() {
        anyhow::bail!("there's no place to save backups");
    }
    if let Err(e) = stage(s).await {
        unstage(s).await;
        return Err(e);
    }
    let id = crate::error::new_id();
    let mut out = Outcome { good: vec![], bad: vec![] };
    for p in &places {
        let was = state(s).await.places.remove(&p.id).unwrap_or_default();
        let r = engine::backup_to(s, &c, p, &id, before_restore, &was).await;
        let t = now_ms();
        match r {
            Ok((snaps, stored)) => {
                out.good.push(p.name.clone());
                change_state(s, |v| *v.places.entry(p.id.clone()).or_default() = PlaceState { ok_at: t, tried_at: t, snaps, stored, ..Default::default() }).await;
            }
            Err(e) => {
                tracing::warn!("backup to {} failed: {} ({})", p.name, e.say, e.raw);
                out.bad.push(p.name.clone());
                change_state(s, |v| {
                    let x = v.places.entry(p.id.clone()).or_default();
                    (x.tried_at, x.error, x.away) = (t, e.say, e.away);
                    if e.damaged {
                        x.damaged = true;
                        x.packs = e.packs;
                    }
                })
                .await;
            }
        }
    }
    unstage(s).await;
    if !out.good.is_empty() {
        let n = out.good.len();
        tracing::info!("backed up to {n} place{}", if n == 1 { "" } else { "s" });
    }
    tell(s).await;
    Ok(out)
}

/// Tell the Master Admin and whoever has the backup duty when a place needs a look, once. A PC
/// that's off is normal: that's told only after two days without a backup there.
async fn tell(s: &Shared) {
    let (c, v) = (config(s).await, state(s).await);
    let mut people = duty::holders(s).await;
    let masters: Vec<String> = sqlx::query_scalar("SELECT id FROM users WHERE instance_role = 'master'").fetch_all(&s.db).await.unwrap_or_default();
    people.extend(masters);
    people.sort();
    people.dedup();
    for p in &c.places {
        let Some(x) = v.places.get(&p.id) else { continue };
        let bad = p.on && !x.error.is_empty() && (!x.away || now_ms() - x.ok_at > 2 * 86_400_000);
        if bad && !x.told {
            for u in &people {
                crate::api::notifications::notify_once(s, u, "backup_failed", &p.id, json!({ "place": p.name, "why": x.error, "last": x.ok_at })).await;
            }
            duty::log_itself(s, &format!("Backup failed in {}", p.name), &x.error).await;
            change_state(s, |v| {
                if let Some(x) = v.places.get_mut(&p.id) {
                    x.told = true;
                }
            })
            .await;
        } else if x.error.is_empty() {
            for u in &people {
                crate::api::notifications::clear_ref(s, u, "backup_failed", &p.id).await;
            }
        }
    }
}

// ---------------------------------------------------------------- the schedule

/// The latest scheduled time at or before `now`.
pub fn last_slot(c: &Config, now: i64) -> i64 {
    use chrono::{Datelike, Duration, TimeZone};
    let tz: chrono_tz::Tz = c.tz.parse().unwrap_or(chrono_tz::UTC);
    let Some(t) = tz.timestamp_millis_opt(now).single() else { return 0 };
    let time = chrono::NaiveTime::from_hms_opt(c.at as u32 / 60 % 24, c.at as u32 % 60, 0).unwrap();
    for back in 0..9 {
        let d = t.date_naive() - Duration::days(back);
        if c.every == "week" && d.weekday().num_days_from_sunday() != c.weekday as u32 % 7 {
            continue;
        }
        // a time skipped when the clocks change: an hour later that day
        let at = tz.from_local_datetime(&d.and_time(time)).earliest().or_else(|| tz.from_local_datetime(&(d.and_time(time) + Duration::hours(1))).earliest());
        if let Some(at) = at.map(|a| a.timestamp_millis()).filter(|a| *a <= now) {
            return at;
        }
    }
    0
}

pub const RETRY_MS: i64 = 30 * 60_000;

/// Which places need a backup now: all at a new scheduled time, later only those that missed it.
pub fn due(c: &Config, v: &State, now: i64) -> Vec<String> {
    if !c.on {
        return vec![];
    }
    let slot = last_slot(c, now);
    if slot <= v.slot {
        return c.places.iter().filter(|p| p.on).filter(|p| v.places.get(&p.id).is_some_and(|x| !x.error.is_empty() && x.ok_at < v.slot && now - x.tried_at >= RETRY_MS)).map(|p| p.id.clone()).collect();
    }
    c.places.iter().filter(|p| p.on).map(|p| p.id.clone()).collect()
}

pub fn start(s: Shared) {
    tokio::spawn(async move {
        // a backup cut off by a restart leaves its copy behind
        unstage(&s).await;
        let wait = std::env::var("LLAMBLE_BACKUP_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60_000);
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            if transfer::paused() || transfer::active() {
                continue;
            }
            let (c, v) = (config(&s).await, state(&s).await);
            let ids = due(&c, &v, now_ms());
            if ids.is_empty() {
                continue;
            }
            let Ok(_g) = BUSY.try_lock() else { continue };
            let slot = last_slot(&c, now_ms());
            change_state(&s, |v| v.slot = v.slot.max(slot)).await;
            match run(&s, &ids, false).await {
                Ok(o) if !o.good.is_empty() => {
                    let what = if o.good.len() == 1 { format!("Backed up to {}", o.good[0]) } else { format!("Backed up in {} places", o.good.len()) };
                    duty::log_itself(&s, &what, "").await;
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("backup didn't start: {e:#}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()
    }

    #[test]
    fn schedule() {
        let mut c = Config { on: true, tz: "America/New_York".into(), ..Default::default() };
        // 4 AM in New York is 9:00 UTC in winter
        assert_eq!(last_slot(&c, ms("2026-12-30T08:59:00Z")), ms("2026-12-29T09:00:00Z"));
        assert_eq!(last_slot(&c, ms("2026-12-30T09:00:00Z")), ms("2026-12-30T09:00:00Z"));
        c.every = "week".into();
        assert_eq!(last_slot(&c, ms("2026-12-30T12:00:00Z")), ms("2026-12-27T09:00:00Z"));
        // 2:30 AM doesn't exist on March 14, 2027
        c = Config { on: true, at: 150, tz: "America/New_York".into(), ..Default::default() };
        assert_eq!(last_slot(&c, ms("2027-03-14T12:00:00Z")), ms("2027-03-14T07:30:00Z"));

        let now = ms("2026-12-30T12:00:00Z");
        let slot = last_slot(&c, now);
        assert_eq!(due(&c, &State::default(), now), ["here"]);
        let mut v = State { slot, ..Default::default() };
        assert!(due(&c, &v, now).is_empty());
        v.places.insert("here".into(), PlaceState { tried_at: now - RETRY_MS, error: "off".into(), ok_at: 1, ..Default::default() });
        assert_eq!(due(&c, &v, now), ["here"]);
        v.places.get_mut("here").unwrap().tried_at = now - 1000;
        assert!(due(&c, &v, now).is_empty());
        c.on = false;
        assert!(due(&c, &State::default(), now).is_empty());
    }

    #[test]
    fn passwords() {
        let p = new_password();
        assert_eq!(p.split('-').count(), 6);
        assert_eq!(tidy_password(&format!("  {} ", p.to_uppercase().replace('-', "  "))), p);
    }

    #[test]
    fn what_goes_in() {
        for n in ["secret.key", "files", "apps", "app-data", "games", "recordings", "acme", "thumbs", SNAP] {
            assert_eq!(skipped(n), n == SNAP, "{n}");
        }
        for n in ["llamble.db", "llamble.db-wal", "backups", "backups-old", "models", "restore-old"] {
            assert!(skipped(n), "{n}");
        }
    }
}
