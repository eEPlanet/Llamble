//! Session blobs: data too big for an action (ghost replays, run logs, input logs for checking
//! a time). A member stores one with `blob_put`; the game's referee or dedicated server decides
//! who else may read it (all, team or none). Blobs live with their session (match) on disk and
//! are deleted with it: when the next match replaces it, or the lobby closes. Lobbies live in
//! memory, so whatever is left at startup is removed.

use crate::state::Shared;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// per blob, per member per session, per session
pub const MAX_BLOB: usize = 2 * 1024 * 1024;
pub const MAX_PER_MEMBER: usize = 32;
pub const MAX_SESSION: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Meta {
    pub id: String,
    pub session: String,
    pub owner: String,
    pub slot: Option<usize>,
    pub team: Option<usize>,
    pub kind: String,
    pub size: usize,
    pub sha256: String,
    /// "pending" (the server hasn't said yet: only its owner), "none", "team" or "all"
    pub share: String,
}

fn root(state: &Shared) -> PathBuf {
    state.cfg.data_dir.join("game_blobs")
}

fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub async fn init(state: &Shared) {
    let _ = tokio::fs::remove_dir_all(root(state)).await;
}

/// A blob kind: a short word the game chooses ("ghost", "runlog").
pub fn kind_ok(k: &str) -> bool {
    !k.is_empty() && k.len() <= 24 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn decode(data: &str) -> Option<Vec<u8>> {
    // base64 (standard, or URL-safe), padded or not
    let d = data.trim().trim_end_matches('=');
    base64::engine::general_purpose::STANDARD_NO_PAD.decode(d).ok().or_else(|| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(d).ok())
}

pub fn sha_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

pub fn new_id() -> String {
    let b: [u8; 9] = rand::random();
    format!("b{}", hex::encode(b))
}

pub async fn store(state: &Shared, session: &str, id: &str, bytes: &[u8]) -> bool {
    if !safe(session) || !safe(id) {
        return false;
    }
    let dir = root(state).join(session);
    if tokio::fs::create_dir_all(&dir).await.is_err() {
        return false;
    }
    tokio::fs::write(dir.join(id), bytes).await.is_ok()
}

/// The blob's bytes, base64.
pub async fn read(state: &Shared, m: &Meta) -> Option<String> {
    if !safe(&m.session) || !safe(&m.id) {
        return None;
    }
    let b = tokio::fs::read(root(state).join(&m.session).join(&m.id)).await.ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(b))
}

/// The session is over: its blobs go with it.
pub async fn drop_session(state: &Shared, session: &str) {
    if safe(session) {
        let _ = tokio::fs::remove_dir_all(root(state).join(session)).await;
    }
}
