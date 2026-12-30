//! Staff duties: a piece of work given to a person, with a schedule. They get a reminder, and
//! the people above them see whether it got done.
//!
//! A duty has one open "turn" at a time: the next time it's due. Doing it closes the turn;
//! letting the time after it come round closes it as missed. How late something is counts
//! from the first time in a row it wasn't done.
//!
//! Ready-made duties tick themselves off (nothing left waiting, a backup downloaded). A duty
//! someone wrote is marked done by hand, with a note if they like.
//!
//! Who can give one: in a server, someone who manages it (spaces, roles or the server) to
//! people below them; on the instance, admins to members and the Master Admin to anyone.
//! Giving one to yourself is fine. A ready-made duty lets its holder do that one thing and
//! nothing else, and only someone who can do it themselves can give it.
use crate::api::alarms::{local_ms, parse_tz};
use crate::api::guilds::rank;
use crate::api::notifications::{clear_ref, guild_brief, notify_once, who};
use crate::error::{new_id, now_ms, ApiResult, AppError};
use crate::perms;
use crate::stafflog::{instance_level, Line};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::{Datelike, NaiveDate, NaiveTime, TimeZone};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;
const MAX_LIVE: i64 = 200;

pub struct Kind {
    pub id: &'static str,
    pub title: &'static str,
    /// when it counts as done
    pub done: &'static str,
    /// the log lines that can be the doing of it
    area: &'static str,
    pub instance: bool,
    pub guild: bool,
    /// offered when giving a duty (a ready-made duty waits here until its page exists)
    pub on: bool,
}

pub const KINDS: [Kind; 4] = [
    Kind { id: "reports", title: "Go through the reports", done: "Done when no report is left waiting", area: "reports", instance: true, guild: true, on: true },
    Kind { id: "joins", title: "Answer people asking to join", done: "Done when nobody is left waiting", area: "people", instance: false, guild: true, on: true },
    Kind { id: "backups", title: "Look after backups", done: "Done when they download a copy", area: "backups", instance: true, guild: false, on: true },
    Kind { id: "custom", title: "Something else", done: "You write it, they mark it done", area: "duties", instance: true, guild: true, on: true },
];

fn kind_of(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/duties/mine", get(mine))
        .route("/api/duties/{id}", patch(edit).delete(take_away))
        .route("/api/duties/{id}/history", get(history))
        .route("/api/duties/{id}/done", post(done))
        .route("/api/duties/{id}/cant", post(cant))
        .route("/api/duties/{id}/remind", post(remind))
        .route("/api/admin/duties", get(instance_list).post(instance_give))
        .route("/api/guilds/{gid}/duties", get(guild_list).post(guild_give))
}

pub async fn migrate(pool: &sqlx::SqlitePool) -> anyhow::Result<()> {
    for q in [
        "CREATE TABLE IF NOT EXISTS duties (
            id TEXT PRIMARY KEY,
            guild_id TEXT,                     -- null: a duty on the instance
            kind TEXT NOT NULL,
            title TEXT NOT NULL,
            who TEXT NOT NULL,
            cover TEXT,                        -- does it when they can't
            from_id TEXT NOT NULL,
            every TEXT NOT NULL,               -- day | weekday | week | month | quarter
            on_day INTEGER NOT NULL DEFAULT 1, -- week: 0 Sunday to 6; month and quarter: 1 to 31
            on_month INTEGER NOT NULL DEFAULT 0, -- quarter: which month of the three (0 to 2)
            time TEXT NOT NULL,                -- HH:MM where the giver is
            tz TEXT NOT NULL,
            remind INTEGER NOT NULL DEFAULT 1, -- remind them again the morning after
            tell INTEGER NOT NULL DEFAULT 1,   -- tell the giver when it's this many days late
            late_days INTEGER NOT NULL DEFAULT 1,
            opens TEXT NOT NULL DEFAULT '{}',  -- a ready-made duty's switches
            created_at INTEGER NOT NULL,
            ended_at INTEGER
        )",
        "CREATE INDEX IF NOT EXISTS idx_duties_who ON duties(who, ended_at)",
        "CREATE TABLE IF NOT EXISTS duty_turns (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            duty_id TEXT NOT NULL,
            who TEXT NOT NULL,                 -- whose turn: the holder, or whoever covers
            opens_at INTEGER NOT NULL,         -- from when doing it counts for this turn
            due_at INTEGER NOT NULL,
            state TEXT NOT NULL DEFAULT 'open', -- open | done | missed | skipped
            done_at INTEGER,
            done_by TEXT,                      -- null when it was simply done already
            note TEXT NOT NULL DEFAULT '',
            reminded_at INTEGER,
            late_at INTEGER,                   -- when it was found not done in time
            late_reminded_at INTEGER,
            told_at INTEGER,
            line_id INTEGER                    -- the staff log line that did it
        )",
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_duty_turns_open ON duty_turns(duty_id) WHERE state = 'open'",
        "CREATE INDEX IF NOT EXISTS idx_duty_turns_duty ON duty_turns(duty_id, id)",
        "CREATE INDEX IF NOT EXISTS idx_duty_turns_line ON duty_turns(line_id) WHERE line_id IS NOT NULL",
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    Ok(())
}

#[derive(sqlx::FromRow, Clone)]
struct Duty {
    id: String,
    guild_id: Option<String>,
    kind: String,
    title: String,
    who: String,
    cover: Option<String>,
    from_id: String,
    every: String,
    on_day: i64,
    on_month: i64,
    time: String,
    tz: String,
    remind: bool,
    tell: bool,
    late_days: i64,
    opens: String,
}
const COLS: &str = "id, guild_id, kind, title, who, cover, from_id, every, on_day, on_month, time, tz, remind, tell, late_days, opens";

#[derive(sqlx::FromRow, Clone)]
struct Turn {
    id: i64,
    who: String,
    opens_at: i64,
    due_at: i64,
    state: String,
    done_at: Option<i64>,
    done_by: Option<String>,
    note: String,
    reminded_at: Option<i64>,
    late_at: Option<i64>,
    late_reminded_at: Option<i64>,
    told_at: Option<i64>,
}
const TURN: &str = "id, who, opens_at, due_at, state, done_at, done_by, note, reminded_at, late_at, late_reminded_at, told_at";

// ------------------------------------------------------------------ when it's due

fn month_days(d: NaiveDate) -> u32 {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).and_then(|n| n.pred_opt()).map(|l| l.day()).unwrap_or(28)
}

fn falls_on(every: &str, on_day: i64, on_month: i64, d: NaiveDate) -> bool {
    // "the 31st" is the last day of a shorter month
    let month_day = || d.day() == (on_day.clamp(1, 31) as u32).min(month_days(d));
    match every {
        "day" => true,
        "weekday" => d.weekday().num_days_from_monday() < 5,
        "week" => d.weekday().num_days_from_sunday() as i64 == on_day,
        "month" => month_day(),
        "quarter" => (d.month0() % 3) as i64 == on_month && month_day(),
        _ => false,
    }
}

