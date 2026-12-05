//! The shared voice cache: game lines that are the same in every match (a game marks them
//! `shared: true`, and its warm-up lines) kept on disk per game package + version + voice +
//! text, so a later match gets them at once without the engine. A size cap (the owner's
//! setting, 500 MB by default) drops the least recently used first. A game's lines go when it
//! updates (other versions) or is removed. Only the installed (active) version is written.
//!
//! Files: `<data>/voice/shared/<package>/<version>/<hash>-<ms>.<ogg|wav>`; the index is rebuilt
//! from them at start (a file's modified time is when it was last used).
use dashmap::DashMap;
use once_cell::sync::{Lazy, OnceCell};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex as StdMutex;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub package: String,
    pub version: String,
    pub hash: String,
    pub ms: i64,
    pub format: String,
    pub bytes: u64,
    used: u64,
}

impl Entry {
    pub fn new(package: &str, version: &str, hash: &str, ms: i64, format: &str, bytes: u64) -> Self {
        Entry { package: package.into(), version: version.into(), hash: hash.into(), ms, format: format.into(), bytes, used: 0 }
    }
    fn id(&self) -> String {
        id_of(&self.package, &self.version, &self.hash)
    }
    pub fn file_name(&self) -> String {
        format!("{}-{}.{}", self.hash, self.ms, self.format)
    }
}

fn id_of(package: &str, version: &str, hash: &str) -> String {
    format!("{package}\u{1}{version}\u{1}{hash}")
}

/// What's in the cache (pure: no files), least recently used out first.
#[derive(Default)]
pub struct Index {
    entries: HashMap<String, Entry>,
    pub total: u64,
    pub cap: u64,
    tick: u64,
}

