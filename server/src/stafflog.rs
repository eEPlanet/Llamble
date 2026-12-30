//! The staff log: what the people who run things here did, in plain words.
//!
//! There is one log. A server's page shows that server's lines, and the instance's page shows
//! everything. Lines are only ever added: the database itself refuses to change one, and to
//! delete one younger than 90 days. Old lines go once they pass the age the Master Admin
//! picked (a year unless changed).
//!
//! Who sees what: your own lines, and those of people below you. "Below" is checked twice,
//! by where the person stood when they did it and by where they stand now, so moving someone
//! up or down never opens a line to somebody who was under them. A server's Owner sees all
//! of their server's log; the Master Admin sees all of it.
//!
//! What is never in it: the words of a message, who talks to whom, calls, or when someone is
//! online. A line keeps ids, not names, so an erased account's name doesn't live on here.
//!
//! Adding a line: `Line::by(&auth.id, "people", "Kicked {target}").act("kick").target(&uid)
//! .guild(&gid).reason(r).save(&state).await`, or `Line::itself(..)` for things Llamble does
//! on its own. `{target}`, `{space}` and `{n}` ("6 messages") are filled in when it's read.
use crate::api::guilds::{rank, standing_name};
use crate::error::{now_ms, ApiResult, AppError};
use crate::perms;
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

const DAY: i64 = 86_400_000;
/// Nothing younger than this can be deleted, whatever the setting says.
pub const MIN_DAYS: i64 = 90;
const DEFAULT_DAYS: i64 = 365;
const PAGE: i64 = 60;
/// The groups the page can be filtered to.
pub const KINDS: [&str; 9] = ["people", "messages", "roles", "spaces", "settings", "reports", "duties", "backups", "accounts"];

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/staff-log/mine", get(mine))
        .route("/api/admin/staff-log", get(instance))
        .route("/api/admin/staff-log/keep", put(set_keep))
        .route("/api/admin/staff-log/people/{uid}", get(instance_person))
        .route("/api/guilds/{gid}/staff-log", get(guild))
        .route("/api/guilds/{gid}/staff-log/people/{uid}", get(guild_person))
}

pub async fn migrate(pool: &sqlx::SqlitePool) -> anyhow::Result<()> {
    for q in [
        "CREATE TABLE IF NOT EXISTS staff_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            at INTEGER NOT NULL,
            by_id TEXT,                      -- who did it; null: Llamble did it by itself
            subject_id TEXT,                 -- a line about someone's duty: whose
            standing TEXT NOT NULL DEFAULT '', -- their role then, as shown
            level INTEGER NOT NULL DEFAULT 0,  -- where they stood in the server's ladder then
            ilevel INTEGER NOT NULL DEFAULT 0, -- and on the instance (0 member, 1 admin, 2 master)
            guild_id TEXT,                   -- no foreign key: lines outlive a deleted server
            guild_name TEXT,
            space_id TEXT,
            space_name TEXT,
            space_private INTEGER NOT NULL DEFAULT 0,
            kind TEXT NOT NULL,
            act TEXT NOT NULL DEFAULT '',
            text TEXT NOT NULL,
            note TEXT NOT NULL DEFAULT '',
            reason TEXT NOT NULL DEFAULT '',
            target_id TEXT,
            n INTEGER NOT NULL DEFAULT 0,
            tone TEXT NOT NULL DEFAULT ''    -- '' | good | warn | bad
        )",
        "CREATE INDEX IF NOT EXISTS idx_staff_log_guild ON staff_log(guild_id, id)",
        "CREATE INDEX IF NOT EXISTS idx_staff_log_by ON staff_log(by_id, id)",
        "CREATE INDEX IF NOT EXISTS idx_staff_log_at ON staff_log(at)",
        "CREATE TRIGGER IF NOT EXISTS staff_log_fixed BEFORE UPDATE ON staff_log
            BEGIN SELECT RAISE(ABORT, 'staff log lines cannot be changed'); END",
        "CREATE TRIGGER IF NOT EXISTS staff_log_kept BEFORE DELETE ON staff_log
            WHEN OLD.at > (CAST(strftime('%s','now') AS INTEGER) - 90 * 86400) * 1000
            BEGIN SELECT RAISE(ABORT, 'staff log lines are kept for at least 90 days'); END",
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    Ok(())
}

// ------------------------------------------------------------------ adding a line

#[derive(Default, Clone)]
pub struct Line {
    by: Option<String>,
    subject: Option<String>,
    guild: Option<String>,
    guild_name: Option<String>,
    space: Option<(String, String, bool)>,
    kind: &'static str,
    act: &'static str,
    text: String,
    note: String,
    reason: String,
    target: Option<String>,
    n: i64,
    tone: &'static str,
}

fn tidy(s: &str, max: usize) -> String {
    s.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).take(max).collect()
}