/// The first time after `after` that a schedule comes round.
fn next_due(every: &str, on_day: i64, on_month: i64, time: &str, tz: &str, after: i64) -> Option<i64> {
    let t = NaiveTime::parse_from_str(time, "%H:%M").ok()?;
    let tz = parse_tz(tz);
    let start = tz.timestamp_millis_opt(after).single()?.date_naive();
    (0..100).map(|i| start + chrono::Duration::days(i)).filter(|d| falls_on(every, on_day, on_month, *d)).filter_map(|d| local_ms(tz, d, t)).find(|ms| *ms > after)
}

/// The last time up to `now`, looking on from `after` (times nobody was here for are skipped).
fn latest_due(d: &Duty, after: i64, now: i64) -> Option<i64> {
    let (mut at, mut last) = (after, None);
    while let Some(n) = d.next(at) {
        if n > now {
            break;
        }
        (at, last) = (n, Some(n));
    }
    last
}

/// 9 in the morning on the day `at` falls on, where the giver is.
fn morning(tz: &str, at: i64, days_on: i64) -> i64 {
    let z = parse_tz(tz);
    let nine = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
    z.timestamp_millis_opt(at).single().and_then(|t| local_ms(z, t.date_naive() + chrono::Duration::days(days_on), nine)).unwrap_or(at)
}

/// The reminder: the morning it's due, or 3 hours before when it's due by 10.
fn reminder_at(tz: &str, due: i64) -> i64 {
    let nine = morning(tz, due, 0);
    if due < nine + HOUR { due - 3 * HOUR } else { nine }
}

impl Duty {
    fn next(&self, after: i64) -> Option<i64> {
        next_due(&self.every, self.on_day, self.on_month, &self.time, &self.tz, after)
    }
    fn gid(&self) -> Option<&str> {
        self.guild_id.as_deref()
    }
    /// A staff log line, put with the server it belongs to.
    fn line(&self, kind: Line) -> Line {
        match &self.guild_id {
            Some(g) => kind.guild(g),
            None => kind,
        }
    }
}

async fn load(state: &Shared, id: &str) -> ApiResult<Duty> {
    sqlx::query_as::<_, Duty>(&format!("SELECT {COLS} FROM duties WHERE id = ? AND ended_at IS NULL")).bind(id).fetch_optional(&state.db).await?.ok_or_else(AppError::not_found)
}

async fn open_turn(state: &Shared, id: &str) -> Option<Turn> {
    sqlx::query_as::<_, Turn>(&format!("SELECT {TURN} FROM duty_turns WHERE duty_id = ? AND state = 'open'")).bind(id).fetch_optional(&state.db).await.ok().flatten()
}

async fn start_turn(db: impl sqlx::SqliteExecutor<'_>, d: &Duty, opens_at: i64, due: i64) {
    let _ = sqlx::query("INSERT OR IGNORE INTO duty_turns (duty_id, who, opens_at, due_at) VALUES (?,?,?,?)").bind(&d.id).bind(&d.who).bind(opens_at).bind(due).execute(db).await;
}

/// Since when it hasn't been done: the first of the missed times in a row, up to now.
async fn late_since(state: &Shared, d: &Duty, t: &Turn, now: i64) -> Option<i64> {
    let past: Vec<(String, i64)> = sqlx::query_as("SELECT state, due_at FROM duty_turns WHERE duty_id = ? AND id < ? ORDER BY id DESC LIMIT 400").bind(&d.id).bind(t.id).fetch_all(&state.db).await.unwrap_or_default();
    let mut since = if t.due_at <= now { Some(t.due_at) } else { None };
    for (s, due) in past {
        if s != "missed" {
            break;
        }
        since = Some(due);
    }
    since
}

fn days_late(since: i64, now: i64) -> i64 {
    ((now - since) / DAY).max(0)
}

// ------------------------------------------------------------------ what's waiting

/// How many things are waiting for a ready-made duty, and since when. None: it isn't that sort.
async fn waiting(state: &Shared, d: &Duty, uid: &str) -> Option<(i64, Option<i64>)> {
    match d.kind.as_str() {
        "reports" => Some(crate::api::safety::waiting_for(state, d.gid(), uid).await),
        "joins" => sqlx::query_as("SELECT COUNT(*), MIN(created_at) FROM join_requests WHERE guild_id = ? AND status = 'pending'").bind(d.gid()).fetch_one(&state.db).await.ok(),
        _ => None,
    }
}

// ------------------------------------------------------------------ for the rest of Llamble

/// Does this person hold this kind of duty (or cover it right now)? Gives its switches.
pub async fn holds(state: &Shared, uid: &str, kind: &str, gid: Option<&str>) -> Option<Value> {
    if crate::restrict::is(uid) {
        return None;
    }
    let o: Option<String> = sqlx::query_scalar(
        "SELECT d.opens FROM duties d LEFT JOIN duty_turns t ON t.duty_id = d.id AND t.state = 'open'
         WHERE d.ended_at IS NULL AND d.kind = ?1 AND d.guild_id IS ?2 AND (d.who = ?3 OR t.who = ?3) ORDER BY d.who = ?3 DESC LIMIT 1",
    )
    .bind(kind).bind(gid).bind(uid).fetch_optional(&state.db).await.ok().flatten();
    o.map(|o| serde_json::from_str(&o).unwrap_or_else(|_| json!({})))
}

/// Everyone who holds this kind of duty (to tell them when something goes wrong).
pub async fn holders(state: &Shared, kind: &str, gid: Option<&str>) -> Vec<String> {
    let v: Vec<String> = sqlx::query_scalar("SELECT DISTINCT who FROM duties WHERE ended_at IS NULL AND kind = ? AND guild_id IS ?").bind(kind).bind(gid).fetch_all(&state.db).await.unwrap_or_default();
    v.into_iter().filter(|u| !crate::restrict::is(u)).collect()
}

/// This person just did the thing a ready-made duty is about: tick it off if it's theirs.
/// Add the staff log line for what they did first; the duty then shows on that line.
pub async fn finished(state: &Shared, kind: &str, gid: Option<&str>, uid: &str) {
    let ds: Vec<Duty> = sqlx::query_as::<_, Duty>(&format!("SELECT {COLS} FROM duties WHERE ended_at IS NULL AND kind = ? AND guild_id IS ?")).bind(kind).bind(gid).fetch_all(&state.db).await.unwrap_or_default();
    for d in ds {
        let Some(t) = open_turn(state, &d.id).await else { continue };
        if (t.who == uid || d.who == uid) && t.opens_at <= now_ms() {
            close_done(state, &d, &t, Some(uid), "").await;
        }
    }
}

