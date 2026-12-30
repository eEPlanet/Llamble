//! Walkie: hold a button and talk, and it comes out of the other person's phone.
//!
//! It isn't a new kind of place. A Walkie message is a voice message in a DM or a party
//! (`voice_notes.walkie`), always recorded, with one more thing: whoever it's for decided
//! beforehand what their phone does with it. That decision (`plan`) is made here, for each
//! person, when the message arrives:
//!  - loud: it plays by itself
//!  - ring: the phone makes a sound, and nothing plays until they tap
//!  - save: nothing happens; it waits in Voicemail
//!  - off:  this person can't be reached by Walkie from here (the sender is told only that)
//! Everyone starts with Walkie off, and everyone they haven't picked starts blocked.
//!
//! What a server can't know (silent switch, headphones, a phone call) is checked by the phone,
//! which says back what it did. A phone that was away gets what it missed when it's back.
use crate::error::{now_ms, ApiResult, AppError};
use crate::models::{load_channel, load_message, Channel};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, State};
use axum::Json;
use chrono::{Datelike, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::collections::{BTreeMap, HashMap, HashSet};

/// nobody's recording is longer than this, whatever the person it's for allows
pub const MAX_SECS: i64 = 120;
/// "in a row" starts over after this long
const ROW_MS: i64 = 5 * 60_000;
/// a phone that was away plays or rings what it missed, up to this old
const LATE_MS: i64 = 12 * 3_600_000;

/// What one DM or party may do.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Choice {
    /// loud | ring | block
    pub how: String,
    /// what gets through mute times, silent and Do Not Disturb: never | urgent | always
    pub through: String,
}
impl Default for Choice {
    fn default() -> Self {
        Choice { how: "block".into(), through: "urgent".into() }
    }
}

/// A time of the day (and days of the week) when Walkie keeps quiet.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Mute {
    pub name: String,
    pub on: bool,
    /// days it STARTS on, 0 = Sunday … 6 = Saturday
    pub days: Vec<u8>,
    pub start: String,
    pub end: String,
    /// save | ring | headphones
    pub then: String,
}
impl Default for Mute {
    fn default() -> Self {
        Mute { name: "Night".into(), on: true, days: (0..7).collect(), start: "22:00".into(), end: "07:00".into(), then: "save".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// 0: saved by the first version, where Walkie started off and "everyone else" started
    /// blocked (see `prefs`)
    #[serde(default)]
    pub v: u32,
    /// off | silent (everything is saved until they turn it on) | on
    pub mode: String,
    /// DM or party id -> what it may do
    pub places: BTreeMap<String, Choice>,
    /// DMs and parties they haven't picked: ring | block
    pub others: String,
    pub mutes: Vec<Mute>,
    /// quick mute: until then (ms); 0 = not muted
    pub muted_until: i64,
    /// silent, vibrate or Do Not Disturb on the phone: Walkie keeps quiet too
    pub follow_phone: bool,
    /// on a call: it waits instead of talking over it
    pub wait_call: bool,
    /// out loud only through headphones; without them it rings
    pub headphones: bool,
    /// percent of the phone's full volume
    pub volume: i64,
    /// longest message they take, in seconds
    pub max_secs: i64,
    /// how many from one person before they answer; the rest are saved. 0 = no limit
    pub in_a_row: i64,
    /// their time zone, for the mute times
    pub tz: String,
}
impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            v: 1,
            mode: "on".into(),
            places: BTreeMap::new(),
            others: "ring".into(),
            mutes: vec![],
            muted_until: 0,
            follow_phone: true,
            wait_call: true,
            headphones: false,
            volume: 70,
            max_secs: 30,
            in_a_row: 0,
            tz: String::new(),
        }
    }
}