impl Line {
    /// Something a person did.
    pub fn by(uid: &str, kind: &'static str, text: impl Into<String>) -> Self {
        Line { by: Some(uid.into()), kind, text: text.into(), ..Default::default() }
    }
    /// Something Llamble did by itself.
    pub fn itself(kind: &'static str, text: impl Into<String>) -> Self {
        Line { kind, text: text.into(), ..Default::default() }
    }
    /// A short code for counting ("kick", "ban", "delete").
    pub fn act(mut self, a: &'static str) -> Self {
        self.act = a;
        self
    }
    /// Who it was done to: `{target}` in the text.
    pub fn target(mut self, uid: &str) -> Self {
        self.target = Some(uid.into());
        self
    }
    /// A by-itself line about somebody's duty: they see it, and so do the people above them.
    pub fn about(mut self, uid: &str) -> Self {
        self.subject = Some(uid.into());
        self
    }
    pub fn guild(mut self, gid: &str) -> Self {
        self.guild = Some(gid.into());
        self
    }
    /// The server's name, for a line added once the server is already gone.
    pub fn guild_named(mut self, name: &str) -> Self {
        self.guild_name = Some(name.into());
        self
    }
    /// The space it happened in (and its server): `{space}` in the text. People who can't see
    /// a private space read "a private space".
    pub fn space(mut self, ch: &crate::models::Channel) -> Self {
        self.guild = ch.guild_id.clone();
        self.space = Some((ch.id.clone(), ch.name.clone(), ch.access == "private"));
        self
    }
    pub fn note(mut self, s: impl AsRef<str>) -> Self {
        self.note = tidy(s.as_ref(), 300);
        self
    }
    pub fn reason(mut self, s: Option<&str>) -> Self {
        self.reason = tidy(s.unwrap_or_default(), 300);
        self
    }
    /// How many messages: `{n}` in the text.
    pub fn count(mut self, n: usize) -> Self {
        self.n = n as i64;
        self
    }
    /// The dot beside it: good (a duty done), warn (a reminder), bad (missed).
    pub fn tone(mut self, t: &'static str) -> Self {
        self.tone = t;
        self
    }

    /// Add it. A line that can't be saved never stops the thing it's about.
    pub async fn save(self, state: &Shared) -> Option<i64> {
        if self.by.iter().chain(&self.subject).any(|u| crate::demo::is_demo(u)) {
            return None; // the reviewers' sandbox is wiped every night
        }
        match self.insert(state).await {
            Ok(id) => Some(id),
            Err(e) => {
                tracing::error!("staff log: couldn't add a line: {}", e.1);
                None
            }
        }
    }

    async fn insert(self, state: &Shared) -> ApiResult<i64> {
        let who = self.by.as_ref().or(self.subject.as_ref());
        let (mut standing, mut level, mut ilevel) = (String::new(), 0, 0);
        if let Some(u) = who {
            ilevel = instance_level(state, u).await;
            if let Some(g) = &self.guild {
                (standing, level) = guild_standing(state, g, u).await;
            }
            if standing.is_empty() {
                standing = level_name(ilevel).into();
            }
        }
        let guild_name = match (&self.guild_name, &self.guild) {
            (Some(n), _) => Some(n.clone()),
            (None, Some(g)) => sqlx::query_scalar("SELECT name FROM guilds WHERE id = ?").bind(g).fetch_optional(&state.db).await?,
            _ => None,
        };
        let (sid, sname, sprivate) = match self.space {
            Some((a, b, c)) => (Some(a), Some(b), c),
            None => (None, None, false),
        };
        let r = sqlx::query(
            "INSERT INTO staff_log (at, by_id, subject_id, standing, level, ilevel, guild_id, guild_name, space_id, space_name, space_private, kind, act, text, note, reason, target_id, n, tone)
             VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )
        .bind(now_ms()).bind(&self.by).bind(&self.subject).bind(standing).bind(level).bind(ilevel).bind(&self.guild).bind(guild_name)
        .bind(sid).bind(sname).bind(sprivate).bind(self.kind).bind(self.act).bind(tidy(&self.text, 300)).bind(&self.note).bind(&self.reason).bind(&self.target).bind(self.n).bind(self.tone)
        .execute(&state.db).await?;
        Ok(r.last_insert_rowid())
    }
}

/// "Turned on X" / "Turned off X".
pub fn turned(on: bool, what: &str) -> String {
    format!("Turned {} {what}", if on { "on" } else { "off" })
}

// ------------------------------------------------------------------ who stands where

pub async fn instance_level(state: &Shared, uid: &str) -> i64 {
    let r: Option<String> = sqlx::query_scalar("SELECT instance_role FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    match r.as_deref() {
        Some("master") => 2,
        Some("admin") => 1,
        _ => 0,
    }
}

pub fn level_name(l: i64) -> &'static str {
    match l {
        2 => "Master Admin",
        1 => "Admin",
        _ => "",
    }
}

/// Their role's name and place in a server's ladder. The Owner is above everything; so is an
/// instance admin acting on a server they aren't in.
pub async fn guild_standing(state: &Shared, gid: &str, uid: &str) -> (String, i64) {
    let level = match rank(state, gid, uid).await {
        Ok(None) => return ("Owner".into(), i64::MAX),
        Ok(Some(r)) => r,
        Err(_) => return (String::new(), i64::MAX), // the server is gone
    };
    let member: Option<i64> = sqlx::query_scalar("SELECT 1 FROM members WHERE guild_id = ? AND user_id = ?").bind(gid).bind(uid).fetch_optional(&state.db).await.ok().flatten();
    if member.is_none() {
        return (String::new(), if instance_level(state, uid).await > 0 { i64::MAX } else { 0 });
    }
    (standing_name(state, gid, uid).await, level)
}

/// Whose log someone is reading, and how far up they are.
#[derive(Clone)]
enum View {
    /// only my own lines, everywhere
    Mine,
    /// the instance's page, for an admin (1) or the Master Admin (2)
    Instance(i64),
    /// one server's page: (server, my place in its ladder)
    Guild(String, i64),
}

async fn guild_view(state: &Shared, auth: &AuthUser, gid: &str) -> ApiResult<View> {
    let p = perms::require_guild(&state.db, gid, &auth.id, perms::VIEW).await?;
    if !staff_bits(p) {
        return Err(AppError::forbidden());
    }
    Ok(View::Guild(gid.into(), rank(state, gid, &auth.id).await?.unwrap_or(i64::MAX)))
}