/// Something that was waiting got handled: tick the duty off if this person was the one and
/// nothing is left.
pub async fn settled(state: &Shared, kind: &str, gid: Option<&str>, uid: &str) {
    for g in if gid.is_some() && kind == "reports" { vec![gid, None] } else { vec![gid] } {
        let ds: Vec<Duty> = sqlx::query_as::<_, Duty>(&format!("SELECT {COLS} FROM duties WHERE ended_at IS NULL AND kind = ? AND guild_id IS ?")).bind(kind).bind(g).fetch_all(&state.db).await.unwrap_or_default();
        for d in ds {
            let Some(t) = open_turn(state, &d.id).await else { continue };
            if t.who == uid && t.opens_at <= now_ms() && waiting(state, &d, uid).await.map(|w| w.0) == Some(0) {
                close_done(state, &d, &t, Some(uid), "").await;
            }
        }
    }
}

/// The duties that staff log lines ticked off: line id -> {title, late}.
pub async fn done_by_lines(state: &Shared, ids: &[i64]) -> HashMap<i64, Value> {
    let r: Vec<(i64, String, String, bool)> = sqlx::query_as(
        "SELECT t.line_id, d.title, d.kind, t.late_at IS NOT NULL FROM duty_turns t JOIN duties d ON d.id = t.duty_id WHERE t.line_id IN (SELECT value FROM json_each(?))",
    )
    .bind(json!(ids).to_string()).fetch_all(&state.db).await.unwrap_or_default();
    r.into_iter().map(|(l, title, kind, late)| (l, json!({ "title": title, "kind": kind, "late": late }))).collect()
}

// ------------------------------------------------------------------ closing a turn

/// Close the open turn as done, and open the next. False when somebody else got there first.
async fn close_done(state: &Shared, d: &Duty, t: &Turn, by: Option<&str>, note: &str) -> bool {
    let now = now_ms();
    if !move_on(state, d, t, "done", now, by, note).await.unwrap_or(false) {
        return false;
    }
    if let Some(uid) = by {
        let area = kind_of(&d.kind).map(|k| k.area).unwrap_or("duties");
        let line: Option<i64> = if d.kind == "custom" {
            None
        } else {
            sqlx::query_scalar("SELECT MAX(id) FROM staff_log WHERE by_id = ? AND kind = ? AND at > ?").bind(uid).bind(area).bind(now - 60_000).fetch_one(&state.db).await.ok().flatten()
        };
        let line = match line {
            Some(l) => Some(l),
            None => d.line(Line::by(uid, "duties", format!("Done: {}", d.title)).note(note).tone("good")).save(state).await,
        };
        let _ = sqlx::query("UPDATE duty_turns SET line_id = ? WHERE id = ?").bind(line).bind(t.id).execute(&state.db).await;
    }
    forget_notices(state, d, &t.who).await;
    changed(state, d).await;
    true
}

/// Close this turn and open the one after it. Done early, the next only counts from the time this
/// one was due. Both in one step: tick() opens a turn for a duty it finds without one, and in
/// between it would open the same time again. False when somebody else closed it first.
async fn move_on(state: &Shared, d: &Duty, t: &Turn, to: &str, now: i64, by: Option<&str>, note: &str) -> sqlx::Result<bool> {
    let mut tx = state.db.begin().await?;
    let n = sqlx::query("UPDATE duty_turns SET state = ?, done_at = ?, done_by = ?, note = ? WHERE id = ? AND state = 'open'").bind(to).bind(now).bind(by).bind(note).bind(t.id).execute(&mut *tx).await?.rows_affected();
    if n == 0 {
        return Ok(false);
    }
    if let Some(due) = d.next(now.max(t.due_at)) {
        start_turn(&mut *tx, d, t.due_at, due).await;
    }
    tx.commit().await?;
    Ok(true)
}

async fn forget_notices(state: &Shared, d: &Duty, uid: &str) {
    clear_ref(state, uid, "duty_due", &d.id).await;
    clear_ref(state, &d.from_id, "duty_late", &d.id).await;
}

/// Tell the apps of whoever is looking at it.
async fn changed(state: &Shared, d: &Duty) {
    let mut to = vec![d.who.clone(), d.from_id.clone()];
    to.extend(d.cover.clone());
    to.sort();
    to.dedup();
    state.hub.send_users(&to, "DUTIES_UPDATE", &json!({ "id": d.id, "guild_id": d.guild_id }));
}

// ------------------------------------------------------------------ who may give what

