//! Opt-in stats for the Llamble project ("Share stats" in Instance settings, off unless a
//! Master Admin turns it on, and only while this Llamble is linked to the store).
//! Once a day, for the day before (UTC), this Llamble sends the store:
//!   {"day", "app_version", "members", "items": [{"package", "sessions", "players", "peak_players", "minutes": 0}]}
//! members = accounts here (bots and the demo left out); items = per game, how many matches
//! ended that day, how many different people played and the most in one match. Never who,
//! never names, never anything said or typed. Signed with this Llamble's identity as
//! "llamble-checkin\n{instance id}\n{sha256 hex of the body}" (the store's stats.rs checks it).
use crate::state::Shared;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// What a check-in for `day` (YYYY-MM-DD, UTC) would send.
pub async fn body_for(state: &Shared, day: &str) -> Value {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM users WHERE is_bot = 0").fetch_all(&state.db).await.unwrap_or_default();
    let members = crate::demo::without(ids).len();
    let (start, end) = day_bounds(day);
    let rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT m.package_id, COUNT(DISTINCT m.id),
                (SELECT COUNT(DISTINCT p.user_id) FROM game_match_players p JOIN game_matches m2 ON m2.id = p.match_id
                  WHERE m2.package_id = m.package_id AND m2.ended_at >= ?1 AND m2.ended_at < ?2),
                COALESCE(MAX((SELECT COUNT(*) FROM game_match_players p WHERE p.match_id = m.id)), 0)
           FROM game_matches m WHERE m.ended_at >= ?1 AND m.ended_at < ?2 GROUP BY m.package_id",
    )
    .bind(start)
    .bind(end)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let items: Vec<Value> = rows.into_iter().map(|(pkg, sessions, players, peak)| json!({ "package": pkg, "sessions": sessions, "players": players, "peak_players": peak, "minutes": 0 })).collect();
    json!({ "day": day, "app_version": crate::config::server_version(), "members": members, "items": items })
}

/// Start and end (ms) of a UTC day.
fn day_bounds(day: &str) -> (i64, i64) {
    let p: Vec<i64> = day.split('-').filter_map(|x| x.parse().ok()).collect();
    if p.len() != 3 {
        return (0, 0);
    }
    let (y, m, d) = (p[0], p[1], p[2]);
    // days-from-civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    (days * 86_400_000, (days + 1) * 86_400_000)
}

fn yesterday() -> String {
    crate::api::news::day_of(crate::error::now_ms() / 1000 - 86400)
}

/// Send yesterday's check-in if sharing is on, linked, and it hasn't gone yet.
pub async fn maybe_send(state: &Shared) -> Result<bool, String> {
    if !state.s().share_stats {
        return Ok(false);
    }
    let Ok(token) = crate::games::store::token(state).await else { return Ok(false) };
    let day = yesterday();
    let sent: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'stats.checkin_day'").fetch_optional(&state.db).await.ok().flatten();
    if sent.as_deref() == Some(day.as_str()) {
        return Ok(false);
    }
    let me = crate::identity::get(state).await;
    let body = body_for(state, &day).await.to_string();
    let sig = me.sign(&format!("llamble-checkin\n{}\n{}", me.id, hex::encode(Sha256::digest(body.as_bytes()))));
    let res = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!("{}/api/instance/checkin", crate::games::store::store_url()))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .header("x-llamble-signature", sig)
        .body(body)
        .send()
        .await
        .map_err(|e| format!("couldn't reach the store: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("the store answered {}", res.status()));
    }
    let _ = sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('stats.checkin_day', ?)").bind(&day).execute(&state.db).await;
    Ok(true)
}

/// Look every hour (the first look 2 minutes after start).
pub fn start(state: Shared) {
    tokio::spawn(async move {
        let first = std::env::var("LLAMBLE_CHECKIN_FIRST_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
        tokio::time::sleep(Duration::from_secs(first)).await;
        loop {
            if let Err(e) = maybe_send(&state).await {
                tracing::info!("stats check-in: {e}");
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn day_bounds() {
        let (a, b) = super::day_bounds("2026-12-22");
        assert_eq!(a, 1797897600 * 1000);
        assert_eq!(b - a, 86_400_000);
        assert_eq!(crate::api::news::day_of(a / 1000), "2026-12-22");
    }
}