/// Anyone who can run a part of a server (they have lines of their own to see).
pub fn staff_bits(p: i64) -> bool {
    p & (perms::ADMINISTRATOR | perms::MANAGE_GUILD | perms::MANAGE_ROLES | perms::MANAGE_CHANNELS | perms::MANAGE_MESSAGES | perms::KICK | perms::BAN) != 0
}

fn instance_view(auth: &AuthUser) -> ApiResult<View> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    Ok(View::Instance(if auth.is_master { 2 } else { 1 }))
}

// ------------------------------------------------------------------ reading

#[derive(Deserialize, Default)]
pub struct Q {
    /// one person's lines
    who: Option<String>,
    kind: Option<String>,
    /// how far back, in days (0: everything kept)
    days: Option<i64>,
    /// the instance's page: "here" (nothing from servers) or a server's id
    place: Option<String>,
    /// lines older than this one
    before: Option<i64>,
    /// "csv": a file with every line the filters let through
    format: Option<String>,
}

#[derive(sqlx::FromRow, Clone)]
struct Row {
    id: i64,
    at: i64,
    by_id: Option<String>,
    subject_id: Option<String>,
    standing: String,
    guild_id: Option<String>,
    guild_name: Option<String>,
    space_id: Option<String>,
    space_name: Option<String>,
    space_private: bool,
    kind: String,
    act: String,
    text: String,
    note: String,
    reason: String,
    target_id: Option<String>,
    n: i64,
    tone: String,
}
const COLS: &str = "l.id, l.at, l.by_id, l.subject_id, l.standing, l.guild_id, l.guild_name, l.space_id, l.space_name, l.space_private, l.kind, l.act, l.text, l.note, l.reason, l.target_id, l.n, l.tone";

/// The people in this server's log who stand below `level` today (as a JSON list for SQL).
async fn below_now(state: &Shared, gid: &str, level: i64) -> ApiResult<String> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT DISTINCT COALESCE(by_id, subject_id) FROM staff_log WHERE guild_id = ? AND COALESCE(by_id, subject_id) IS NOT NULL").bind(gid).fetch_all(&state.db).await?;
    let mut out = vec![];
    for u in ids {
        if level == i64::MAX || guild_standing(state, gid, &u).await.1 < level {
            out.push(u);
        }
    }
    Ok(json!(out).to_string())
}

/// The SQL that decides which lines someone may read. Uses ?1 me, ?2 my level, ?3 server,
/// ?4 the people below me there.
fn may_see(v: &View) -> &'static str {
    match v {
        View::Mine => "((l.by_id = ?1 OR l.subject_id = ?1) AND ?2 = ?2 AND ?3 IS ?3 AND ?4 = ?4)",
        View::Instance(2) => "(?1 = ?1 AND ?2 = ?2 AND ?3 IS ?3 AND ?4 = ?4)",
        View::Instance(_) => {
            "((l.by_id = ?1 OR l.subject_id = ?1 OR COALESCE(l.by_id, l.subject_id) IS NULL
               OR (l.ilevel < ?2 AND COALESCE((SELECT u.instance_role FROM users u WHERE u.id = COALESCE(l.by_id, l.subject_id)), 'user') = 'user'))
              AND ?3 IS ?3 AND ?4 = ?4)"
        }
        View::Guild(..) => {
            "(l.guild_id = ?3 AND (l.by_id = ?1 OR l.subject_id = ?1 OR COALESCE(l.by_id, l.subject_id) IS NULL OR ?2 = 9223372036854775807
               OR (l.level < ?2 AND COALESCE(l.by_id, l.subject_id) IN (SELECT value FROM json_each(?4)))))"
        }
    }
}

struct Scope {
    sql: &'static str,
    me: String,
    level: i64,
    gid: Option<String>,
    below: String,
}

async fn scope(state: &Shared, me: &str, v: &View) -> ApiResult<Scope> {
    let (level, gid, below) = match v {
        View::Mine => (0, None, "[]".into()),
        View::Instance(l) => (*l, None, "[]".into()),
        View::Guild(g, l) => (*l, Some(g.clone()), below_now(state, g, *l).await?),
    };
    Ok(Scope { sql: may_see(v), me: me.into(), level, gid, below })
}

async fn rows(state: &Shared, s: &Scope, q: &Q, limit: i64) -> ApiResult<Vec<Row>> {
    let since = match q.days.unwrap_or(30) {
        d if d > 0 => now_ms() - d.min(3650) * DAY,
        _ => 0,
    };
    let sql = format!(
        "SELECT {COLS} FROM staff_log l WHERE {} AND l.at >= ?5 AND (?6 IS NULL OR l.id < ?6)
           AND (?7 IS NULL OR l.by_id = ?7 OR l.subject_id = ?7) AND (?8 IS NULL OR l.kind = ?8)
           AND (?9 IS NULL OR (?9 = 'here' AND l.guild_id IS NULL) OR l.guild_id = ?9)
         ORDER BY l.id DESC LIMIT ?10",
        s.sql
    );
    let blank = |o: &Option<String>| o.clone().filter(|x| !x.is_empty());
    Ok(sqlx::query_as::<_, Row>(&sql)
        .bind(&s.me).bind(s.level).bind(&s.gid).bind(&s.below)
        .bind(since).bind(q.before).bind(blank(&q.who)).bind(blank(&q.kind)).bind(blank(&q.place)).bind(limit)
        .fetch_all(&state.db).await?)
}