/// May this person give duties to (or change the duties of) `uid`?
pub async fn may_give(state: &Shared, auth: &AuthUser, gid: Option<&str>, uid: &str) -> ApiResult<()> {
    const ABOVE: &str = "You can give duties to people below you, and to yourself";
    let me = &auth.id;
    let ok: Option<bool> = sqlx::query_scalar("SELECT is_bot = 0 AND username NOT LIKE 'deleted-%' FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await?;
    if ok != Some(true) || crate::demo::is_demo(uid) || crate::demo::is_demo(me) {
        return Err(AppError::not_found());
    }
    if crate::restrict::is(uid) {
        return Err(AppError::bad("Restricted members can't hold a duty. Make them a full member first."));
    }
    match gid {
        None => {
            if !auth.is_admin {
                return Err(AppError::forbidden());
            }
            if uid != me && !auth.is_master && instance_level(state, uid).await > 0 {
                return Err(AppError::forbidden_msg(ABOVE));
            }
        }
        Some(g) => {
            let p = perms::require_guild(&state.db, g, me, perms::VIEW).await?;
            if p & (perms::ADMINISTRATOR | perms::MANAGE_GUILD | perms::MANAGE_ROLES | perms::MANAGE_CHANNELS) == 0 {
                return Err(AppError::forbidden());
            }
            let member: Option<i64> = sqlx::query_scalar("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?").bind(g).bind(uid).fetch_optional(&state.db).await?;
            if member.is_none() {
                return Err(AppError::bad("They aren't in this server"));
            }
            if uid != me {
                let (mine, theirs) = (rank(state, g, me).await?, rank(state, g, uid).await?);
                if !matches!((mine, theirs), (None, Some(_))) && !matches!((mine, theirs), (Some(m), Some(t)) if t < m) {
                    return Err(AppError::forbidden_msg(ABOVE));
                }
            }
        }
    }
    Ok(())
}

/// A ready-made duty opens one thing: only someone who can do that thing gives it.
async fn may_give_kind(state: &Shared, auth: &AuthUser, gid: Option<&str>, kind: &str) -> ApiResult<()> {
    let k = kind_of(kind).ok_or_else(|| AppError::bad("no such duty"))?;
    if !k.on || (gid.is_none() && !k.instance) || (gid.is_some() && !k.guild) {
        return Err(AppError::bad("That duty can't be given here"));
    }
    let ok = match (kind, gid) {
        ("backups", _) => auth.is_master,
        ("reports", None) => auth.is_admin,
        ("reports", Some(g)) => auth.is_admin || rank(state, g, &auth.id).await?.is_none(),
        ("joins", Some(g)) => crate::api::discover::is_staff(perms::guild_perms(&state.db, g, &auth.id).await?),
        _ => true,
    };
    if ok { Ok(()) } else { Err(AppError::forbidden_msg("You can only give out what you can do yourself")) }
}

async fn may_change(state: &Shared, auth: &AuthUser, d: &Duty) -> ApiResult<()> {
    may_give(state, auth, d.gid(), &d.who).await?;
    // a duty somebody above gave you isn't yours to change or drop
    if d.who == auth.id && d.from_id != auth.id {
        let boss_left = match d.gid() {
            Some(g) => rank(state, g, &auth.id).await?.is_none(),
            None => auth.is_master,
        };
        if !boss_left {
            return Err(AppError::forbidden_msg("Whoever gave you this duty can change it"));
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ giving, changing, taking away

#[derive(Deserialize)]
pub struct Give {
    kind: String,
    #[serde(default)]
    title: String,
    who: String,
    #[serde(default)]
    cover: Option<String>,
    every: String,
    #[serde(default)]
    on_day: Option<i64>,
    #[serde(default)]
    on_month: Option<i64>,
    time: String,
    tz: String,
    #[serde(default = "yes")]
    remind: bool,
    #[serde(default = "yes")]
    tell: bool,
    #[serde(default)]
    late_days: Option<i64>,
    #[serde(default)]
    opens: Option<Value>,
}
fn yes() -> bool {
    true
}

async fn check(state: &Shared, auth: &AuthUser, gid: Option<&str>, r: &Give) -> ApiResult<Duty> {
    may_give(state, auth, gid, &r.who).await?;
    may_give_kind(state, auth, gid, &r.kind).await?;
    let cover = r.cover.clone().filter(|c| !c.is_empty());
    if let Some(c) = &cover {
        if *c == r.who {
            return Err(AppError::bad("Pick someone else to cover for them"));
        }
        may_give(state, auth, gid, c).await?;
    }
    if r.kind != "custom" {
        for u in [Some(&r.who), cover.as_ref()].into_iter().flatten() {
            if crate::kids::is_kid(state, u).await {
                return Err(AppError::bad("Kid accounts can only hold a duty you write yourself"));
            }
        }
    }
    let title: String = r.title.trim().chars().filter(|c| !c.is_control()).take(80).collect();
    let title = if r.kind == "custom" { title } else { kind_of(&r.kind).map(|k| k.title.to_string()).unwrap_or_default() };
    if title.is_empty() {
        return Err(AppError::bad("Say what the duty is"));
    }
    if !["day", "weekday", "week", "month", "quarter"].contains(&r.every.as_str()) {
        return Err(AppError::bad("Pick how often"));
    }
    let on_day = r.on_day.unwrap_or(1);
    let on_month = r.on_month.unwrap_or(0);
    let day_ok = match r.every.as_str() {
        "week" => (0..=6).contains(&on_day),
        "month" | "quarter" => (1..=31).contains(&on_day) && (0..=2).contains(&on_month),
        _ => true,
    };
    if !day_ok || NaiveTime::parse_from_str(&r.time, "%H:%M").is_err() || r.time.len() != 5 {
        return Err(AppError::bad("Pick a day and a time"));
    }
    if r.tz.parse::<chrono_tz::Tz>().is_err() {
        return Err(AppError::bad("That time zone isn't one I know"));
    }
    let opens = r.opens.clone().filter(|o| o.as_object().map(|m| m.len() <= 20 && m.values().all(|v| v.is_boolean())).unwrap_or(false)).unwrap_or_else(|| json!({}));
    let opens = if r.kind == "backups" { crate::backup::duty::switches(&opens) } else { opens };
    Ok(Duty {
        id: new_id(),
        guild_id: gid.map(str::to_string),
        kind: r.kind.clone(),
        title,
        who: r.who.clone(),
        cover,
        from_id: auth.id.clone(),
        every: r.every.clone(),
        on_day,
        on_month,
        time: r.time.clone(),
        tz: r.tz.clone(),
        remind: r.remind,
        tell: r.tell,
        late_days: r.late_days.unwrap_or(1).clamp(1, 30),
        opens: opens.to_string(),
    })
}

async fn data(state: &Shared, d: &Duty) -> Value {
    let guild = match d.gid() {
        Some(g) => guild_brief(state, g).await,
        None => Value::Null,
    };
    let v = json!({ "duty": d.kind, "duty_id": d.id, "title": d.title, "guild": guild, "who": who(state, &d.who).await, "from": who(state, &d.from_id).await, "every": d.every, "on_day": d.on_day, "on_month": d.on_month, "time": d.time });
    if d.kind == "backups" { with(v, crate::backup::duty::newest(state).await) } else { v }
}

fn with(mut v: Value, more: Value) -> Value {
    if let (Some(a), Some(b)) = (v.as_object_mut(), more.as_object()) {
        a.extend(b.clone());
    }
    v
}

async fn give(state: &Shared, auth: &AuthUser, gid: Option<&str>, r: Give) -> ApiResult<Json<Value>> {
    let d = check(state, auth, gid, &r).await?;
    let live: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM duties WHERE ended_at IS NULL AND guild_id IS ?").bind(gid).fetch_one(&state.db).await?;
    if live >= MAX_LIVE {
        return Err(AppError::bad("That's a lot of duties. Take some away first."));
    }
    if d.kind != "custom" {
        let twice: Option<i64> = sqlx::query_scalar("SELECT 1 FROM duties WHERE ended_at IS NULL AND kind = ? AND guild_id IS ? AND who = ?").bind(&d.kind).bind(gid).bind(&d.who).fetch_optional(&state.db).await?;
        if twice.is_some() {
            return Err(AppError::bad("They already have that duty"));
        }
    }
    let now = now_ms();
    let due = d.next(now).ok_or_else(|| AppError::bad("Pick a day and a time"))?;
    sqlx::query("INSERT INTO duties (id, guild_id, kind, title, who, cover, from_id, every, on_day, on_month, time, tz, remind, tell, late_days, opens, created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&d.id).bind(&d.guild_id).bind(&d.kind).bind(&d.title).bind(&d.who).bind(&d.cover).bind(&d.from_id).bind(&d.every).bind(d.on_day).bind(d.on_month)
        .bind(&d.time).bind(&d.tz).bind(d.remind).bind(d.tell).bind(d.late_days).bind(&d.opens).bind(now).execute(&state.db).await?;
    start_turn(&state.db, &d, now, due).await;
    given(state, auth, &d).await;
    Ok(Json(duty_json(state, &d, &auth.id, true).await))
}

/// Say who got it: a notice for them (not for yourself) and a line in the log.
async fn given(state: &Shared, auth: &AuthUser, d: &Duty) {
    if d.who == auth.id {
        d.line(Line::by(&auth.id, "duties", format!("Took on a duty: {}", d.title))).save(state).await;
    } else {
        d.line(Line::by(&auth.id, "duties", format!("Gave {{target}} a duty: {}", d.title)).target(&d.who)).save(state).await;
        notify_once(state, &d.who, "duty_given", &d.id, data(state, d).await).await;
        crate::pushes::notice(state, &d.who, "You have a duty", &d.title).await;
    }
    changed(state, d).await;
}

async fn instance_give(State(state): State<Shared>, auth: AuthUser, Json(r): Json<Give>) -> ApiResult<Json<Value>> {
    give(&state, &auth, None, r).await
}

async fn guild_give(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Json(r): Json<Give>) -> ApiResult<Json<Value>> {
    give(&state, &auth, Some(&gid), r).await
}

/// PATCH /api/duties/{id}: the whole duty again, as the window sends it.
async fn edit(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<Give>) -> ApiResult<Json<Value>> {
    let old = load(&state, &id).await?;
    may_change(&state, &auth, &old).await?;
    if r.kind != old.kind {
        return Err(AppError::bad("Take this duty away and give the other one"));
    }
    let mut d = check(&state, &auth, old.gid(), &r).await?;
    d.id = old.id.clone();
    let moved = d.who != old.who;
    if moved && d.kind != "custom" {
        let twice: Option<i64> = sqlx::query_scalar("SELECT 1 FROM duties WHERE ended_at IS NULL AND kind = ? AND guild_id IS ? AND who = ?").bind(&d.kind).bind(&d.guild_id).bind(&d.who).fetch_optional(&state.db).await?;
        if twice.is_some() {
            return Err(AppError::bad("They already have that duty"));
        }
    }
    sqlx::query("UPDATE duties SET title = ?, who = ?, cover = ?, from_id = ?, every = ?, on_day = ?, on_month = ?, time = ?, tz = ?, remind = ?, tell = ?, late_days = ?, opens = ? WHERE id = ?")
        .bind(&d.title).bind(&d.who).bind(&d.cover).bind(&d.from_id).bind(&d.every).bind(d.on_day).bind(d.on_month).bind(&d.time).bind(&d.tz).bind(d.remind).bind(d.tell).bind(d.late_days).bind(&d.opens).bind(&d.id)
        .execute(&state.db).await?;
    let when = |x: &Duty| (x.every.clone(), x.on_day, x.on_month, x.time.clone(), x.tz.clone());
    let now = now_ms();
    if moved || when(&d) != when(&old) {
        // the new person (or the new times) starts fresh; what was late stays in the history
        let open = open_turn(&state, &d.id).await;
        if let Some(t) = &open {
            forget_notices(&state, &old, &t.who).await;
        }
        // new times for the same person keep the reminder: nothing else tells them
        let opens_at = open.as_ref().filter(|_| !moved).map(|t| t.opens_at.min(now)).unwrap_or(now);
        let mut tx = state.db.begin().await?; // in one step, as in move_on
        if let Some(t) = open {
            if t.due_at <= now {
                sqlx::query("UPDATE duty_turns SET state = 'missed' WHERE id = ? AND state = 'open'").bind(t.id).execute(&mut *tx).await?;
                sqlx::query("INSERT INTO duty_turns (duty_id, who, opens_at, due_at, state, note) VALUES (?,?,?,?,'skipped','Changed')").bind(&d.id).bind(&t.who).bind(now).bind(now).execute(&mut *tx).await?;
            } else {
                sqlx::query("DELETE FROM duty_turns WHERE id = ?").bind(t.id).execute(&mut *tx).await?;
            }
        }
        if let Some(due) = d.next(now) {
            start_turn(&mut *tx, &d, opens_at, due).await;
        }
        tx.commit().await?;
    } else if d.cover != old.cover {
        // whoever was covering no longer does
        sqlx::query("UPDATE duty_turns SET who = ? WHERE duty_id = ? AND state = 'open'").bind(&d.who).bind(&d.id).execute(&state.db).await?;
    }
    if moved {
        clear_ref(&state, &old.who, "duty_given", &d.id).await;
        if old.who != auth.id {
            notify_once(&state, &old.who, "duty_ended", &d.id, data(&state, &old).await).await;
            d.line(Line::by(&auth.id, "duties", format!("Took a duty from {{target}}: {}", old.title)).target(&old.who)).save(&state).await;
        }
        given(&state, &auth, &d).await;
        changed(&state, &old).await;
    } else {
        let l = if d.who == auth.id { Line::by(&auth.id, "duties", format!("Changed their own duty: {}", d.title)) } else { Line::by(&auth.id, "duties", format!("Changed {{target}}'s duty: {}", d.title)).target(&d.who) };
        d.line(l).save(&state).await;
        changed(&state, &d).await;
    }
    Ok(Json(duty_json(&state, &d, &auth.id, true).await))
}

async fn end(state: &Shared, d: &Duty) {
    let now = now_ms();
    let _ = sqlx::query("UPDATE duties SET ended_at = ? WHERE id = ? AND ended_at IS NULL").bind(now).bind(&d.id).execute(&state.db).await;
    if let Some(t) = open_turn(state, &d.id).await {
        forget_notices(state, d, &t.who).await;
        let _ = sqlx::query("UPDATE duty_turns SET state = CASE WHEN due_at <= ? THEN 'missed' ELSE 'skipped' END WHERE id = ?").bind(now).bind(t.id).execute(&state.db).await;
    }
    clear_ref(state, &d.who, "duty_given", &d.id).await;
    changed(state, d).await;
}

/// DELETE /api/duties/{id}: take it away.
async fn take_away(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let d = load(&state, &id).await?;
    may_change(&state, &auth, &d).await?;
    end(&state, &d).await;
    if d.who == auth.id {
        d.line(Line::by(&auth.id, "duties", format!("Dropped their own duty: {}", d.title))).save(&state).await;
    } else {
        notify_once(&state, &d.who, "duty_ended", &d.id, data(&state, &d).await).await;
        d.line(Line::by(&auth.id, "duties", format!("Took a duty from {{target}}: {}", d.title)).target(&d.who)).save(&state).await;
    }
    Ok(Json(json!({ "ok": true })))
}

// ------------------------------------------------------------------ doing it

#[derive(Deserialize, Default)]
struct Note {
    #[serde(default)]
    note: String,
}
impl Note {
    fn text(&self) -> String {
        self.note.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect()
    }
}

async fn my_turn(state: &Shared, auth: &AuthUser, id: &str) -> ApiResult<(Duty, Turn)> {
    let d = load(state, id).await?;
    let t = open_turn(state, id).await.ok_or_else(AppError::not_found)?;
    if t.who != auth.id && d.who != auth.id {
        return Err(AppError::not_found());
    }
    Ok((d, t))
}

/// POST /api/duties/{id}/done {note}: mark a duty somebody wrote as done.
async fn done(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<Note>) -> ApiResult<Json<Value>> {
    let (d, t) = my_turn(&state, &auth, &id).await?;
    if d.kind != "custom" {
        return Err(AppError::bad("This one ticks itself off"));
    }
    if t.opens_at > now_ms() {
        return Err(AppError::bad("It's already done for this time"));
    }
    if !close_done(&state, &d, &t, Some(&auth.id), &r.text()).await {
        return Err(AppError::conflict("It was just marked done"));
    }
    Ok(Json(duty_json(&state, &d, &auth.id, false).await))
}

/// POST /api/duties/{id}/cant {note}: "Can't do it this time". It goes to whoever covers; with
/// nobody to cover it's skipped, and whoever gave it is told.
async fn cant(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(r): Json<Note>) -> ApiResult<Json<Value>> {
    let (d, t) = my_turn(&state, &auth, &id).await?;
    if t.who != auth.id {
        return Err(AppError::bad("Someone is already covering this one"));
    }
    if t.opens_at > now_ms() {
        return Err(AppError::bad("It's already done for this time"));
    }
    let note = r.text();
    let cover = match d.cover.clone().filter(|c| *c != t.who) {
        Some(c) if holder_ok(&state, &d, &c).await => Some(c),
        _ => None,
    };
    d.line(Line::by(&auth.id, "duties", format!("Can't do it this time: {}", d.title)).note(&note).tone("warn")).save(&state).await;
    clear_ref(&state, &auth.id, "duty_due", &d.id).await;
    match &cover {
        Some(c) => {
            sqlx::query("UPDATE duty_turns SET who = ? WHERE id = ? AND state = 'open'").bind(c).bind(t.id).execute(&state.db).await?;
            notify_once(&state, c, "duty_cover", &d.id, with(data(&state, &d).await, json!({ "note": note, "due_at": t.due_at }))).await;
            crate::pushes::notice(&state, c, "You're covering a duty", &d.title).await;
        }
        None => {
            if move_on(&state, &d, &t, "skipped", now_ms(), Some(&auth.id), &note).await? {
                forget_notices(&state, &d, &t.who).await;
            }
        }
    }
    let to = boss(&state, &d).await;
    if let Some(b) = to.filter(|b| *b != auth.id) {
        let by = who(&state, &auth.id).await;
        let c = match &cover {
            Some(c) => who(&state, c).await,
            None => Value::Null,
        };
        notify_once(&state, &b, "duty_cant", &d.id, with(data(&state, &d).await, json!({ "note": note, "by": by, "cover": c }))).await;
    }
    changed(&state, &d).await;
    Ok(Json(duty_json(&state, &d, &auth.id, false).await))
}

/// POST /api/duties/{id}/remind: someone above nudges them.
async fn remind(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let d = load(&state, &id).await?;
    may_give(&state, &auth, d.gid(), &d.who).await?;
    let t = open_turn(&state, &id).await.ok_or_else(AppError::not_found)?;
    let now = now_ms();
    if t.reminded_at.max(t.late_reminded_at).map(|x| now - x < 10 * 60_000).unwrap_or(false) {
        return Err(AppError::bad("They were reminded a few minutes ago"));
    }
    send_reminder(&state, &d, &t, now).await;
    sqlx::query("UPDATE duty_turns SET reminded_at = ? WHERE id = ?").bind(now).bind(t.id).execute(&state.db).await?;
    d.line(Line::by(&auth.id, "duties", format!("Reminded {{target}}: {}", d.title)).target(&t.who)).save(&state).await;
    Ok(Json(json!({ "ok": true })))
}

async fn send_reminder(state: &Shared, d: &Duty, t: &Turn, now: i64) {
    let late = late_since(state, d, t, now).await;
    let w = waiting(state, d, &t.who).await;
    let v = with(data(state, d).await, json!({ "due_at": t.due_at, "late_days": late.map(|s| days_late(s, now)), "waiting": w.map(|x| x.0) }));
    notify_once(state, &t.who, "duty_due", &d.id, v).await;
    crate::pushes::notice(state, &t.who, if late.is_some() { "A duty of yours is late" } else { "You have a duty today" }, &d.title).await;
}

// ------------------------------------------------------------------ showing them

async fn duty_json(state: &Shared, d: &Duty, me: &str, can_change: bool) -> Value {
    let now = now_ms();
    let t = open_turn(state, &d.id).await;
    let last: Option<(String, Option<i64>)> = sqlx::query_as("SELECT state, done_at FROM duty_turns WHERE duty_id = ? AND state != 'open' ORDER BY id DESC LIMIT 1").bind(&d.id).fetch_optional(&state.db).await.ok().flatten();
    let last_done: Option<i64> = sqlx::query_scalar("SELECT MAX(done_at) FROM duty_turns WHERE duty_id = ? AND state = 'done'").bind(&d.id).fetch_one(&state.db).await.ok().flatten();
    let since = match &t {
        Some(t) => late_since(state, d, t, now).await,
        None => None,
    };
    let turn_who = t.as_ref().map(|t| t.who.clone()).unwrap_or_else(|| d.who.clone());
    let w = waiting(state, d, &turn_who).await;
    let done_now = last.as_ref().map(|l| l.0 == "done").unwrap_or(false);
    let status = match &t {
        _ if since.is_some() => "late",
        // caught up: they did it, and nothing new is waiting
        _ if done_now && w.map(|x| x.0) == Some(0) => "done",
        // done for this time, or done and the next time is more than two days off
        Some(t) if done_now && (now < t.opens_at || t.due_at - now > 2 * DAY) => "done",
        _ => "due",
    };
    let guild = match d.gid() {
        Some(g) => guild_brief(state, g).await,
        None => Value::Null,
    };
    let month = now - 30 * DAY;
    let (n, of): (i64, i64) = sqlx::query_as("SELECT COALESCE(SUM(state = 'done'), 0), COUNT(*) FROM duty_turns WHERE duty_id = ? AND state IN ('done','missed') AND due_at > ?").bind(&d.id).bind(month).fetch_one(&state.db).await.unwrap_or((0, 0));
    json!({
        "id": d.id, "kind": d.kind, "title": d.title, "guild": guild,
        "who": who(state, &d.who).await,
        "cover": match &d.cover { Some(c) => who(state, c).await, None => Value::Null },
        "covering": if turn_who != d.who { who(state, &turn_who).await } else { Value::Null },
        "from": who(state, &d.from_id).await,
        "every": d.every, "on_day": d.on_day, "on_month": d.on_month, "time": d.time, "tz": d.tz,
        "remind": d.remind, "tell": d.tell, "tell_after_days": d.late_days,
        "opens": serde_json::from_str::<Value>(&d.opens).unwrap_or_else(|_| json!({})),
        "status": status,
        "late_since": since, "late_days": since.map(|s| days_late(s, now)),
        "due_at": t.as_ref().map(|t| t.due_at), "last_done_at": last_done,
        "waiting": w.map(|x| x.0), "waiting_since": w.and_then(|x| x.1),
        "done_30": n, "of_30": of,
        // doing it counts now (not already done for this time), and it's marked by hand
        "mine": turn_who == me, "can_mark": d.kind == "custom" && turn_who == me && t.as_ref().map(|t| t.opens_at <= now).unwrap_or(false),
        "can_skip": turn_who == me && t.as_ref().map(|t| t.opens_at <= now).unwrap_or(false),
        "can_change": can_change,
    })
}

async fn live(state: &Shared, gid: Option<&str>) -> ApiResult<Vec<Duty>> {
    Ok(sqlx::query_as::<_, Duty>(&format!("SELECT {COLS} FROM duties WHERE ended_at IS NULL AND guild_id IS ? ORDER BY created_at")).bind(gid).fetch_all(&state.db).await?)
}

/// What someone sees on the "Staff duties" page: the duties of people below them, their own,
/// and any they gave.
async fn list(state: &Shared, auth: &AuthUser, gid: Option<&str>, q: &ListQ) -> ApiResult<Json<Value>> {
    let can_give = may_give(state, auth, gid, &auth.id).await.is_ok();
    if q.people.is_some() {
        return Ok(Json(json!({ "people": if can_give { may_get(state, auth, gid).await? } else { vec![] } })));
    }
    let mut out = vec![];
    for d in live(state, gid).await? {
        let change = may_change(state, auth, &d).await.is_ok();
        if change || d.who == auth.id || d.from_id == auth.id || d.cover.as_deref() == Some(&auth.id) {
            out.push(duty_json(state, &d, &auth.id, change).await);
        }
    }
    let mut kinds = vec![];
    for k in &KINDS {
        if may_give_kind(state, auth, gid, k.id).await.is_ok() {
            kinds.push(json!({ "id": k.id, "title": k.title, "done": k.done }));
        }
    }
    Ok(Json(json!({ "duties": out, "kinds": if can_give { kinds } else { vec![] }, "can_give": can_give })))
}

#[derive(Deserialize)]
struct ListQ {
    /// "1": only the people this person may give a duty to (the window asks when it opens)
    people: Option<String>,
}

async fn may_get(state: &Shared, auth: &AuthUser, gid: Option<&str>) -> ApiResult<Vec<Value>> {
    let mut people = vec![];
        let ids: Vec<String> = match gid {
            Some(g) => sqlx::query_scalar("SELECT m.user_id FROM members m JOIN users u ON u.id = m.user_id WHERE m.guild_id = ? AND u.is_bot = 0 ORDER BY u.display_name COLLATE NOCASE LIMIT 3000").bind(g).fetch_all(&state.db).await?,
            None => sqlx::query_scalar("SELECT id FROM users WHERE is_bot = 0 ORDER BY instance_role = 'user', display_name COLLATE NOCASE LIMIT 3000").fetch_all(&state.db).await?,
        };
        for u in ids {
            if may_give(state, auth, gid, &u).await.is_ok() {
                let standing = match gid {
                    Some(g) => crate::stafflog::guild_standing(state, g, &u).await.0,
                    None => crate::stafflog::level_name(instance_level(state, &u).await).into(),
                };
                people.push(with(who(state, &u).await, json!({ "standing": standing })));
            }
        }
    Ok(people)
}

async fn instance_list(State(state): State<Shared>, auth: AuthUser, Query(q): Query<ListQ>) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    list(&state, &auth, None, &q).await
}

async fn guild_list(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Query(q): Query<ListQ>) -> ApiResult<Json<Value>> {
    perms::require_guild(&state.db, &gid, &auth.id, perms::VIEW).await?;
    list(&state, &auth, Some(&gid), &q).await
}

/// GET /api/duties/mine: every duty I hold or cover, here and in every server.
async fn mine(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let ds: Vec<Duty> = sqlx::query_as::<_, Duty>(&format!(
        "SELECT {COLS} FROM duties d WHERE d.ended_at IS NULL AND (d.who = ?1 OR EXISTS (SELECT 1 FROM duty_turns t WHERE t.duty_id = d.id AND t.state = 'open' AND t.who = ?1)) ORDER BY d.created_at"
    ))
    .bind(&auth.id).fetch_all(&state.db).await?;
    let mut out = vec![];
    for d in ds {
        let change = may_change(&state, &auth, &d).await.is_ok();
        out.push(duty_json(&state, &d, &auth.id, change).await);
    }
    Ok(Json(json!({ "duties": out })))
}

/// One person's duties, for the card behind their name in the staff log.
pub async fn of_person(state: &Shared, gid: Option<&str>, uid: &str) -> ApiResult<Value> {
    let mut out = vec![];
    for d in live(state, gid).await? {
        if d.who == uid {
            out.push(duty_json(state, &d, "", false).await);
        }
    }
    Ok(json!(out))
}

/// GET /api/duties/{id}/history: the last times it came round.
async fn history(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let d = load(&state, &id).await?;
    if d.who != auth.id && d.from_id != auth.id {
        may_change(&state, &auth, &d).await?;
    }
    let ts: Vec<Turn> = sqlx::query_as::<_, Turn>(&format!("SELECT {TURN} FROM duty_turns WHERE duty_id = ? AND state != 'open' AND note != 'Changed' ORDER BY id DESC LIMIT 60")).bind(&id).fetch_all(&state.db).await?;
    let mut out = vec![];
    for t in ts {
        out.push(json!({
            "due_at": t.due_at, "state": t.state, "done_at": t.done_at, "note": t.note, "late": t.late_at.is_some(),
            "who": who(&state, &t.who).await,
            "done_by": match &t.done_by { Some(b) => who(&state, b).await, None => Value::Null },
        }));
    }
    Ok(Json(json!({ "duty": duty_json(&state, &d, &auth.id, false).await, "turns": out })))
}

// ------------------------------------------------------------------ the clock

/// Can this person still hold it: they're still here, and not restricted since?
async fn holder_ok(state: &Shared, d: &Duty, uid: &str) -> bool {
    if crate::restrict::is(uid) {
        return false;
    }
    match d.gid() {
        Some(g) => sqlx::query_scalar::<_, i64>("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?").bind(g).bind(uid).fetch_optional(&state.db).await,
        None => sqlx::query_scalar::<_, i64>("SELECT 1 FROM users WHERE id = ? AND username NOT LIKE 'deleted-%'").bind(uid).fetch_optional(&state.db).await,
    }
    // a database hiccup isn't somebody leaving
    .map(|x| x.is_some()).unwrap_or(true)
}

/// Who hears about it: whoever gave it, or once they're gone (or no longer above them) the
/// server's Owner or the Master Admin.
async fn boss(state: &Shared, d: &Duty) -> Option<String> {
    let still = match d.gid() {
        Some(g) => {
            let member = holder_ok(state, d, &d.from_id).await;
            let (a, b) = (rank(state, g, &d.from_id).await.ok()?, rank(state, g, &d.who).await.ok()?);
            member && (d.from_id == d.who || a.is_none() || matches!((a, b), (Some(a), Some(b)) if b < a))
        }
        None => d.from_id == d.who || instance_level(state, &d.from_id).await > instance_level(state, &d.who).await,
    };
    if still {
        return Some(d.from_id.clone());
    }
    match d.gid() {
        Some(g) => sqlx::query_scalar("SELECT owner_id FROM guilds WHERE id = ?").bind(g).fetch_optional(&state.db).await.ok().flatten(),
        None => sqlx::query_scalar("SELECT id FROM users WHERE instance_role = 'master' LIMIT 1").fetch_optional(&state.db).await.ok().flatten(),
    }
}

pub fn start(state: Shared) {
    // tests turn the clock up
    let every = std::env::var("LLAMBLE_DUTIES_TICK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60_000u64).max(50);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(every)).await;
            let ds: Vec<Duty> = sqlx::query_as::<_, Duty>(&format!("SELECT {COLS} FROM duties WHERE ended_at IS NULL")).fetch_all(&state.db).await.unwrap_or_default();
            for d in ds {
                tick(&state, &d, now_ms()).await;
            }
        }
    });
}

async fn tick(state: &Shared, d: &Duty, now: i64) {
    if let Some(g) = d.gid() {
        match sqlx::query_scalar::<_, i64>("SELECT 1 FROM guilds WHERE id = ?").bind(g).fetch_optional(&state.db).await {
            Ok(None) => return end(state, d).await,
            Err(_) => return,
            _ => {}
        }
    }
    if !holder_ok(state, d, &d.who).await {
        end(state, d).await;
        d.line(Line::itself("duties", format!("Duty ended: {}", d.title)).note("The person who had it left")).save(state).await;
        if let Some(b) = boss(state, d).await.filter(|b| *b != d.who) {
            notify_once(state, &b, "duty_left", &d.id, data(state, d).await).await;
        }
        return;
    }
    let Some(t) = open_turn(state, &d.id).await else {
        if let Some(due) = d.next(now) {
            start_turn(&state.db, d, now, due).await;
        }
        return;
    };
    if t.who != d.who && !holder_ok(state, d, &t.who).await {
        let _ = sqlx::query("UPDATE duty_turns SET who = ? WHERE id = ?").bind(&d.who).bind(t.id).execute(&state.db).await;
        return;
    }
    let left = waiting(state, d, &t.who).await.map(|w| w.0);
    // the morning reminder; nothing waiting means there's nothing to remind them of. Given after
    // that time, for the same day: they've only just been told, so there's no reminder on top.
    let remind_at = reminder_at(&d.tz, t.due_at);
    if t.reminded_at.is_none() && t.opens_at < remind_at && now >= remind_at && now < t.due_at {
        let _ = sqlx::query("UPDATE duty_turns SET reminded_at = ? WHERE id = ?").bind(now).bind(t.id).execute(&state.db).await;
        if left != Some(0) {
            send_reminder(state, d, &t, now).await;
            d.line(Line::itself("duties", format!("Reminder sent: {}", d.title)).about(&t.who).tone("warn")).save(state).await;
        }
    }
    if now < t.due_at {
        return;
    }
    // it's due: nothing waiting counts as done, whoever did it
    if left == Some(0) {
        // somebody may have cleared the last one this instant: let their own tick go first
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        close_done(state, d, &t, None, "Nothing was waiting").await;
        return;
    }
    if t.late_at.is_none() {
        let _ = sqlx::query("UPDATE duty_turns SET late_at = ? WHERE id = ?").bind(now).bind(t.id).execute(&state.db).await;
        d.line(Line::itself("duties", format!("Missed: {}", d.title)).about(&t.who).tone("bad")).save(state).await;
        changed(state, d).await;
    }
    // the next time came round and it still isn't done
    if let Some(due) = latest_due(d, t.due_at, now) {
        let _ = sqlx::query("UPDATE duty_turns SET state = 'missed' WHERE id = ? AND state = 'open'").bind(t.id).execute(&state.db).await;
        start_turn(&state.db, d, t.due_at, due).await;
        let _ = sqlx::query("UPDATE duty_turns SET told_at = ? WHERE duty_id = ? AND state = 'open'").bind(t.told_at).bind(&d.id).execute(&state.db).await;
        return;
    }
    if d.remind && t.late_reminded_at.is_none() && now >= morning(&d.tz, t.due_at, 1) {
        let _ = sqlx::query("UPDATE duty_turns SET late_reminded_at = ? WHERE id = ?").bind(now).bind(t.id).execute(&state.db).await;
        send_reminder(state, d, &t, now).await;
        d.line(Line::itself("duties", format!("Reminder sent: {}", d.title)).about(&t.who).tone("warn")).save(state).await;
    }
    // tell whoever gave it, once for each time it falls behind
    let since = late_since(state, d, &t, now).await.unwrap_or(t.due_at);
    if d.tell && t.told_at.is_none() && now - since >= d.late_days * DAY {
        let _ = sqlx::query("UPDATE duty_turns SET told_at = ? WHERE id = ?").bind(now).bind(t.id).execute(&state.db).await;
        if let Some(b) = boss(state, d).await.filter(|b| *b != t.who) {
            let v = with(data(state, d).await, json!({ "who": who(state, &t.who).await, "since": since, "late_days": days_late(since, now), "waiting": left, "reminded": d.remind }));
            notify_once(state, &b, "duty_late", &d.id, v).await;
            crate::pushes::notice(state, &b, "A duty is late", &d.title).await;
            d.line(Line::itself("duties", format!("Told {{target}} it's late: {}", d.title)).target(&b).about(&t.who).tone("warn")).save(state).await;
        }
    }
}

/// Old turns, and duties that ended long ago, go with the staff log's own lines.
pub async fn purge(state: &Shared) {
    let cutoff = now_ms() - crate::stafflog::keep_days(state).await * DAY;
    let _ = sqlx::query("DELETE FROM duty_turns WHERE state != 'open' AND due_at < ?").bind(cutoff).execute(&state.db).await;
    let _ = sqlx::query("DELETE FROM duties WHERE ended_at < ?").bind(cutoff).execute(&state.db).await;
}


#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str, tz: &str) -> i64 {
        let n = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap();
        local_ms(parse_tz(tz), n.date(), n.time()).unwrap()
    }

    #[test]
    fn comes_round() {
        let z = "America/New_York";
        let n = |every: &str, d, m, t: &str, after: &str| next_due(every, d, m, t, z, ms(after, z)).unwrap();
        assert_eq!(n("day", 1, 0, "21:00", "2026-12-30 20:00"), ms("2026-12-30 21:00", z));
        assert_eq!(n("day", 1, 0, "21:00", "2026-12-30 21:00"), ms("2026-12-31 21:00", z));
        // Friday evening: the next weekday is Monday
        assert_eq!(n("weekday", 1, 0, "17:00", "2027-01-01 18:00"), ms("2027-01-04 17:00", z));
        assert_eq!(n("week", 0, 0, "21:00", "2026-12-30 08:00"), ms("2027-01-03 21:00", z));
        // the 31st of a short month is its last day
        assert_eq!(n("month", 31, 0, "09:00", "2027-02-01 00:00"), ms("2027-02-28 09:00", z));
        assert_eq!(n("quarter", 1, 0, "09:00", "2027-01-02 00:00"), ms("2027-04-01 09:00", z));
        // the clocks change on March 14: still 9 PM on the wall
        assert_eq!(n("day", 1, 0, "21:00", "2027-03-13 21:30"), ms("2027-03-14 21:00", z));
    }

    #[test]
    fn reminders() {
        let z = "America/New_York";
        assert_eq!(reminder_at(z, ms("2026-12-30 21:00", z)), ms("2026-12-30 09:00", z));
        assert_eq!(reminder_at(z, ms("2026-12-30 08:00", z)), ms("2026-12-30 05:00", z));
        assert_eq!(morning(z, ms("2026-12-30 21:00", z), 1), ms("2026-12-31 09:00", z));
    }
}