fn hm(s: &str) -> Option<i64> {
    let (h, m) = s.split_once(':')?;
    let (h, m) = (h.trim().parse::<i64>().ok()?, m.trim().parse::<i64>().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

impl Mute {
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

impl Prefs {
    fn clean(mut self) -> ApiResult<Self> {
        let one = |v: &str, of: &[&str], what: &str| if of.contains(&v) { Ok(()) } else { Err(AppError::bad(format!("{what} must be one of: {}", of.join(", ")))) };
        one(&self.mode, &["off", "silent", "on"], "mode")?;
        one(&self.others, &["ring", "block"], "others")?;
        for c in self.places.values() {
            one(&c.how, &["loud", "ring", "block"], "how")?;
            one(&c.through, &["never", "urgent", "always"], "through")?;
        }
        if self.mutes.len() > 20 || self.places.len() > 1000 {
            return Err(AppError::bad("that's too many"));
        }
        for m in &mut self.mutes {
            one(&m.then, &["save", "ring", "headphones"], "then")?;
            if hm(&m.start).is_none() || hm(&m.end).is_none() {
                return Err(AppError::bad("mute times look like 22:00"));
            }
            m.name = m.name.trim().chars().take(40).collect();
            m.days.retain(|d| *d < 7);
            m.days.sort();
            m.days.dedup();
        }
        self.v = 1;
        self.volume = self.volume.clamp(10, 100);
        self.max_secs = self.max_secs.clamp(5, MAX_SECS);
        self.in_a_row = self.in_a_row.clamp(0, 50);
        if self.tz.parse::<chrono_tz::Tz>().is_err() {
            self.tz = String::new();
        }
        Ok(self)
    }
    /// The mute time they're in, if any.
    fn muted_now(&self, now: i64) -> Option<&Mute> {
        let tz = self.tz.parse::<chrono_tz::Tz>().unwrap_or(chrono_tz::UTC);
        let t = tz.timestamp_millis_opt(now).single()?;
        let (day, min) = (t.weekday().num_days_from_sunday() as u8, t.hour() as i64 * 60 + t.minute() as i64);
        // the quietest one wins when two overlap
        let rank = |m: &&Mute| match m.then.as_str() {
            "save" => 0,
            "ring" => 1,
            _ => 2,
        };
        self.mutes.iter().filter(|m| m.now(day, min)).min_by_key(rank)
    }
}

/// What a parent decided about Walkie for a kid (part of the kid's settings).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct KidWalkie {
    pub on: bool,
    /// whose voice plays by itself: parents | family (with brothers and sisters) | approved | none
    pub loud: String,
    /// a parent's voice gets through quiet hours, and the kid can answer them
    pub parents_through: bool,
    /// the kid may turn it off or mute it
    pub can_turn_off: bool,
}
impl Default for KidWalkie {
    fn default() -> Self {
        KidWalkie { on: true, loud: "none".into(), parents_through: false, can_turn_off: false }
    }
}

pub async fn migrate(pool: &SqlitePool) -> anyhow::Result<()> {
    crate::db::add_column(pool, "voice_notes", "walkie", "INTEGER NOT NULL DEFAULT 0").await?;
    // kept by someone in the chat: it doesn't delete itself
    crate::db::add_column(pool, "voice_notes", "kept", "INTEGER NOT NULL DEFAULT 0").await?;
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS walkie_prefs (
            user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
            value TEXT NOT NULL
        );
        -- who a Walkie message went to, and what became of it there
        CREATE TABLE IF NOT EXISTS walkie_to (
            message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
            user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            how TEXT NOT NULL,
            through INTEGER NOT NULL DEFAULT 0,
            headphones INTEGER NOT NULL DEFAULT 0,
            state TEXT NOT NULL DEFAULT 'sent',
            live INTEGER NOT NULL DEFAULT 0,
            claimed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (message_id, user_id)
        );
        CREATE INDEX IF NOT EXISTS walkie_to_user ON walkie_to(user_id, state);",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Is Walkie there at all on this instance? (Settings, Features; Llamble Play has no DMs to talk in.)
pub fn on() -> bool {
    crate::features::now().walkie() && !crate::play::on()
}

pub async fn prefs(state: &Shared, uid: &str) -> Prefs {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM walkie_prefs WHERE user_id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    let mut p: Prefs = v.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if p.v == 0 {
        // the old starting points, which nobody picked: now everyone rings and there's no limit.
        // Off, Silent and each person's own choice stay
        if p.others == "block" {
            p.others = "ring".into();
        }
        if p.in_a_row == 3 {
            p.in_a_row = 0;
        }
        p.v = 1;
    }
    p
}

async fn save(state: &Shared, uid: &str, p: &Prefs) -> ApiResult<()> {
    sqlx::query("INSERT OR REPLACE INTO walkie_prefs (user_id, value) VALUES (?,?)").bind(uid).bind(json!(p).to_string()).execute(&state.db).await?;
    Ok(())
}

// ------------------------------------------------------------------ who, when, how

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub how: &'static str,
    /// gets through mute times, silent and Do Not Disturb
    pub through: bool,
    /// only out loud with headphones on
    pub headphones: bool,
}
const OFF: Plan = Plan { how: "off", through: false, headphones: false };

/// Do these two kids share a parent?
async fn siblings(state: &Shared, a: &str, b: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM guardians x JOIN guardians y ON x.guardian_id = y.guardian_id WHERE x.kid_id = ? AND y.kid_id = ?")
        .bind(a)
        .bind(b)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
        .is_some()
}

/// How this person takes Walkie from `from` in this DM or party, before the time of day and
/// mutes. None: not at all.
async fn choice(state: &Shared, ch: &Channel, from: &str, to: &str, p: &Prefs) -> Option<Choice> {
    if let Some(r) = crate::restrict::of(to) {
        if r.limits.walkie == "off" || r.limits.text == "off" || crate::restrict::locked(to).is_some() {
            return None;
        }
    }
    if crate::kids::is_kid(state, to).await {
        // a kid's parents choose, not the kid
        let k = crate::kids::settings(state, to).await.walkie;
        if !k.on || (k.can_turn_off && p.mode == "off") {
            return None;
        }
        let parent = crate::kids::is_guardian(state, to, from).await;
        let loud = match k.loud.as_str() {
            "none" => false,
            "approved" => true, // (anyone who gets this far may message them)
            "family" => parent || siblings(state, to, from).await,
            _ => parent,
        };
        let through = if parent && k.parents_through { "always" } else { "never" };
        return Some(Choice { how: if loud { "loud" } else { "ring" }.into(), through: through.into() });
    }
    if p.mode == "off" {
        return None;
    }
    let c = match p.places.get(&ch.id) {
        Some(c) => c.clone(),
        None => Choice { how: p.others.clone(), through: "never".into() },
    };
    (c.how != "block").then_some(c)
}

/// What happens to a Walkie message from `from` when it reaches `to` right now.
pub async fn plan(state: &Shared, ch: &Channel, from: &str, to: &str, urgent: bool, secs: i64) -> (Plan, Prefs) {
    let mut p = prefs(state, to).await;
    let Some(c) = choice(state, ch, from, to, &p).await else { return (OFF, p) };
    let kid = crate::kids::is_kid(state, to).await;
    if kid && !crate::kids::settings(state, to).await.walkie.can_turn_off {
        // (their own mutes don't count, and neither does turning it off)
        p.mode = "on".into();
        p.muted_until = 0;
        p.mutes.clear();
    }
    let how: &'static str = if c.how == "loud" { "loud" } else { "ring" };
    let through = c.through == "always" || (urgent && c.through == "urgent");
    if through {
        // (only through headphones means that for everyone: without them even an urgent one rings)
        return (Plan { how, through, headphones: p.headphones }, p);
    }
    let save = Plan { how: "save", through: false, headphones: false };
    let now = now_ms();
    if p.mode == "silent" || p.muted_until > now || crate::kids::quiet_now(state, to).await.is_some() {
        return (save, p);
    }
    if crate::gateway::STATUSES.get(to).map(|s| s.as_str() == "dnd").unwrap_or(false) {
        return (save, p);
    }
    if p.in_a_row > 0 && in_a_row(state, &ch.id, from, to, now).await >= p.in_a_row {
        return (save, p);
    }
    let mut out = Plan { how, through: false, headphones: p.headphones };
    match p.muted_now(now).map(|m| m.then.as_str()) {
        Some("save") => return (save, p),
        Some("ring") => out.how = "ring",
        Some(_) => out.headphones = true,
        None => {}
    }
    if secs > p.max_secs + 2 {
        out.how = "ring"; // longer than they want to hear unasked
    }
    (out, p)
}

/// How many this person has sent here since the other one last said something.
async fn in_a_row(state: &Shared, cid: &str, from: &str, to: &str, now: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages m JOIN walkie_to w ON w.message_id = m.id AND w.user_id = ?3 AND w.how != 'save' AND w.through = 0 WHERE m.channel_id = ?1 AND m.author_id = ?2 AND m.created_at > ?4
         AND m.id > COALESCE((SELECT MAX(x.id) FROM messages x WHERE x.channel_id = ?1 AND x.author_id = ?3), '')",
    )
    .bind(cid)
    .bind(from)
    .bind(to)
    .bind(now - ROW_MS)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0)
}

