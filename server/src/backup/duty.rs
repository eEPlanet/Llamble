//! Who may do what with backups. The Master Admin can do everything. Someone given the backup
//! duty can do what it says, and never restore, move, or see the backup password.
use crate::error::{ApiResult, AppError};
use crate::stafflog::Line;
use crate::state::{AuthUser, Shared};
use serde_json::{json, Value};

/// see | run | download | change
pub async fn may(s: &Shared, a: &AuthUser, what: &str) -> bool {
    a.is_master || holds(s, &a.id).await.is_some_and(|d| d["see"].as_bool() == Some(true) && d[what].as_bool() == Some(true))
}

pub async fn need(s: &Shared, a: &AuthUser, what: &str) -> ApiResult<()> {
    if may(s, a, what).await {
        Ok(())
    } else {
        Err(AppError::forbidden())
    }
}

pub fn master(a: &AuthUser) -> ApiResult<()> {
    if a.is_master {
        Ok(())
    } else {
        Err(AppError::forbidden_msg("Only the Master Admin can do that."))
    }
}

/// The switches of the backup duty, if this person holds it. Seeing the page and downloading a
/// copy are always part of it (the copy is what the duty is about, and it's always locked).
async fn holds(s: &Shared, uid: &str) -> Option<Value> {
    crate::duties::holds(s, uid, "backups", None).await.map(|o| switches(&o))
}

pub fn switches(o: &Value) -> Value {
    json!({ "see": true, "download": true, "run": o["run"].as_bool().unwrap_or(true), "change": o["change"].as_bool().unwrap_or(false) })
}

pub async fn holders(s: &Shared) -> Vec<String> {
    crate::duties::holders(s, "backups", None).await
}

/// For the reminder: when the newest backup was made, and its size.
pub async fn newest(s: &Shared) -> Value {
    let v = super::state(s).await;
    match v.places.values().flat_map(|p| &p.snaps).max_by_key(|x| x.at) {
        Some(x) => json!({ "newest_at": x.at, "newest_bytes": x.bytes }),
        None => json!({}),
    }
}

pub async fn log(s: &Shared, uid: &str, what: &str, note: &str) {
    tracing::info!("backups: {what} (by {uid}) {note}");
    let _ = Line::by(uid, "backups", what).note(note).save(s).await;
}

pub async fn log_itself(s: &Shared, what: &str, note: &str) {
    tracing::info!("backups: {what} {note}");
    let _ = Line::itself("backups", what).note(note).save(s).await;
}

/// A copy was downloaded: that ticks the duty off. (Its log line comes first.)
pub async fn finished(s: &Shared, uid: &str) {
    crate::duties::finished(s, "backups", None, uid).await;
}