/// Several deletions in a row of one person's messages, in one space, read as one line.
fn grouped(rows: Vec<Row>) -> Vec<Row> {
    let mut out: Vec<Row> = vec![];
    for r in rows {
        if let Some(last) = out.last_mut() {
            if r.act == "delete" && last.act == "delete" && last.by_id == r.by_id && last.target_id == r.target_id && last.space_id == r.space_id && last.text == r.text && last.at - r.at < 3_600_000 {
                last.n += r.n;
                last.id = r.id; // "older than this" carries on from the oldest of them
                continue;
            }
        }
        out.push(r);
    }
    out
}

/// Names and the private spaces this reader may know about, looked up once each.
struct Reader<'a> {
    state: &'a Shared,
    me: String,
    names: HashMap<String, Value>,
    spaces: HashMap<String, bool>,
}

impl<'a> Reader<'a> {
    fn new(state: &'a Shared, me: &str) -> Self {
        Reader { state, me: me.into(), names: HashMap::new(), spaces: HashMap::new() }
    }

    async fn who(&mut self, id: &str) -> Value {
        if let Some(v) = self.names.get(id) {
            return v.clone();
        }
        let v = crate::api::notifications::who(self.state, id).await;
        self.names.insert(id.into(), v.clone());
        v
    }

    async fn space(&mut self, r: &Row) -> String {
        let name = r.space_name.clone().unwrap_or_default();
        let Some(id) = &r.space_id else { return name };
        if r.by_id.as_deref() == Some(&self.me) {
            return name;
        }
        let ok = match self.spaces.get(id) {
            Some(b) => *b,
            None => {
                let b = match crate::models::load_channel(&self.state.db, id).await {
                    Ok(ch) => (ch.access != "private" && !r.space_private) || perms::sees_space(&self.state.db, &ch, &self.me).await,
                    // it's gone: whoever runs the server's spaces could see it
                    Err(_) if r.space_private => match &r.guild_id {
                        Some(g) => perms::guild_perms(&self.state.db, g, &self.me).await.unwrap_or(0) & perms::MANAGE_CHANNELS != 0,
                        None => false,
                    },
                    Err(_) => true,
                };
                self.spaces.insert(id.clone(), b);
                b
            }
        };
        if ok { name } else { "a private space".into() }
    }

    async fn text(&mut self, r: &Row) -> String {
        let target = match &r.target_id {
            Some(t) => {
                let v = self.who(t).await;
                v["display_name"].as_str().filter(|s| !s.is_empty()).unwrap_or("someone").to_string()
            }
            None => "someone".into(),
        };
        let space = self.space(r).await;
        let n = format!("{} message{}", r.n, if r.n == 1 { "" } else { "s" });
        fill(&r.text, &target, &space, &n)
    }

    async fn line(&mut self, r: &Row, duty: Option<&Value>) -> Value {
        let text = self.text(r).await;
        let by = match &r.by_id {
            Some(b) => self.who(b).await,
            None => Value::Null,
        };
        let to = match &r.subject_id {
            Some(b) => self.who(b).await,
            None => Value::Null,
        };
        json!({
            "id": r.id, "at": r.at, "by": by, "to": to, "standing": r.standing,
            "guild": r.guild_id.as_ref().map(|g| json!({ "id": g, "name": r.guild_name })),
            "kind": r.kind, "text": text, "note": r.note, "reason": r.reason,
            "tone": if duty.is_some() { "good" } else { r.tone.as_str() },
            "duty": duty,
        })
    }
}

/// Fill in {target}, {space} and {n}, each once, never looking inside what was put in.
fn fill(text: &str, target: &str, space: &str, n: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let hit = [("{target}", target), ("{space}", space), ("{n}", n)].into_iter().find(|(k, _)| tail.starts_with(k));
        match hit {
            Some((k, v)) => {
                out.push_str(v);
                rest = &tail[k.len()..];
            }
            None => {
                out.push('{');
                rest = &tail[1..];
            }
        }
    }
    out + rest
}

async fn page(state: &Shared, auth: &AuthUser, v: View, q: Q) -> ApiResult<Response> {
    if let Some(k) = q.kind.as_deref().filter(|k| !k.is_empty()) {
        if !KINDS.contains(&k) {
            return Err(AppError::bad("no such kind of line"));
        }
    }
    let s = scope(state, &auth.id, &v).await?;
    let mut rd = Reader::new(state, &auth.id);
    if q.format.as_deref() == Some("csv") {
        return csv(state, &mut rd, &s, &q, &v).await;
    }
    let mut got = rows(state, &s, &q, PAGE + 1).await?;
    let more = got.len() as i64 > PAGE;
    got.truncate(PAGE as usize);
    let got = grouped(got);
    let duties = crate::duties::done_by_lines(state, &got.iter().map(|r| r.id).collect::<Vec<_>>()).await;
    let mut lines = vec![];
    for r in &got {
        lines.push(rd.line(r, duties.get(&r.id)).await);
    }
    let mut out = json!({ "lines": lines, "more": more, "next": got.last().map(|r| r.id), "keep_days": keep_days(state).await });
    if q.before.is_none() {
        // what the filters offer
        let ids: Vec<String> = sqlx::query_scalar(&format!("SELECT DISTINCT COALESCE(l.by_id, l.subject_id) FROM staff_log l WHERE {} AND COALESCE(l.by_id, l.subject_id) IS NOT NULL", s.sql))
            .bind(&s.me).bind(s.level).bind(&s.gid).bind(&s.below).fetch_all(&state.db).await?;
        let mut people = vec![];
        for u in ids {
            people.push(rd.who(&u).await);
        }
        people.sort_by_key(|p| p["display_name"].as_str().unwrap_or_default().to_lowercase());
        out["people"] = json!(people);
        out["you"] = json!(match &v {
            View::Mine => String::new(),
            View::Instance(l) => level_name(*l).to_string(),
            View::Guild(g, _) => guild_standing(state, g, &auth.id).await.0,
        });
        if matches!(v, View::Instance(_)) {
            let places: Vec<(String, String)> = sqlx::query_as(&format!("SELECT l.guild_id, MAX(COALESCE(g.name, l.guild_name, '')) FROM staff_log l LEFT JOIN guilds g ON g.id = l.guild_id WHERE {} AND l.guild_id IS NOT NULL GROUP BY l.guild_id ORDER BY 2", s.sql))
                .bind(&s.me).bind(s.level).bind(&s.gid).bind(&s.below).fetch_all(&state.db).await?;
            out["places"] = json!(places.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>());
        }
    }
    Ok(Json(out).into_response())
}