async fn others(state: &Shared, cid: &str, uid: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ? AND user_id != ?").bind(cid).bind(uid).fetch_all(&state.db).await.unwrap_or_default()
}

/// May this person talk over Walkie themselves? (Someone who can't be reached can't reach others.)
async fn may_talk(state: &Shared, uid: &str) -> Result<(), &'static str> {
    if !on() {
        return Err("Walkie is turned off on this instance.");
    }
    if let Some(r) = crate::restrict::of(uid) {
        if r.limits.walkie != "talk" || r.limits.text == "off" {
            return Err("Talking over Walkie is turned off for your account.");
        }
    }
    if crate::kids::is_kid(state, uid).await {
        let k = crate::kids::settings(state, uid).await.walkie;
        if !k.on {
            return Err("A parent hasn't turned Walkie on for you.");
        }
        if !k.can_turn_off {
            return Ok(());
        }
    }
    if prefs(state, uid).await.mode == "off" {
        return Err("Turn Walkie on first, in Settings.");
    }
    Ok(())
}

/// A kid can answer their parents over Walkie in quiet hours, when the parents let themselves through.
pub async fn quiet_exception(state: &Shared, ch: &Channel, uid: &str) -> bool {
    if ch.guild_id.is_some() || !crate::kids::settings(state, uid).await.walkie.parents_through {
        return false;
    }
    let all = others(state, &ch.id, uid).await;
    for o in &all {
        if !crate::kids::is_guardian(state, uid, o).await {
            return false;
        }
    }
    !all.is_empty()
}

