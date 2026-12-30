//! Silence: the bell next to your name. One place says what's quiet for a person right now
//! (calls, Walkie, messages, other sounds), until when, and who still gets through.
//!
//! Three things can make it quiet, and they add up: the bell (for a while, or until they turn it
//! off), a time of day they set, and the Do Not Disturb status (everything, until they change it).
//! Everything that makes a sound asks here: the call ring, notices to phones, Walkie. What's
//! silenced isn't lost: calls show as missed, Walkie waits in Voicemail, messages are unread.
//! Alarms aren't asked about: whoever set one wants it to go off.
use crate::error::{now_ms, ApiResult, AppError};
use crate::models::Channel;
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::Json;
use chrono::{Datelike, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::collections::BTreeMap;

/// `until`: silenced until they turn it off
pub const ALWAYS: i64 = -1;

/// What's silenced.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct What {
    pub calls: bool,
    /// no | save (nothing sounds) | ring (never out loud) | headphones (out loud only through them)
    pub walkie: String,
    pub messages: bool,
    /// people joining and leaving, apps, duties
    pub other: bool,
}
impl Default for What {
    fn default() -> Self {
        What { calls: false, walkie: "no".into(), messages: false, other: false }
    }
}
impl What {
    pub fn all() -> Self {
        What { calls: true, walkie: "save".into(), messages: true, other: true }
    }
    fn none(&self) -> bool {
        *self == What::default()
    }
    /// Both at once: the quieter one wins for each thing.
    fn add(&mut self, o: &What) {
        let rank = |w: &str| match w {
            "save" => 0,
            "ring" => 1,
            "headphones" => 2,
            _ => 3,
        };
        self.calls |= o.calls;
        self.messages |= o.messages;
        self.other |= o.other;
        if rank(&o.walkie) < rank(&self.walkie) {
            self.walkie = o.walkie.clone();
        }
    }
    fn check(&self) -> ApiResult<()> {
        if ["no", "save", "ring", "headphones"].contains(&self.walkie.as_str()) {
            return Ok(());
        }
        Err(AppError::bad("walkie must be one of: no, save, ring, headphones"))
    }
}

/// A time of the day (and days of the week) when it's quiet.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Time {
    pub name: String,
    pub on: bool,
    /// days it STARTS on, 0 = Sunday … 6 = Saturday
    pub days: Vec<u8>,
    pub start: String,
    pub end: String,
    pub what: What,
}
impl Default for Time {
    fn default() -> Self {
        Time { name: "Nights".into(), on: true, days: (0..7).collect(), start: "22:00".into(), end: "07:00".into(), what: What::all() }
    }
}