fn cell(s: &str) -> String {
    // a name that starts like a formula must not run as one in a spreadsheet
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    format!("\"{}\"", s.replace('"', "\"\""))
}

async fn csv(state: &Shared, rd: &mut Reader<'_>, s: &Scope, q: &Q, v: &View) -> ApiResult<Response> {
    let mut out = String::from("\u{feff}When (UTC),Who,Role,What,Note,Reason,Server\r\n");
    for r in rows(state, s, q, 20_000).await? {
        let who = match r.by_id.as_ref() {
            Some(b) => rd.who(b).await["display_name"].as_str().unwrap_or_default().to_string(),
            None => "By itself".into(),
        };
        let when = chrono::DateTime::from_timestamp_millis(r.at).map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
        let text = rd.text(&r).await;
        let c: Vec<String> = [&when, &who, &r.standing, &text, &r.note, &r.reason, r.guild_name.as_ref().unwrap_or(&String::new())].into_iter().map(|x| cell(x)).collect();
        out += &(c.join(",") + "\r\n");
    }
    // taking a copy is something staff do, too
    let mut l = Line::by(&rd.me, "settings", "Saved the staff log as a file");
    if let View::Guild(g, _) = v {
        l = l.guild(g);
    }
    l.save(state).await;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"staff-log.csv\"")], out).into_response())
}

async fn mine(State(state): State<Shared>, auth: AuthUser, Query(mut q): Query<Q>) -> ApiResult<Response> {
    q.format = None;
    page(&state, &auth, View::Mine, q).await
}

async fn instance(State(state): State<Shared>, auth: AuthUser, Query(q): Query<Q>) -> ApiResult<Response> {
    let v = instance_view(&auth)?;
    page(&state, &auth, v, q).await
}

async fn guild(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Query(mut q): Query<Q>) -> ApiResult<Response> {
    q.place = None;
    let v = guild_view(&state, &auth, &gid).await?;
    page(&state, &auth, v, q).await
}

// ------------------------------------------------------------------ one person

async fn instance_person(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>) -> ApiResult<Json<Value>> {
    let v = instance_view(&auth)?;
    if uid != auth.id && !auth.is_master && instance_level(&state, &uid).await > 0 {
        return Err(AppError::forbidden());
    }
    person(&state, &auth, v, &uid).await
}