/// Before a Walkie message is stored: may it go, and what happens at each person it's for?
pub async fn before_send(state: &Shared, ch: &Channel, from: &str, urgent: bool, duration_ms: i64) -> ApiResult<Vec<(String, Plan)>> {
    if ch.kind != "dm" && ch.kind != "party" {
        return Err(AppError::bad("Walkie is for DMs and parties"));
    }
    may_talk(state, from).await.map_err(AppError::forbidden_msg)?;
    if duration_ms > MAX_SECS * 1000 + 2000 {
        return Err(AppError::bad("That's too long for Walkie. Send it as a voice message."));
    }
    let mut to = vec![];
    for u in others(state, &ch.id, from).await {
        if u == state.bot_id || crate::api::safety::blocked_either(state, from, &u).await {
            continue;
        }
        let (p, _) = plan(state, ch, from, &u, urgent, duration_ms / 1000).await;
        if p.how != "off" {
            to.push((u, p));
        }
    }
    if to.is_empty() {
        // (the app offers to send the same recording as a voice message)
        return Err(AppError::conflict(if ch.kind == "dm" { "Walkie is off for them. Send it as a voice message instead?" } else { "Nobody here has Walkie on. Send it as a voice message instead?" }));
    }
    Ok(to)
}

/// The notice a phone or an open app gets.
async fn notice(state: &Shared, ch: &Channel, msg: &Value, to: &str, plan: (&str, bool, bool), p: &Prefs) -> Value {
    let who = msg["author"]["display_name"].as_str().or(msg["author"]["username"].as_str()).unwrap_or("Someone");
    let urgent = msg["voice"]["urgent"].as_bool() == Some(true);
    let mid = msg["id"].as_str().unwrap_or_default();
    let (can_talk, max) = reach(state, ch, to).await;
    json!({
        "kind": "walkie",
        "tag": format!("walkie:{mid}"),
        "how": plan.0,
        "through": plan.1,
        "headphones": plan.2,
        "urgent": urgent,
        "follow_phone": p.follow_phone,
        "wait_call": p.wait_call,
        "volume": p.volume,
        "from": msg["author"]["id"],
        "title": match (urgent, ch.kind == "party") {
            (true, true) => format!("URGENT: {who} to {}", ch.name),
            (true, false) => format!("URGENT: {who}"),
            (false, true) => format!("{who} to {}", ch.name),
            (false, false) => who.to_string(),
        },
        "body": if plan.0 == "loud" { "Talking to you over Walkie" } else { "Walkie message. Tap to hear it." },
        "channel_id": ch.id,
        "message_id": mid,
        "file_id": msg["attachments"][0]["id"],
        "duration_ms": msg["voice"]["duration_ms"],
        "at": msg["created_at"],
        "now": now_ms(),
        "can_talk": can_talk,
        "max_secs": max,
    })
}