fn hm(s: &str) -> Option<i64> {
    let (h, m) = s.split_once(':')?;
    let (h, m) = (h.trim().parse::<i64>().ok()?, m.trim().parse::<i64>().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

impl Time {
    /// Is it this time now? `day`: 0 = Sunday. The same start and end means the whole day.
    fn now(&self, day: u8, min: i64) -> bool {
        let (Some(start), Some(end)) = (hm(&self.start), hm(&self.end)) else { return false };
        let yesterday = (day + 6) % 7;
        self.on
            && if start < end {
                min >= start && min < end && self.days.contains(&day)
            } else {
                // over midnight: the evening belongs to today, the morning to yesterday
                (min >= start && self.days.contains(&day)) || (min < end && self.days.contains(&yesterday))
            }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// the bell: 0 = off, ALWAYS = until they turn it off, otherwise until then (ms)
    pub until: i64,
    /// what the bell silences while it's on
    pub what: What,
    /// what they ticked last time (the popup opens on Silence all, with these under it)
    pub pick: What,
    pub times: Vec<Time>,
    /// a time that was running when they turned it off: times don't count until then (ms)
    pub skip: i64,
    /// DM or party id -> who still gets through with a call or Walkie: never | urgent | always
    pub through: BTreeMap<String, String>,
    /// everyone they haven't picked
    pub others: String,
    /// their time zone, for the times
    pub tz: String,
}
impl Default for Prefs {
    fn default() -> Self {
        Prefs { until: 0, what: What::all(), pick: What { calls: true, walkie: "save".into(), ..What::default() }, times: vec![], skip: 0, through: BTreeMap::new(), others: "never".into(), tz: String::new() }
    }
}

impl Prefs {
    fn clean(mut self) -> ApiResult<Self> {
        self.what.check()?;
        self.pick.check()?;
        for t in self.through.values().chain([&self.others]) {
            if !["never", "urgent", "always"].contains(&t.as_str()) {
                return Err(AppError::bad("who gets through must be one of: never, urgent, always"));
            }
        }
        if self.times.len() > 20 || self.through.len() > 1000 {
            return Err(AppError::bad("that's too many"));
        }
        if self.until < ALWAYS {
            return Err(AppError::bad("that time isn't one"));
        }
        if self.until != 0 && self.what.none() {
            return Err(AppError::bad("Pick at least one thing to silence."));
        }
        for t in &mut self.times {
            t.what.check()?;
            if hm(&t.start).is_none() || hm(&t.end).is_none() {
                return Err(AppError::bad("times look like 22:00"));
            }
            t.name = t.name.trim().chars().take(40).collect();
            t.days.retain(|d| *d < 7);
            t.days.sort();
            t.days.dedup();
        }
        if self.tz.parse::<chrono_tz::Tz>().is_err() {
            self.tz = String::new();
        }
        Ok(self)
    }
    /// What's silenced at this moment.
    fn at(&self, now: i64, dnd: bool) -> What {
        let mut w = if dnd { What::all() } else { What::default() };
        if self.until == ALWAYS || self.until > now {
            w.add(&self.what);
        }
        let tz = self.tz.parse::<chrono_tz::Tz>().unwrap_or(chrono_tz::UTC);
        if let Some(t) = tz.timestamp_millis_opt(now).single().filter(|_| now >= self.skip) {
            let (day, min) = (t.weekday().num_days_from_sunday() as u8, t.hour() as i64 * 60 + t.minute() as i64);
            self.times.iter().filter(|x| x.now(day, min)).for_each(|x| w.add(&x.what));
        }
        w
    }
}

pub async fn migrate(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS silence_prefs (
            user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
            value TEXT NOT NULL
        )",
    )
    .execute(pool)
    .await?;
    // Walkie had its own silent mode, mute times and "gets through" before there was a bell
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT user_id, value FROM walkie_prefs").fetch_all(pool).await?;
    for (uid, v) in rows {
        let Ok(mut w) = serde_json::from_str::<Value>(&v) else { continue };
        if w["v"].as_i64().unwrap_or(0) >= 2 {
            continue;
        }
        let p = from_walkie(&mut w, now_ms());
        let mut tx = pool.begin().await?;
        if p != Prefs::default() {
            sqlx::query("INSERT OR IGNORE INTO silence_prefs (user_id, value) VALUES (?,?)").bind(&uid).bind(json!(p).to_string()).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE walkie_prefs SET value = ? WHERE user_id = ?").bind(w.to_string()).bind(&uid).execute(&mut *tx).await?;
        tx.commit().await?;
    }
    Ok(())
}

/// The quiet part of someone's older Walkie settings, taken out of them.
fn from_walkie(w: &mut Value, now: i64) -> Prefs {
    if w["v"].as_i64().unwrap_or(0) == 0 {
        // the first version's starting points, which nobody picked: now everyone rings and
        // there's no limit. Off, Silent and each person's own choice stay
        if w["others"] == "block" {
            w["others"] = json!("ring");
        }
        if w["in_a_row"] == 3 {
            w["in_a_row"] = json!(0);
        }
    }
    let only = |how: &str| What { walkie: how.into(), ..What::default() };
    let mut p = Prefs { tz: w["tz"].as_str().unwrap_or_default().into(), ..Prefs::default() };
    let until = w["muted_until"].as_i64().unwrap_or(0);
    if w["mode"] == "silent" {
        w["mode"] = json!("on");
        p.until = ALWAYS;
        p.what = only("save");
    } else if until > now {
        p.until = until;
        p.what = only("save");
    }
    for m in w["mutes"].as_array().into_iter().flatten() {
        if let Ok(t) = serde_json::from_value::<Time>(m.clone()) {
            p.times.push(Time { what: only(m["then"].as_str().unwrap_or("save")), ..t });
        }
    }
    for (id, c) in w["places"].as_object().into_iter().flatten() {
        let t = c["through"].as_str().unwrap_or("urgent");
        if c["how"] != "block" && t != "never" {
            p.through.insert(id.clone(), t.into());
        }
    }
    if let Some(o) = w.as_object_mut() {
        o.remove("mutes");
        o.remove("muted_until");
        o.remove("tz");
        o.insert("v".into(), json!(2));
    }
    // (nothing broken gets in; a time zone alone isn't worth a row)
    let p = p.clean().unwrap_or_default();
    if p == (Prefs { tz: p.tz.clone(), ..Prefs::default() }) {
        return Prefs::default();
    }
    p
}

pub async fn prefs(state: &Shared, uid: &str) -> Prefs {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM silence_prefs WHERE user_id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    v.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// What's silenced for this person right now.
pub async fn now(state: &Shared, uid: &str) -> What {
    let dnd = crate::gateway::STATUSES.get(uid).map(|s| s.as_str() == "dnd").unwrap_or(false);
    prefs(state, uid).await.at(now_ms(), dnd)
}

/// Does `from` get through `to`'s silence here? A party they haven't picked goes by what they
/// picked for the person who's calling in it. A kid's parents aren't asked about here (see `call`).
pub async fn through(state: &Shared, ch: &Channel, from: &str, to: &str, urgent: bool) -> bool {
    let p = prefs(state, to).await;
    let mut rule = p.through.get(&ch.id).cloned();
    if rule.is_none() && ch.kind != "dm" && !p.through.is_empty() {
        let dm: Option<String> = sqlx::query_scalar("SELECT c.id FROM channels c JOIN dm_members a ON a.channel_id = c.id AND a.user_id = ? JOIN dm_members b ON b.channel_id = c.id AND b.user_id = ? WHERE c.kind = 'dm' LIMIT 1")
            .bind(from)
            .bind(to)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
        rule = dm.and_then(|d| p.through.get(&d).cloned());
    }
    match rule.as_deref().unwrap_or(&p.others) {
        "always" => true,
        "urgent" => urgent,
        _ => false,
    }
}

/// Someone is calling, or sent an urgent voice message (`urgent_message`). None: it makes no
/// sound for this person. Some(true): it also gets through a silenced phone.
pub async fn alert(state: &Shared, ch: &Channel, from: &str, to: &str, urgent: bool, urgent_message: bool) -> Option<bool> {
    // a kid can't silence a parent
    let parent = crate::kids::is_kid(state, to).await && crate::kids::is_guardian(state, to, from).await;
    let through = through(state, ch, from, to, urgent).await || (parent && urgent);
    let w = now(state, to).await;
    let quiet = if urgent_message { w.messages } else { w.calls };
    (!quiet || through || parent).then_some(through)
}

async fn view(state: &Shared, uid: &str) -> Value {
    json!(prefs(state, uid).await)
}

/// GET /api/silence — my bell, my times, and who gets through.
pub async fn get(State(state): State<Shared>, auth: AuthUser) -> Json<Value> {
    Json(view(&state, &auth.id).await)
}

/// PATCH /api/silence — change some of it. My other devices follow.
pub async fn put(State(state): State<Shared>, auth: AuthUser, Json(req): Json<Value>) -> ApiResult<Json<Value>> {
    let mut cur = view(&state, &auth.id).await;
    if let (Some(c), Some(r)) = (cur.as_object_mut(), req.as_object()) {
        for (k, v) in r {
            if c.contains_key(k) {
                c.insert(k.clone(), v.clone());
            }
        }
    }
    let p: Prefs = serde_json::from_value(cur).map_err(|e| AppError::bad(e.to_string()))?;
    let p = p.clean()?;
    sqlx::query("INSERT OR REPLACE INTO silence_prefs (user_id, value) VALUES (?,?)").bind(&auth.id).bind(json!(p).to_string()).execute(&state.db).await?;
    state.hub.send_user(&auth.id, "SILENCE", &json!(p));
    Ok(Json(json!(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walkie(how: &str) -> What {
        What { walkie: how.into(), ..What::default() }
    }

    #[test]
    fn times_of_day() {
        let night = Time { days: vec![0], ..Default::default() }; // Sunday 22:00 to Monday 07:00
        assert!(night.now(0, 22 * 60) && night.now(1, 6 * 60 + 59));
        assert!(!night.now(1, 7 * 60) && !night.now(1, 23 * 60) && !night.now(0, 60));
        let school = Time { start: "08:00".into(), end: "15:00".into(), days: vec![1, 2], ..Default::default() };
        assert!(school.now(1, 8 * 60) && !school.now(1, 15 * 60) && !school.now(3, 9 * 60));
        let all_day = Time { start: "00:00".into(), end: "00:00".into(), days: vec![6], ..Default::default() };
        assert!(all_day.now(6, 0) && all_day.now(6, 1439) && !all_day.now(0, 0));
        assert!(!Time { on: false, ..night }.now(0, 23 * 60));
    }

    #[test]
    fn it_adds_up_in_their_time_zone() {
        let ring = Time { start: "20:00".into(), end: "23:00".into(), what: walkie("ring"), ..Default::default() };
        let night = Time { what: What { calls: true, ..walkie("save") }, ..Default::default() };
        let p = Prefs { tz: "America/New_York".into(), times: vec![ring, night], ..Default::default() };
        // 2026-12-30 01:30 UTC is 8:30 PM in New York; 03:30 UTC is 10:30 PM
        assert_eq!(p.at(1_798_594_200_000, false), walkie("ring"));
        assert_eq!(p.at(1_798_601_400_000, false), What { calls: true, ..walkie("save") });
        let day = 1_798_650_000_000;
        assert_eq!(p.at(day, false), What::default());
        assert_eq!(p.at(day, true), What::all());
        let bell = Prefs { until: day + 1, what: What { messages: true, ..Default::default() }, ..p };
        assert!(bell.at(day, false).messages && !bell.at(day, false).calls && !bell.at(day + 1, false).messages);
        let night = 1_798_601_400_000;
        assert!(Prefs { skip: night, ..bell.clone() }.at(night, false).calls && !Prefs { skip: night + 1, ..bell.clone() }.at(night, false).calls);
        assert!(Prefs { until: ALWAYS, ..bell }.at(day * 2, false).messages);
    }

    #[test]
    fn older_walkie_settings_move_in() {
        let mut w = json!({ "mode": "silent", "others": "block", "in_a_row": 3, "muted_until": 0, "tz": "Asia/Tokyo",
            "places": { "a": { "how": "loud", "through": "always" }, "b": { "how": "block", "through": "urgent" }, "c": { "how": "ring", "through": "never" } },
            "mutes": [{ "name": "Work", "on": true, "days": [1], "start": "09:00", "end": "17:00", "then": "ring" }] });
        let p = from_walkie(&mut w, 5);
        assert_eq!((w["mode"].as_str(), w["others"].as_str(), w["in_a_row"].as_i64(), w["v"].as_i64()), (Some("on"), Some("ring"), Some(0), Some(2)));
        assert!(w.get("mutes").is_none());
        assert_eq!((p.until, &p.what, p.tz.as_str()), (ALWAYS, &walkie("save"), "Asia/Tokyo"));
        assert_eq!((p.times[0].name.as_str(), &p.times[0].what), ("Work", &walkie("ring")));
        assert_eq!(p.through, BTreeMap::from([("a".to_string(), "always".to_string())]));
        // nothing quiet in it: nothing to move
        assert_eq!(from_walkie(&mut json!({ "mode": "off", "muted_until": 3, "tz": "UTC" }), 5), Prefs::default());
        assert_eq!(from_walkie(&mut json!({ "v": 1, "mode": "on", "muted_until": 9 }), 5).until, 9);
    }

    #[test]
    fn bad_settings_are_refused() {
        assert!(Prefs { others: "x".into(), ..Default::default() }.clean().is_err());
        assert!(Prefs { until: 5, what: What::default(), ..Default::default() }.clean().is_err());
        assert!(Prefs { times: vec![Time { start: "25:00".into(), ..Default::default() }], ..Default::default() }.clean().is_err());
        assert!(Prefs { pick: walkie("loud"), ..Default::default() }.clean().is_err());
        assert_eq!(Prefs { tz: "Nowhere".into(), ..Default::default() }.clean().unwrap().tz, "");
    }
}
