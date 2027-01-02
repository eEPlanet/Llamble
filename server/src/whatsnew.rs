//! What's new notes: what each update brought, shown once to each person who was already here.
//! The notes themselves (words, and where "Show me" goes) ship inside the app, in
//! client/src/whatsnew.json, so a note arrives with the feature it's about. This side only
//! remembers when each note first came to this instance and who has seen it, so a note doesn't
//! come back on another device, and someone who joins later isn't told that old things are new.
use crate::error::{now_ms, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

/// The ids in client/src/whatsnew.json (a test below checks that they match).
const NOTES: [&str; 7] = ["walkie", "silence", "features", "backups", "staff-duties", "server-duties", "party-pages"];

pub async fn migrate(pool: &sqlx::SqlitePool) -> anyhow::Result<()> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS whats_new (id TEXT PRIMARY KEY, at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS whats_new_seen (user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE, id TEXT NOT NULL, PRIMARY KEY (user_id, id));
         CREATE TABLE IF NOT EXISTS whats_new_off (user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE);",
    )
    .execute(pool)
    .await?;
    // this update's notes arrive now, together (the app keeps whatsnew.json's order for those)
    let now = now_ms();
    for id in NOTES {
        sqlx::query("INSERT OR IGNORE INTO whats_new (id, at) VALUES (?,?)").bind(id).bind(now).execute(pool).await?;
    }
    Ok(())
}

/// `notes`: every note this version has, with when it came here, whether it came after this
/// person did (`since`) and whether they've seen it. `cards`: they want the card after an update.
pub async fn mine(state: &Shared, uid: &str) -> Value {
    if crate::play::on() || crate::demo::is_demo(uid) {
        return Value::Null;
    }
    let joined: i64 = sqlx::query_scalar("SELECT created_at FROM users WHERE id = ?").bind(uid).fetch_one(&state.db).await.unwrap_or(i64::MAX);
    let rows: Vec<(String, i64, bool)> = sqlx::query_as("SELECT n.id, n.at, EXISTS (SELECT 1 FROM whats_new_seen s WHERE s.user_id = ? AND s.id = n.id) FROM whats_new n")
        .bind(uid)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
    let off: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM whats_new_off WHERE user_id = ?)").bind(uid).fetch_one(&state.db).await.unwrap_or(false);
    let notes: serde_json::Map<String, Value> = rows
        .into_iter()
        .filter(|(id, ..)| NOTES.contains(&id.as_str()))
        .map(|(id, at, seen)| (id, json!({ "at": at, "since": at > joined, "seen": seen })))
        .collect();
    json!({ "notes": notes, "cards": !off })
}

#[derive(Deserialize)]
pub struct Change {
    #[serde(default)]
    seen: Vec<String>,
    cards: Option<bool>,
}

/// PATCH /api/whats-new: notes I've seen, or whether I want the card. My other devices follow.
pub async fn patch(State(state): State<Shared>, auth: AuthUser, Json(r): Json<Change>) -> ApiResult<Json<Value>> {
    if r.seen.iter().any(|id| !NOTES.contains(&id.as_str())) {
        return Err(AppError::bad("That isn't a note this instance has."));
    }
    for id in &r.seen {
        sqlx::query("INSERT OR IGNORE INTO whats_new_seen (user_id, id) VALUES (?,?)").bind(&auth.id).bind(id).execute(&state.db).await?;
    }
    if let Some(on) = r.cards {
        let q = if on { "DELETE FROM whats_new_off WHERE user_id = ?" } else { "INSERT OR IGNORE INTO whats_new_off (user_id) VALUES (?)" };
        sqlx::query(q).bind(&auth.id).execute(&state.db).await?;
    }
    let v = mine(&state, &auth.id).await;
    state.hub.send_user(&auth.id, "WHATS_NEW", &v);
    Ok(Json(v))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_has_the_same_notes() {
        let f: serde_json::Value = serde_json::from_str(&std::fs::read_to_string("../client/src/whatsnew.json").unwrap()).unwrap();
        let app: Vec<&str> = f.as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
        assert_eq!(app, super::NOTES, "add the note's id to NOTES in whatsnew.rs");
    }
}