/// It's stored: write down the plan and tell each person's phone and open apps.
pub async fn sent(state: &Shared, ch: &Channel, msg: &Value, to: &[(String, Plan)]) {
    for (u, plan) in to {
        if plan.how == "save" {
            continue; // waits in Voicemail; nothing sounds or shows
        }
        let p = prefs(state, u).await;
        let n = notice(state, ch, msg, u, (plan.how, plan.through, plan.headphones), &p).await;
        crate::pushes::walkie(u, &n);
        state.hub.send_user(u, "WALKIE", &n);
    }
}

pub async fn store(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>, mid: &str, to: &[(String, Plan)]) -> sqlx::Result<()> {
    for (u, p) in to {
        sqlx::query("INSERT OR IGNORE INTO walkie_to (message_id, user_id, how, through, headphones, state) VALUES (?,?,?,?,?,?)")
            .bind(mid)
            .bind(u)
            .bind(p.how)
            .bind(p.through)
            .bind(p.headphones)
            .bind(if p.how == "save" { "saved" } else { "sent" })
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

/// A phone just connected: what it missed while it was away. Something from the last minute
/// still plays, and so does an urgent one that may get through; anything older rings.
pub async fn missed(state: &Shared, uid: &str) -> Vec<Value> {
    if !on() {
        return vec![];
    }
    let now = now_ms();
    let rows: Vec<(String, String, String, bool, bool, i64)> = sqlx::query_as(
        "SELECT m.id, m.channel_id, w.how, w.through, w.headphones, m.created_at FROM walkie_to w JOIN messages m ON m.id = w.message_id
         WHERE w.user_id = ? AND w.state = 'sent' AND m.created_at > ? ORDER BY m.id DESC LIMIT 5",
    )
    .bind(uid)
    .bind(now - LATE_MS)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut out = vec![];
    for (mid, cid, how, through, headphones, at) in rows.into_iter().rev() {
        let (Ok(ch), Ok(msg)) = (load_channel(&state.db, &cid).await, load_message(&state.db, &mid).await) else { continue };
        // things may have changed since: muted, blocked, no longer in the party
        let urgent = msg.voice.as_ref().map(|v| v.urgent).unwrap_or(false);
        if !others(state, &cid, &msg.author.id).await.contains(&uid.to_string()) || crate::api::safety::blocked_either(state, uid, &msg.author.id).await {
            continue;
        }
        let (again, p) = plan(state, &ch, &msg.author.id, uid, urgent, 0).await;
        // ("in a row" counts the messages themselves, so only the other reasons to be quiet matter here)
        if again.how == "off" || (again.how == "save" && !through && (p.mode == "silent" || p.muted_until > now || p.muted_now(now).is_some() || crate::kids::quiet_now(state, uid).await.is_some())) {
            continue;
        }
        let how = if how == "loud" && again.how != "ring" && (now - at < 60_000 || through) { "loud" } else { "ring" };
        let mut n = notice(state, &ch, &serde_json::to_value(&msg).unwrap_or(Value::Null), uid, (how, through && again.through, headphones || again.headphones), &p).await;
        n["late"] = json!(true);
        out.push(n);
    }
    out
}

// ------------------------------------------------------------------ what became of it

#[derive(Serialize, Clone, Debug)]
pub struct WalkieNote {
    /// it won't delete itself
    pub kept: bool,
    /// person -> sent | saved | rang | played (by itself) | heard (they tapped it)
    pub to: HashMap<String, String>,
    /// when it deletes itself (ms), unless kept
    pub until: i64,
}

static KEEP_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(72 * 3_600_000);
pub fn keep_for(hours: u32) {
    KEEP_MS.store(hours as i64 * 3_600_000, std::sync::atomic::Ordering::Relaxed);
}

/// For messages being loaded: the Walkie part of those that are Walkie messages.
pub async fn notes(pool: &SqlitePool, ids: &[(String, i64, bool)]) -> sqlx::Result<HashMap<String, WalkieNote>> {
    let keep = KEEP_MS.load(std::sync::atomic::Ordering::Relaxed);
    let mut out: HashMap<String, WalkieNote> = ids.iter().map(|(id, at, kept)| (id.clone(), WalkieNote { kept: *kept, to: HashMap::new(), until: at + keep })).collect();
    if ids.is_empty() {
        return Ok(out);
    }
    let q = format!("SELECT message_id, user_id, CASE WHEN live = 1 THEN 'played' ELSE state END FROM walkie_to WHERE message_id IN ({})", vec!["?"; ids.len()].join(","));
    let mut qq = sqlx::query_as::<_, (String, String, String)>(&q);
    for (id, ..) in ids {
        qq = qq.bind(id);
    }
    for (mid, uid, st) in qq.fetch_all(pool).await? {
        if let Some(n) = out.get_mut(&mid) {
            n.to.insert(uid, st);
        }
    }
    Ok(out)
}

/// The Walkie message `mid`, if it was for this person: its chat.
async fn mine(state: &Shared, uid: &str, mid: &str) -> ApiResult<Channel> {
    let cid: Option<String> = sqlx::query_scalar("SELECT m.channel_id FROM walkie_to w JOIN messages m ON m.id = w.message_id JOIN dm_members d ON d.channel_id = m.channel_id AND d.user_id = w.user_id WHERE w.message_id = ? AND w.user_id = ?")
        .bind(mid)
        .bind(uid)
        .fetch_optional(&state.db)
        .await?;
    Ok(load_channel(&state.db, &cid.ok_or_else(AppError::not_found)?).await?)
}

/// POST /api/walkie/{mid}/claim — "I'm about to play this." The first of a person's devices to
/// ask plays it; the others stay quiet, so it isn't heard twice.
pub async fn claim(State(state): State<Shared>, auth: AuthUser, Path(mid): Path<String>) -> ApiResult<Json<Value>> {
    mine(&state, &auth.id, &mid).await?;
    let r = sqlx::query("UPDATE walkie_to SET claimed = 1 WHERE message_id = ? AND user_id = ? AND claimed = 0").bind(&mid).bind(&auth.id).execute(&state.db).await?;
    Ok(Json(json!({ "play": r.rows_affected() == 1 })))
}

#[derive(Deserialize)]
pub struct StateIn {
    /// heard | rang | saved
    pub state: String,
    /// heard at once, out loud (it doesn't need to wait in Voicemail)
    #[serde(default)]
    pub live: bool,
}

/// POST /api/walkie/{mid}/state — what this person's device did with it.
pub async fn set_state(State(state): State<Shared>, auth: AuthUser, Path(mid): Path<String>, Json(req): Json<StateIn>) -> ApiResult<Json<Value>> {
    if !["heard", "rang", "saved"].contains(&req.state.as_str()) {
        return Err(AppError::bad("state must be heard, rang or saved"));
    }
    let ch = mine(&state, &auth.id, &mid).await?;
    became(&state, &ch, &auth.id, &mid, &req.state, req.live).await?;
    Ok(Json(json!({ "ok": true })))
}

/// It only ever goes forward: saved, then rang, then heard.
pub async fn became(state: &Shared, ch: &Channel, uid: &str, mid: &str, to: &str, live: bool) -> ApiResult<()> {
    let below: &str = match to {
        "heard" => "('sent','saved','rang')",
        "rang" => "('sent','saved')",
        _ => "('sent')",
    };
    let r = sqlx::query(&format!("UPDATE walkie_to SET state = ?, live = ? WHERE message_id = ? AND user_id = ? AND state IN {below}"))
        .bind(to)
        .bind(live && to == "heard")
        .bind(mid)
        .bind(uid)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Ok(());
    }
    if to == "heard" {
        sqlx::query("INSERT OR IGNORE INTO voice_acks (message_id, user_id, at) VALUES (?,?,?)").bind(mid).bind(uid).bind(now_ms()).execute(&state.db).await?;
        crate::pushes::walkie_end(uid, mid);
        state.hub.send_user(uid, "WALKIE_END", &json!({ "message_id": mid }));
    }
    state.emit_channel(ch, "MESSAGE_UPDATE", &load_message(&state.db, mid).await?).await;
    Ok(())
}

#[derive(Deserialize)]
pub struct KeepIn {
    pub on: bool,
}

/// POST /api/walkie/{mid}/keep — anyone it was from or for can keep it from deleting itself.
pub async fn keep(State(state): State<Shared>, auth: AuthUser, Path(mid): Path<String>, Json(req): Json<KeepIn>) -> ApiResult<Json<Value>> {
    let msg = load_message(&state.db, &mid).await.map_err(|_| AppError::not_found())?;
    let ch = if msg.author.id == auth.id { load_channel(&state.db, &msg.channel_id).await? } else { mine(&state, &auth.id, &mid).await? };
    if !msg.voice.map(|v| v.walkie.is_some()).unwrap_or(false) {
        return Err(AppError::bad("not a Walkie message"));
    }
    sqlx::query("UPDATE voice_notes SET kept = ? WHERE message_id = ?").bind(req.on).bind(&mid).execute(&state.db).await?;
    let msg = load_message(&state.db, &mid).await?;
    state.emit_channel(&ch, "MESSAGE_UPDATE", &msg).await;
    Ok(Json(serde_json::to_value(&msg).unwrap()))
}

/// Delete recordings that have been there as long as the instance keeps them.
pub async fn clean_up(state: &Shared) -> usize {
    let cutoff = now_ms() - state.s().walkie_keep_hours as i64 * 3_600_000;
    let ids: Vec<String> = sqlx::query_scalar("SELECT m.id FROM voice_notes v JOIN messages m ON m.id = v.message_id WHERE v.walkie = 1 AND v.kept = 0 AND m.created_at < ? LIMIT 5000").bind(cutoff).fetch_all(&state.db).await.unwrap_or_default();
    for id in &ids {
        crate::api::messages::remove_message(state, id).await;
    }
    ids.len()
}

// ------------------------------------------------------------------ settings

/// Can this person talk to someone over Walkie here, and for how long at most?
async fn reach(state: &Shared, ch: &Channel, uid: &str) -> (bool, i64) {
    if may_talk(state, uid).await.is_err() {
        return (false, 0);
    }
    let mut max = 0;
    for u in others(state, &ch.id, uid).await {
        if u == state.bot_id || crate::api::safety::blocked_either(state, uid, &u).await || crate::kids::dm_allowed(state, uid, &u).await.is_err() {
            continue;
        }
        let p = prefs(state, &u).await;
        if choice(state, ch, uid, &u, &p).await.is_some() {
            max = max.max(p.max_secs);
        }
    }
    (max > 0, max)
}

async fn view(state: &Shared, uid: &str) -> ApiResult<Value> {
    let p = prefs(state, uid).await;
    let mut out = BTreeMap::new();
    if may_talk(state, uid).await.is_ok() {
        let ids: Vec<String> = sqlx::query_scalar("SELECT c.id FROM channels c JOIN dm_members d ON d.channel_id = c.id WHERE d.user_id = ? AND c.kind IN ('dm','party')").bind(uid).fetch_all(&state.db).await?;
        for id in ids {
            let ch = load_channel(&state.db, &id).await?;
            if let (true, max) = reach(state, &ch, uid).await {
                out.insert(id, max);
            }
        }
    }
    let kid = if crate::kids::is_kid(state, uid).await { Some(crate::kids::settings(state, uid).await.walkie) } else { None };
    Ok(json!({ "prefs": p, "reach": out, "kid": kid, "keep_hours": state.s().walkie_keep_hours, "limit": crate::restrict::of(uid).map(|r| r.limits.walkie.clone()) }))
}

/// GET /api/walkie — my settings, and where the Walkie button works (with the longest message there).
pub async fn get(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !on() {
        return Ok(Json(json!({ "prefs": Prefs::default(), "reach": {}, "kid": null, "off": true })));
    }
    Ok(Json(view(&state, &auth.id).await?))
}

/// PATCH /api/walkie — change some of my settings.
pub async fn put(State(state): State<Shared>, auth: AuthUser, Json(req): Json<Value>) -> ApiResult<Json<Value>> {
    if !on() {
        return Err(AppError::forbidden_msg("Walkie is turned off on this instance."));
    }
    let before = prefs(&state, &auth.id).await;
    let mut cur = json!(before);
    if let (Some(c), Some(r)) = (cur.as_object_mut(), req.as_object()) {
        for (k, v) in r {
            if c.contains_key(k) {
                c.insert(k.clone(), v.clone());
            }
        }
    }
    let mut p: Prefs = serde_json::from_value(cur).map_err(|e| AppError::bad(e.to_string()))?;
    if crate::kids::is_kid(&state, &auth.id).await && !crate::kids::settings(&state, &auth.id).await.walkie.can_turn_off {
        // the sound settings are theirs; being reachable isn't
        p = Prefs { mode: before.mode.clone(), places: before.places.clone(), others: before.others.clone(), mutes: before.mutes.clone(), muted_until: before.muted_until, ..p };
    }
    let p = p.clean()?;
    save(&state, &auth.id, &p).await?;
    if before.mode != p.mode || before.places != p.places || before.others != p.others || before.max_secs != p.max_secs {
        changed(&state, &auth.id).await;
    }
    Ok(Json(view(&state, &auth.id).await?))
}

/// Someone can be reached differently now: they and the people they share a DM or party with
/// look again which buttons to show.
pub async fn changed(state: &Shared, uid: &str) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT DISTINCT b.user_id FROM dm_members a JOIN dm_members b ON a.channel_id = b.channel_id WHERE a.user_id = ?").bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    let mut all: HashSet<String> = ids.into_iter().collect();
    all.insert(uid.to_string());
    let all: Vec<String> = all.into_iter().collect();
    state.hub.send_users(&all, "WALKIE_CHANGED", &json!({}));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_times() {
        let night = Mute { days: vec![0], ..Default::default() }; // Sunday 22:00 to Monday 07:00
        assert!(night.now(0, 22 * 60) && night.now(1, 6 * 60 + 59));
        assert!(!night.now(1, 7 * 60) && !night.now(1, 23 * 60) && !night.now(0, 60));
        let school = Mute { start: "08:00".into(), end: "15:00".into(), days: vec![1, 2], ..Default::default() };
        assert!(school.now(1, 8 * 60) && !school.now(1, 15 * 60) && !school.now(3, 9 * 60));
        let all_day = Mute { start: "00:00".into(), end: "00:00".into(), days: vec![6], ..Default::default() };
        assert!(all_day.now(6, 0) && all_day.now(6, 1439) && !all_day.now(0, 0));
        assert!(!Mute { on: false, ..night }.now(0, 23 * 60));
    }

    #[test]
    fn mute_uses_their_time_zone_and_the_quietest_wins() {
        let ring = Mute { start: "20:00".into(), end: "23:00".into(), then: "ring".into(), ..Default::default() };
        let p = Prefs { tz: "America/New_York".into(), mutes: vec![ring, Mute::default()], ..Default::default() };
        // 2026-12-30 01:30 UTC is 8:30 PM in New York; 03:30 UTC is 10:30 PM
        assert_eq!(p.muted_now(1_798_594_200_000).unwrap().then, "ring");
        assert_eq!(p.muted_now(1_798_601_400_000).unwrap().then, "save");
        assert!(p.muted_now(1_798_650_000_000).is_none());
    }

    #[test]
    fn bad_settings_are_refused() {
        assert!(Prefs { mode: "loud".into(), ..Default::default() }.clean().is_err());
        assert!(Prefs { mutes: vec![Mute { start: "25:00".into(), ..Default::default() }], ..Default::default() }.clean().is_err());
        let p = Prefs { volume: 900, max_secs: 1, tz: "Nowhere".into(), ..Default::default() }.clean().unwrap();
        assert_eq!((p.volume, p.max_secs, p.tz.as_str()), (100, 5, ""));
    }
}