async fn guild_person(State(state): State<Shared>, auth: AuthUser, Path((gid, uid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    let v = guild_view(&state, &auth, &gid).await?;
    if let View::Guild(_, mine) = &v {
        if uid != auth.id && *mine != i64::MAX && guild_standing(&state, &gid, &uid).await.1 >= *mine {
            return Err(AppError::forbidden());
        }
    }
    person(&state, &auth, v, &uid).await
}

/// "2 for “spam links”, 1 without a reason"
fn reasons(rs: &[&Row]) -> String {
    let mut by: Vec<(String, usize)> = vec![];
    for r in rs {
        let k = r.reason.trim().to_string();
        match by.iter_mut().find(|(x, _)| x.eq_ignore_ascii_case(&k)) {
            Some(e) => e.1 += 1,
            None => by.push((k, 1)),
        }
    }
    by.sort_by(|a, b| a.0.is_empty().cmp(&b.0.is_empty()).then(b.1.cmp(&a.1)));
    by.iter().take(4).map(|(r, n)| if r.is_empty() { format!("{n} without a reason") } else { format!("{n} for “{r}”") }).collect::<Vec<_>>().join(", ")
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

async fn person(state: &Shared, auth: &AuthUser, v: View, uid: &str) -> ApiResult<Json<Value>> {
    let s = scope(state, &auth.id, &v).await?;
    let q = Q { who: Some(uid.into()), days: Some(30), ..Default::default() };
    let got: Vec<Row> = rows(state, &s, &q, 20_000).await?.into_iter().filter(|r| r.by_id.as_deref() == Some(uid)).collect();
    let mut rd = Reader::new(state, &auth.id);
    let mut sums = vec![];
    for (act, one, many) in [("kick", "person kicked", "people kicked"), ("ban", "person banned", "people banned")] {
        let rs: Vec<&Row> = got.iter().filter(|r| r.act == act).collect();
        if !rs.is_empty() {
            sums.push(json!({ "text": plural(rs.len() as i64, one, many), "note": reasons(&rs) }));
        }
    }
    let del: Vec<&Row> = got.iter().filter(|r| r.act == "delete").collect();
    if !del.is_empty() {
        let mut places: Vec<String> = vec![];
        for r in &del {
            let p = rd.space(r).await;
            if !p.is_empty() && !places.contains(&p) {
                places.push(p);
            }
        }
        let n: i64 = del.iter().map(|r| r.n).sum();
        let shown = places.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        let extra = places.len().saturating_sub(3);
        let note = if places.is_empty() { String::new() } else if extra > 0 { format!("In {shown} and {extra} more") } else { format!("In {shown}") };
        sums.push(json!({ "text": plural(n, "message deleted", "messages deleted"), "note": note }));
    }
    for (kind, one, many) in [
        ("people", "other change to people", "other changes to people"),
        ("messages", "other change to messages", "other changes to messages"),
        ("reports", "report handled", "reports handled"),
        ("roles", "change to roles", "changes to roles"),
        ("spaces", "change to spaces", "changes to spaces"),
        ("settings", "change to settings", "changes to settings"),
        ("accounts", "change to accounts", "changes to accounts"),
        ("backups", "thing done with backups", "things done with backups"),
    ] {
        let n = got.iter().filter(|r| r.kind == kind && !["kick", "ban", "delete"].contains(&r.act.as_str())).count() as i64;
        if n > 0 {
            sums.push(json!({ "text": plural(n, one, many), "note": "" }));
        }
    }
    let (standing, since, place) = match &v {
        View::Guild(g, _) => (
            guild_standing(state, g, uid).await.0,
            sqlx::query_scalar::<_, i64>("SELECT joined_at FROM members WHERE guild_id = ? AND user_id = ?").bind(g).bind(uid).fetch_optional(&state.db).await?,
            crate::api::notifications::guild_brief(state, g).await,
        ),
        _ => (
            level_name(instance_level(state, uid).await).to_string(),
            sqlx::query_scalar::<_, i64>("SELECT created_at FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await?,
            Value::Null,
        ),
    };
    let gid = match &v {
        View::Guild(g, _) => Some(g.as_str()),
        _ => None,
    };
    Ok(Json(json!({
        "user": rd.who(uid).await, "standing": standing, "since": since, "guild": place, "sums": sums,
        "duties": crate::duties::of_person(state, gid, uid).await?,
        "can_give": crate::duties::may_give(state, auth, gid, uid).await.is_ok(),
    })))
}

// ------------------------------------------------------------------ how long it's kept

pub async fn keep_days(state: &Shared) -> i64 {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'staff_log.days'").fetch_optional(&state.db).await.ok().flatten();
    v.and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_DAYS).clamp(MIN_DAYS, 3650)
}

#[derive(Deserialize)]
struct Keep {
    days: i64,
}

/// PUT /api/admin/staff-log/keep {days}: the Master Admin picks how long lines are kept.
async fn set_keep(State(state): State<Shared>, auth: AuthUser, Json(r): Json<Keep>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden_msg("Only the Master Admin picks how long the staff log is kept"));
    }
    if !(MIN_DAYS..=3650).contains(&r.days) {
        return Err(AppError::bad("The staff log is kept for at least 90 days, and at most 10 years"));
    }
    let was = keep_days(&state).await;
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('staff_log.days', ?)").bind(r.days.to_string()).execute(&state.db).await?;
    if was != r.days {
        Line::by(&auth.id, "settings", "Changed how long the staff log is kept").note(format!("{} days, was {was}", r.days)).save(&state).await;
    }
    Ok(Json(json!({ "days": r.days })))
}

/// Lines past their time go (the hourly tidy-up calls this).
pub async fn purge(state: &Shared) {
    let cutoff = now_ms() - keep_days(state).await * DAY;
    if let Err(e) = sqlx::query("DELETE FROM staff_log WHERE at < ?").bind(cutoff).execute(&state.db).await {
        tracing::warn!("staff log: tidy-up failed: {e}");
    }
}

// ------------------------------------------------------------------ settings, in words

/// What each instance setting is called. Ones not here read "Changed a setting", with its name.
const WORDS: &[(&str, &str)] = &[
    ("lan_ip", "the home-network address"),
    ("max_upload_mb", "the biggest upload (MB)"),
    ("guild_create", "who can make servers"),
    ("unfurl_links", "link previews"),
    ("bot_name", "the AI's name"),
    ("allow_server_recording", "recording on the server"),
    ("max_share", "the best screen-share quality"),
    ("max_camera", "the best camera quality"),
    ("mic_default_kbps", "the usual mic quality (kbps)"),
    ("mic_max_kbps", "the best mic quality (kbps)"),
    ("llamble_news_enabled", "Llamble news"),
    ("share_stats", "sharing daily stats"),
    ("llamble_news_url", "where Llamble news comes from"),
    ("require_https", "HTTPS only"),
    ("people_name", "what the people list is called"),
    ("invite_search", "who can be found when inviting"),
    ("member_invites", "invites from members"),
    ("watch_party", "Watch Party"),
    ("watch_library", "the movie library"),
    ("watch_device_stream", "streaming a video from a device"),
    ("jellyfin_url", "the Jellyfin address"),
    ("jellyfin_key", "the Jellyfin key"),
    ("jellyfin_libraries", "which Jellyfin libraries are shared"),
    ("games_enabled", "games"),
    ("game_managers", "who manages games"),
    ("games_admins_manage", "admins managing games"),
    ("games_managers_approve", "game managers approving seat packs"),
    ("game_waitlist_autojoin", "joining from the waiting line by itself"),
    ("games_max_rating", "the highest game rating"),
    ("games_hosting", "where matches are hosted"),
    ("games_relay_only", "always using the relay for matches"),
    ("games_updates", "how games are updated"),
    ("games_lobby_idle_minutes", "how long quiet lobbies stay open (minutes)"),
    ("play_signups_open", "sign-ups for Llamble Play"),
    ("games_lobby_reach", "who open lobbies can reach"),
    ("games_warm_minutes", "how long a game waits ready (minutes)"),
    ("games_hosting_exceptions", "which games may still run here"),
    ("hold_days", "how long deleted posts are kept (days)"),
    ("hold_deleted", "keeping deleted posts for a while"),
    ("walkie_keep_hours", "how long Walkie recordings are kept (hours)"),
];

/// The switches on the Features page (features.rs).
const FEATURES: [(&str, &str); 11] = [
    ("dms", "direct messages"),
    ("dms_parents", "messages between kids and their parents while direct messages are off"),
    ("parties", "parties"),
    ("calls", "calls"),
    ("walkie", "Walkie"),
    ("voice_rooms", "Voice & Video spaces"),
    ("shows", "shows"),
    ("lobby_voice", "voice in game lobbies"),
    ("apps", "apps"),
    ("cameras", "cameras"),
    ("screens", "screen sharing"),
];

/// Compare two copies of some settings and log each one that changed. Passwords and keys say
/// only that they changed.
pub async fn settings_changed(state: &Shared, by: &str, before: &Value, after: &Value) {
    let (Some(a), Some(b)) = (before.as_object(), after.as_object()) else { return };
    for (k, new) in b {
        let old = a.get(k).unwrap_or(&Value::Null);
        if old == new {
            continue;
        }
        if let ("features", Some(m)) = (k.as_str(), new.as_object()) {
            // the Features page: a line for each switch
            for (f, on) in m.iter().filter(|(f, on)| old[f.as_str()] != **on) {
                let name = FEATURES.iter().find(|(x, _)| x == f).map(|(_, w)| w.to_string()).unwrap_or_else(|| f.replace('_', " "));
                Line::by(by, "settings", turned(on.as_bool().unwrap_or(true), &name)).save(state).await;
            }
            continue;
        }
        let name = WORDS.iter().find(|(x, _)| x == k).map(|(_, w)| w.to_string()).unwrap_or_else(|| format!("a setting: {}", k.replace('_', " ")));
        let secret = ["key", "password", "token", "secret"].iter().any(|x| k.contains(x));
        let line = match new {
            Value::Bool(on) => Line::by(by, "settings", turned(*on, &name)),
            _ => {
                let show = |v: &Value| match v {
                    Value::String(s) if !s.is_empty() => Some(tidy(s, 80)),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                };
                let l = Line::by(by, "settings", format!("Changed {name}"));
                match (show(new), show(old)) {
                    _ if secret => l,
                    (Some(n), Some(o)) => l.note(format!("{n}, was {o}")),
                    (Some(n), None) => l.note(n),
                    _ => l,
                }
            }
        };
        line.save(state).await;
    }
}

// ------------------------------------------------------------------ settings pages, watched

/// The settings pages whose saves become a line here, by address: what's in {} of a path is
/// `ids`. (Things that need a before and after, or a target's name, add their own lines.)
fn watched(m: &axum::http::Method, ids: &[&str], body: &Value) -> Option<(&'static str, String)> {
    use axum::http::Method;
    let on = |k: &str, what: &str| match body[k].as_bool() {
        Some(b) => turned(b, what),
        None => format!("Changed {what}"),
    };
    let set = |s: &str| Some(("settings", s.to_string()));
    let (get, post, put, del) = (*m == Method::GET, *m == Method::POST, *m == Method::PUT, *m == Method::DELETE);
    if get {
        return None;
    }
    match ids {
        ["admin", "remote"] => set("Changed remote access"),
        ["admin", "remote", "other"] => set("Changed the other addresses this instance serves"),
        ["admin", "smtp"] => set("Changed the email settings"),
        ["admin", "ai"] if del => set("Turned off the server's AI model"),
        ["admin", "ai"] => Some(("settings", format!("Picked the AI model {}", tidy(body["repo"].as_str().unwrap_or("").rsplit('/').next().unwrap_or(""), 80)))),
        ["admin", "ai", "models"] => set("Deleted an AI model's files"),
        ["admin", "gpu"] => Some(("settings", format!("Changed who can lend a graphics card: {}", match body["policy"].as_str() { Some("off") => "nobody", Some("admins") => "admins", _ => "members" }))),
        ["admin", "images"] => Some(("settings", on("enabled", "AI pictures"))),
        ["admin", "voice-ai"] => Some(("settings", on("enabled", "Hey Llamble in calls"))),
        ["admin", "voices"] => Some(("settings", on("enabled", "game voices"))),
        ["admin", "voices", "saved", ..] => set("Cleared saved voice lines"),
        ["admin", "bot-tools"] => set("Changed what the AI can look up"),
        ["admin", "demo"] => Some(("settings", on("enabled", "the demo account"))),
        ["admin", "demo", "reset"] => set("Reset the demo account"),
        ["admin", "restrict", "sets"] | ["admin", "restrict", "sets", _] => set(if del { "Deleted a set of limits" } else { "Saved a set of limits" }),
        ["admin", "restrict", "invites"] => Some(("accounts", "Made an invite for restricted members".into())),
        ["admin", "restrict", "groups", _] => Some(("accounts", on("only_here", "“Only here” for a group of restricted members"))),
        ["admin", "users", _, "restrict"] => Some(("accounts", if del { "Made {target} a full member" } else { "Set limits for {target}" }.into())),
        ["admin", "users", _, "pause"] => Some(("accounts", if body["paused"] == true { "Paused {target}'s account" } else { "Opened {target}'s account again" }.into())),
        ["admin", "users", _, "kid"] => Some(("accounts", if body["is_kid"] == true { "Made {target}'s account a kid account" } else { "Made {target}'s account a regular one" }.into())),
        ["admin", "users", _, "news-writer"] => Some(("accounts", if body["on"] == true { "Let {target} write instance news" } else { "Stopped {target} writing instance news" }.into())),
        ["play", "bans", _] => Some(("people", if del { "Lifted the ban on {target}" } else { "Banned {target}" }.into())),
        ["games", "packages"] if post => set("Added a game from a file"),
        ["games", "packages", _] if del => set("Removed the game {name}"),
        ["games", "store", "install"] => Some(("settings", format!("Added {} from the store", tidy(body["slug"].as_str().unwrap_or("something"), 80)))),
        ["games", "admin", "unlink"] => set("Unlinked this instance from the Llamble account"),
        ["games", "admin", "space", "free"] => set("Freed up space used by games"),
        ["games", "updates", _, "apply"] => set("Updated the game {name}"),
        ["games", "updates", _, "rating-ok"] => set("OK'd the new rating of {name}"),
        ["games", "servers", _] => Some(("settings", on("on", "the game server for {name}"))),
        ["games", "servers", _, "rates"] => set("Changed how fast {name} runs"),
        ["games", "hosting", "guild", _] if put => set("Changed where this server's matches are hosted"),
        ["apps", "admin"] => set("Changed the app settings"),
        ["apps", "running", "stop"] => set("Stopped something that was running"),
        ["apps", _] if del => set("Removed the app {name}"),
        ["apps", _, "restore"] => set("Brought back the app {name}"),
        ["apps", _, "forget"] => set("Deleted everything kept by a removed app"),
        ["apps", _, "restart"] => set("Restarted the app {name}"),
        ["apps", _, "storage", "keep"] => set("Changed how long {name} keeps things"),
        ["apps", _, "storage", "purge"] | ["apps", _, "storage", "erase-now"] => set("Deleted things {name} was keeping"),
        ["space-types", _] if del => set("Removed the space type {name}"),
        ["space-types", _, "servers", _] => Some(("spaces", if del { "Took the space type {name} off this server" } else { "Asked for the space type {name}" }.into())),
        ["space-types", _, "servers", _, "decide"] => Some(("spaces", if body["approve"] == true { "Let this server use the space type {name}" } else { "Said no to the space type {name}" }.into())),
        ["guilds", _, "bot"] => Some(("settings", on("enabled", "the AI in this server"))),
        ["guilds", _, "voice-listen"] => Some(("settings", on("enabled", "Hey Llamble in this server's calls"))),
        ["guilds", _, "game-voices"] => Some(("settings", on("game_voices", "game voices in this server"))),
        ["watch", "library"] => set("Added a movie to the library"),
        ["watch", "library", _] => set(if del { "Removed a movie from the library" } else { "Changed a movie in the library" }),
        _ => None,
    }
}

/// Once one of those saves has worked, add its line.
pub async fn watch(State(state): State<Shared>, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let path = req.uri().path().trim_end_matches('/').to_string();
    let Some(rest) = path.strip_prefix("/api/") else { return next.run(req).await };
    let ids: Vec<&str> = rest.split('/').collect();
    let method = req.method().clone();
    if watched(&method, &ids, &Value::Null).is_none() {
        return next.run(req).await;
    }
    let (parts, mut body) = req.into_parts();
    let token = crate::state::token_from_parts(&parts);
    // settings are small; a game's package is not, and nothing in it is needed here
    let small = parts.headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok()).map(|n| n <= 256 * 1024).unwrap_or(false);
    let mut sent = Value::Null;
    if small {
        match axum::body::to_bytes(body, 256 * 1024).await {
            Ok(b) => {
                sent = serde_json::from_slice(&b).unwrap_or(Value::Null);
                body = axum::body::Body::from(b);
            }
            Err(_) => return AppError::bad("the request didn't arrive in one piece").into_response(),
        }
    }
    // who it is and what the thing is called, before it's done (it may be gone after)
    let who = match token {
        Some(t) => crate::state::auth_token(&state, &t).await.ok(),
        None => None,
    };
    let name = match ids.as_slice() {
        ["games", "packages" | "updates" | "servers", id, ..] | ["space-types", id, ..] => crate::games::active(&state, id).await.map(|(_, m)| m),
        ["apps", id, ..] => crate::apps::active(&state, id).await.map(|(_, m)| m),
        _ => None,
    }
    .and_then(|m| m["name"].as_str().map(str::to_string));
    let res = next.run(axum::extract::Request::from_parts(parts, body)).await;
    if !res.status().is_success() {
        return res;
    }
    if let (Some(a), Some((kind, text))) = (who, watched(&method, &ids, &sent)) {
        // someone adding a free game for themselves and others isn't staff at work
        if ids[..] == ["games", "store", "install"] && !a.is_admin && !crate::games::manager(&state, &a) {
            return res;
        }
        let fallback = ids.get(if ids[0] == "games" { 2 } else { 1 }).copied().unwrap_or_default();
        let mut l = Line::by(&a.id, kind, text.replace("{name}", name.as_deref().unwrap_or(fallback)));
        match ids.as_slice() {
            ["admin", "users", uid, ..] => l = l.target(uid),
            ["play", "bans", uid] => l = l.target(uid).act(if method == axum::http::Method::DELETE { "" } else { "ban" }).reason(sent["reason"].as_str()),
            ["guilds", gid, ..] | ["games", "hosting", "guild", gid] | ["space-types", _, "servers", gid, ..] => l = l.guild(gid),
            _ => {}
        }
        l.save(&state).await;
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_once() {
        assert_eq!(fill("Deleted {n} by {target} in {space}", "{space}", "Lounge", "6 messages"), "Deleted 6 messages by {space} in Lounge");
        assert_eq!(fill("Made the role “{odd”", "x", "y", "z"), "Made the role “{odd”");
    }

    #[test]
    fn no_formulas() {
        assert_eq!(cell("=1+1"), "\"'=1+1\"");
        assert_eq!(cell("say \"hi\""), "\"say \"\"hi\"\"\"");
    }
}