impl Index {
    pub fn new(cap: u64) -> Self {
        Index { cap, ..Default::default() }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn has(&self, package: &str, version: &str, hash: &str) -> bool {
        self.entries.contains_key(&id_of(package, version, hash))
    }
    /// Look one up (it counts as used now).
    pub fn get(&mut self, package: &str, version: &str, hash: &str) -> Option<Entry> {
        self.tick += 1;
        let t = self.tick;
        let e = self.entries.get_mut(&id_of(package, version, hash))?;
        e.used = t;
        Some(e.clone())
    }
    /// Add one (used now). Returns the entries dropped to stay under the cap (the new one too,
    /// if it's bigger than the whole cap).
    pub fn put(&mut self, mut e: Entry) -> Vec<Entry> {
        self.tick += 1;
        e.used = self.tick;
        self.total += e.bytes;
        if let Some(old) = self.entries.insert(e.id(), e) {
            self.total -= old.bytes;
        }
        self.evict()
    }
    /// Drop the least recently used until it's under the cap.
    pub fn evict(&mut self) -> Vec<Entry> {
        let mut gone = vec![];
        while self.total > self.cap {
            let Some(id) = self.entries.values().min_by_key(|x| x.used).map(|x| x.id()) else { break };
            let e = self.entries.remove(&id).unwrap();
            self.total -= e.bytes;
            gone.push(e);
        }
        gone
    }
    /// A game updated (keep: its new version) or was removed (None): its other lines go.
    pub fn clear_package(&mut self, package: &str, keep: Option<&str>) -> Vec<Entry> {
        let ids: Vec<String> = self.entries.values().filter(|e| e.package == package && Some(e.version.as_str()) != keep).map(|e| e.id()).collect();
        let mut gone = vec![];
        for id in ids {
            let e = self.entries.remove(&id).unwrap();
            self.total -= e.bytes;
            gone.push(e);
        }
        gone
    }
    #[cfg(test)]
    pub fn count(&self, package: &str, version: &str) -> usize {
        self.entries.values().filter(|e| e.package == package && e.version == version).count()
    }
}

static IDX: Lazy<StdMutex<Index>> = Lazy::new(|| StdMutex::new(Index::new(500 * 1024 * 1024)));
static DIR: OnceCell<PathBuf> = OnceCell::new();
/// package -> its installed (active) version: the only one written
static ACTIVE: Lazy<DashMap<String, String>> = Lazy::new(Default::default);

/// The cache's name for a line (the voice's fingerprint and the words, as the match cache keys it).
pub fn hash(key: &str) -> String {
    hex::encode(&Sha256::digest(key.as_bytes())[..16])
}

/// A folder name from a package id or version (they're checked at install; this is belt and braces).
fn seg(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
    if t.is_empty() || t.starts_with('.') {
        format!("_{t}")
    } else {
        t
    }
}

fn path_of(e: &Entry) -> Option<PathBuf> {
    Some(DIR.get()?.join(seg(&e.package)).join(seg(&e.version)).join(e.file_name()))
}

fn remove_files(gone: Vec<Entry>) {
    if gone.is_empty() {
        return;
    }
    let paths: Vec<PathBuf> = gone.iter().filter_map(path_of).collect();
    tokio::task::spawn_blocking(move || {
        for p in paths {
            let _ = std::fs::remove_file(p);
        }
    });
}

/// At start: what's on disk (oldest use first).
pub async fn load(dir: PathBuf, cap: u64) {
    let _ = DIR.set(dir.clone());
    let found = tokio::task::spawn_blocking(move || {
        let mut found: Vec<(std::time::SystemTime, Entry)> = vec![];
        let Ok(pkgs) = std::fs::read_dir(&dir) else { return found };
        for p in pkgs.flatten() {
            let Ok(vers) = std::fs::read_dir(p.path()) else { continue };
            for v in vers.flatten() {
                let Ok(files) = std::fs::read_dir(v.path()) else { continue };
                for f in files.flatten() {
                    let name = f.file_name().to_string_lossy().to_string();
                    let Some((stem, fmt)) = name.rsplit_once('.') else { continue };
                    if fmt == "part" {
                        let _ = std::fs::remove_file(f.path());
                        continue;
                    }
                    let Some((h, ms)) = stem.rsplit_once('-') else { continue };
                    let (Ok(ms), Ok(meta)) = (ms.parse::<i64>(), f.metadata()) else { continue };
                    if !(fmt == "ogg" || fmt == "wav") {
                        continue;
                    }
                    let e = Entry::new(&p.file_name().to_string_lossy(), &v.file_name().to_string_lossy(), h, ms, fmt, meta.len());
                    found.push((meta.modified().unwrap_or(std::time::UNIX_EPOCH), e));
                }
            }
        }
        found
    })
    .await
    .unwrap_or_default();
    let mut found = found;
    found.sort_by_key(|x| x.0);
    let gone = {
        let mut idx = IDX.lock().unwrap();
        *idx = Index::new(cap);
        let mut gone = vec![];
        for (_, e) in found {
            gone.extend(idx.put(e));
        }
        gone
    };
    remove_files(gone);
}

/// The owner changed the size cap.
pub fn set_cap(cap: u64) {
    let gone = {
        let mut idx = IDX.lock().unwrap();
        idx.cap = cap;
        idx.evict()
    };
    remove_files(gone);
}

/// Is the cache at its cap? (the warm-up waits then, so it doesn't push out what it made)
pub fn full() -> bool {
    let idx = IDX.lock().unwrap();
    idx.total >= idx.cap / 100 * 95
}

pub fn has(package: &str, version: &str, key: &str) -> bool {
    IDX.lock().unwrap().has(package, version, &hash(key))
}

/// A line from the cache: (the clip's bytes, its format, its length in ms).
pub async fn get(package: &str, version: &str, key: &str) -> Option<(Vec<u8>, String, i64)> {
    let h = hash(key);
    let e = IDX.lock().unwrap().get(package, version, &h)?;
    let p = path_of(&e)?;
    match tokio::fs::read(&p).await {
        Ok(b) => {
            // last used: the file's time, so the order survives a restart
            tokio::task::spawn_blocking(move || {
                if let Ok(f) = std::fs::File::options().write(true).open(&p) {
                    let _ = f.set_modified(std::time::SystemTime::now());
                }
            });
            Some((b, e.format.clone(), e.ms))
        }
        Err(_) => {
            // gone from disk: out of the index too
            let mut idx = IDX.lock().unwrap();
            if let Some(x) = idx.entries.remove(&e.id()) {
                idx.total -= x.bytes;
            }
            None
        }
    }
}

/// Keep a line (only for the installed version of its game).
pub async fn put(package: &str, version: &str, key: &str, bytes: &[u8], format: &str, ms: i64) {
    if ACTIVE.get(package).map(|v| v.as_str() != version).unwrap_or(true) {
        return;
    }
    let e = Entry::new(package, version, &hash(key), ms, format, bytes.len() as u64);
    let Some(p) = path_of(&e) else { return };
    if let Some(d) = p.parent() {
        if tokio::fs::create_dir_all(d).await.is_err() {
            return;
        }
    }
    let part = p.with_extension("part");
    if tokio::fs::write(&part, bytes).await.is_err() || tokio::fs::rename(&part, &p).await.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        return;
    }
    let gone = IDX.lock().unwrap().put(e);
    remove_files(gone);
}

/// A game's installed version (None: removed). Lines of its other versions go.
pub async fn set_active(package: &str, version: Option<&str>) {
    match version {
        Some(v) => {
            ACTIVE.insert(package.into(), v.into());
        }
        None => {
            ACTIVE.remove(package);
        }
    }
    let gone = IDX.lock().unwrap().clear_package(package, version);
    drop(gone);
    let Some(dir) = DIR.get().map(|d| d.join(seg(package))) else { return };
    let keep = version.map(seg);
    let _ = tokio::task::spawn_blocking(move || {
        let Ok(vers) = std::fs::read_dir(&dir) else { return };
        for v in vers.flatten() {
            if Some(v.file_name().to_string_lossy().to_string()) != keep {
                let _ = std::fs::remove_dir_all(v.path());
            }
        }
        if keep.is_none() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    })
    .await;
}

pub fn summary() -> Value {
    let idx = IDX.lock().unwrap();
    json!({ "bytes": idx.total, "cap_bytes": idx.cap, "lines": idx.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(p: &str, v: &str, h: &str, bytes: u64) -> Entry {
        Entry::new(p, v, h, 1000, "ogg", bytes)
    }

    #[test]
    fn lru_drops_least_recently_used() {
        let mut idx = Index::new(300);
        assert!(idx.put(e("g", "1", "a", 100)).is_empty());
        assert!(idx.put(e("g", "1", "b", 100)).is_empty());
        assert!(idx.put(e("g", "1", "c", 100)).is_empty());
        assert_eq!(idx.total, 300);
        // a was used again: b is now the oldest
        assert!(idx.get("g", "1", "a").is_some());
        let gone = idx.put(e("g", "1", "d", 100));
        assert_eq!(gone.iter().map(|x| x.hash.as_str()).collect::<Vec<_>>(), vec!["b"]);
        assert!(idx.has("g", "1", "a") && idx.has("g", "1", "c") && idx.has("g", "1", "d") && !idx.has("g", "1", "b"));
        assert_eq!(idx.total, 300);
        // has() doesn't count as a use
        assert!(idx.has("g", "1", "c"));
        let gone = idx.put(e("g", "1", "e", 150));
        assert_eq!(gone.iter().map(|x| x.hash.as_str()).collect::<Vec<_>>(), vec!["c", "a"]);
        assert_eq!(idx.total, 250);
        // the same line again replaces it (no double count)
        idx.put(e("g", "1", "e", 150));
        assert_eq!((idx.total, idx.len()), (250, 2));
        // one bigger than the whole cap doesn't stay
        let gone = idx.put(e("g", "1", "huge", 1000));
        assert!(gone.iter().any(|x| x.hash == "huge"));
        assert!(idx.total <= 300);
    }

    #[test]
    fn lower_cap_evicts() {
        let mut idx = Index::new(1000);
        for h in ["a", "b", "c", "d"] {
            idx.put(e("g", "1", h, 200));
        }
        idx.cap = 450;
        let gone = idx.evict();
        assert_eq!(gone.iter().map(|x| x.hash.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(idx.total, 400);
    }

    #[test]
    fn cleared_on_update_and_remove() {
        let mut idx = Index::new(10_000);
        idx.put(e("party", "1.0", "a", 10));
        idx.put(e("party", "1.0", "b", 10));
        idx.put(e("party", "1.1", "a", 10));
        idx.put(e("trivia", "2.0", "a", 10));
        // party updated to 1.1: 1.0's lines go, 1.1's and other games' stay
        let gone = idx.clear_package("party", Some("1.1"));
        assert_eq!(gone.len(), 2);
        assert!(!idx.has("party", "1.0", "a") && idx.has("party", "1.1", "a") && idx.has("trivia", "2.0", "a"));
        assert_eq!(idx.total, 20);
        assert_eq!(idx.count("party", "1.1"), 1);
        // removed: all of it
        idx.clear_package("party", None);
        assert_eq!(idx.count("party", "1.1"), 0);
        assert_eq!((idx.len(), idx.total), (1, 10));
    }

    #[test]
    fn hashes_and_folders() {
        assert_eq!(hash("x|Hello").len(), 32);
        assert_ne!(hash("a|Hello"), hash("b|Hello"));
        assert_eq!(seg("sp.talk"), "sp.talk");
        assert_eq!(seg("../x"), "_.._x");
        assert_eq!(seg(""), "_");
    }
}
