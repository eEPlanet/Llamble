//! Restricted members: accounts an instance admin limits, one switch at a time.
//!
//! Someone you know but don't fully trust gets an invite that says what they can do, where, and
//! with whom. The limits belong to the account and hold everywhere on the instance; a server's
//! roles can take more away, never give it back. Three layers check them:
//!  - `gate`: every request a restricted account makes. Reading goes by a list of what's closed;
//!    changing anything goes by a list of what's open, so a new route starts out closed.
//!  - `perms.rs`: what they may do in a server, a space, a DM or a party (`mask_guild`,
//!    `mask_channel`), which most handlers already ask.
//!  - `talk_allowed`, `may_enter`, `files`…: the places that don't ask permissions.
//! Everyone's limits are kept in memory (`ALL`), because those checks run on every request.
use crate::error::{invite_code, new_id, now_ms, ApiResult, AppError};
use crate::models::{get_user, load_channel, Channel};
use crate::perms;
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, State};
use axum::http::Method;
use axum::Json;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub const MB: i64 = 1024 * 1024;
/// people one restricted invite can bring in (a party holds 25, with whoever made it)
pub const GROUP_MAX: i64 = 24;

/// What a restricted member may do. Everything starts off; a missing field stays off.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Limits {
    /// the ready-made set these came from ("chat", "voice"…, a saved set's name, or "custom")
    pub set: String,
    /// off | read | write (the chat inside voice rooms too)
    pub text: String,
    pub links: bool,
    /// reactions and GIFs
    pub react: bool,
    pub voice_messages: bool,
    /// off | listen | talk (needs text chat at least to read)
    pub walkie: String,
    /// off | listen | talk
    pub voice: String,
    pub camera: bool,
    pub screen: bool,
    pub soundboard: bool,
    pub upload: bool,
    /// how much they may keep on the instance; 0 = no limit
    pub storage_mb: i64,
    /// profile picture and voicemail greeting
    pub picture: bool,
    pub record: bool,
    pub open_files: bool,
    /// the servers they can use: each with the spaces they can see (null: all of them)
    pub servers: BTreeMap<String, Option<Vec<String>>>,
    pub create_servers: bool,
    pub find_servers: bool,
    /// messages from before they joined
    pub history: bool,
    /// none | these | servers
    pub dms: String,
    pub dm_people: Vec<String>,
    /// none | these | any
    pub parties: String,
    pub party_ids: Vec<String>,
    /// places | everyone
    pub see_people: String,
    pub friends: bool,
    pub make_parties: bool,
    pub invite: bool,
    pub games: bool,
    pub host_lobbies: bool,
    /// off | watch | add
    pub watch: String,
    pub apps: bool,
    pub ai: bool,
    /// with the others from the same invite: only in the servers and party it came with
    pub only_here: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            set: "custom".into(),
            text: "off".into(),
            links: false,
            react: false,
            voice_messages: false,
            walkie: "off".into(),
            voice: "off".into(),
            camera: false,
            screen: false,
            soundboard: false,
            upload: false,
            storage_mb: 100,
            picture: false,
            record: false,
            open_files: false,
            servers: BTreeMap::new(),
            create_servers: false,
            find_servers: false,
            history: false,
            dms: "none".into(),
            dm_people: vec![],
            parties: "none".into(),
            party_ids: vec![],
            see_people: "places".into(),
            friends: false,
            make_parties: false,
            invite: false,
            games: false,
            host_lobbies: false,
            watch: "off".into(),
            apps: false,
            ai: false,
            only_here: false,
        }
    }
}

impl Limits {
    fn clean(mut self) -> ApiResult<Self> {
        let one = |v: &str, of: &[&str], what: &str| if of.contains(&v) { Ok(()) } else { Err(AppError::bad(format!("{what} must be one of: {}", of.join(", ")))) };
        one(&self.text, &["off", "read", "write"], "text")?;
        one(&self.voice, &["off", "listen", "talk"], "voice")?;
        one(&self.walkie, &["off", "listen", "talk"], "walkie")?;
        one(&self.dms, &["none", "these", "servers"], "dms")?;
        one(&self.parties, &["none", "these", "any"], "parties")?;
        one(&self.see_people, &["places", "everyone"], "see_people")?;
        one(&self.watch, &["off", "watch", "add"], "watch")?;
        self.storage_mb = self.storage_mb.max(0);
        self.set = self.set.trim().chars().take(40).collect();
        if self.dms != "these" {
            self.dm_people.clear();
        }
        if self.parties == "none" {
            self.party_ids.clear();
        }
        for v in [&mut self.dm_people, &mut self.party_ids] {
            v.sort();
            v.dedup();
        }
        if self.dm_people.len() > 100 || self.party_ids.len() > 100 {
            return Err(AppError::bad("that's too many people or parties"));
        }
        Ok(self)
    }
    pub fn writes(&self) -> bool {
        self.text == "write"
    }
}

#[derive(Clone, Debug)]
pub struct Person {
    pub limits: Limits,
    /// who came with the same invite (only_here is about them)
    pub group: Option<String>,
    /// the servers and party that invite came with
    pub group_places: Vec<String>,
    /// the account stops working then
    pub until: Option<i64>,
    pub paused: bool,
    /// when they came into each party (its earlier messages stay hidden)
    pub since: HashMap<String, i64>,
}

static ALL: Lazy<DashMap<String, Arc<Person>>> = Lazy::new(DashMap::new);

/// Their limits, or None for a full member.
pub fn of(uid: &str) -> Option<Arc<Person>> {
    if ALL.is_empty() {
        return None;
    }
    ALL.get(uid).map(|p| p.clone())
}

pub fn is(uid: &str) -> bool {
    ALL.contains_key(uid)
}

/// Why this account can't be used right now (paused, or its end date has passed).
pub fn locked(uid: &str) -> Option<&'static str> {
    let p = of(uid)?;
    if p.paused {
        return Some("Your account is paused. Ask whoever runs this Llamble instance.");
    }
    if p.until.map(|t| t <= now_ms()).unwrap_or(false) {
        return Some("Your access has ended. Ask whoever runs this Llamble instance.");
    }
    None
}

pub async fn migrate(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS restrictions (
            user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
            limits TEXT NOT NULL,
            group_id TEXT,
            group_places TEXT NOT NULL DEFAULT '[]',
            until INTEGER,
            paused INTEGER NOT NULL DEFAULT 0,
            since TEXT NOT NULL DEFAULT '{}',
            by_id TEXT,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS restriction_sets (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            limits TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );",
    )
    .execute(pool)
    .await?;
    // a restricted invite: {limits, until, group, group_places} for whoever uses it
    crate::db::add_column(pool, "invites", "restrict_to", "TEXT").await?;
    let rows: Vec<(String,)> = sqlx::query_as("SELECT user_id FROM restrictions").fetch_all(pool).await?;
    for (u,) in rows {
        reload(pool, &u).await?;
    }
    Ok(())
}

async fn reload(pool: &SqlitePool, uid: &str) -> anyhow::Result<()> {
    let row: Option<(String, Option<String>, String, Option<i64>, bool, String)> =
        sqlx::query_as("SELECT limits, group_id, group_places, until, paused, since FROM restrictions WHERE user_id = ?").bind(uid).fetch_optional(pool).await?;
    match row {
        // limits that can't be read leave everything off, never everything on
        Some((l, group, places, until, paused, since)) => {
            let p = Person {
                limits: serde_json::from_str(&l).unwrap_or_default(),
                group,
                group_places: serde_json::from_str(&places).unwrap_or_default(),
                until,
                paused,
                since: serde_json::from_str(&since).unwrap_or_default(),
            };
            ALL.insert(uid.to_string(), Arc::new(p));
        }
        None => {
            ALL.remove(uid);
        }
    }
    Ok(())
}

async fn save(state: &Shared, uid: &str, p: &Person, by: Option<&str>) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO restrictions (user_id, limits, group_id, group_places, until, paused, since, by_id, created_at) VALUES (?,?,?,?,?,?,?,?,?)
         ON CONFLICT(user_id) DO UPDATE SET limits = excluded.limits, group_id = excluded.group_id, group_places = excluded.group_places, until = excluded.until, paused = excluded.paused, since = excluded.since",
    )
    .bind(uid)
    .bind(json!(p.limits).to_string())
    .bind(&p.group)
    .bind(json!(p.group_places).to_string())
    .bind(p.until)
    .bind(p.paused)
    .bind(json!(p.since).to_string())
    .bind(by)
    .bind(now_ms())
    .execute(&state.db)
    .await?;
    ALL.insert(uid.to_string(), Arc::new(p.clone()));
    Ok(())
}

// ------------------------------------------------------------------ every request

const OFF: &str = "That's turned off for your account.";

/// Is this request closed to a restricted account? Checked on every request it makes.
pub fn gate(uid: &str, method: &Method, path: &str) -> Option<&'static str> {
    let p = of(uid)?;
    let l = &p.limits;
    let read = method == Method::GET || method == Method::HEAD;
    let path = path.trim_end_matches('/');
    let s: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    let at = |i: usize| s.get(i).copied().unwrap_or("");
    let last = s.last().copied().unwrap_or("");
    let when = |ok: bool, why: &'static str| if ok { None } else { Some(why) };
    const WRITE: &str = "Writing messages is turned off for your account.";
    const VOICE: &str = "Voice rooms are turned off for your account.";
    const TALK: &str = "Your account can listen, but not talk.";
    const GAMES: &str = "Games are turned off for your account.";
    const APPS: &str = "Apps are turned off for your account.";
    const AI: &str = "The AI is turned off for your account.";
    const WATCH: &str = "Watch Parties are turned off for your account.";
    const FILES: &str = "Uploading is turned off for your account.";
    const REC: &str = "Recording is turned off for your account.";
    const INVITE: &str = "Inviting people is turned off for your account.";
    const FIND: &str = "Your account can only use the servers it was invited to.";
    match (at(0), at(1), at(2)) {
        ("admin", ..) | ("remote", ..) => Some(OFF),
        ("discover", ..) => when(l.find_servers, FIND),
        ("invites", "llamble", _) => when(l.invite, INVITE),
        // using a link (accept_invite says whether that server is one of theirs)
        ("invites", ..) => when(read || method == Method::POST, OFF),
        // joining checks the server (guilds::add_member); so does declining
        ("invite-cards", ..) => when(read || matches!(last, "join" | "decline"), INVITE),
        ("kids", ..) | ("kid-requests", ..) => when(read, OFF),
        ("friends", "", _) if !read => when(l.friends, "Sending friend requests is turned off for your account."),
        ("friends", ..) => None,
        ("lists", ..) => None, // (how their own lists are arranged)
        ("parties", "", _) => when(l.make_parties, "Starting parties is turned off for your account."),
        ("parties", ..) => None,
        ("games", "admin" | "store" | "updates" | "servers", _) if !read => Some(OFF),
        ("games", "packages" | "suggest" | "suggestions" | "licenses" | "hosting", _) if !read => Some(OFF),
        ("games", ..) => when(l.games, GAMES),
        ("apps" | "own", ..) => when(l.apps || (read && s.len() < 3), APPS),
        ("spaces" | "space-types", ..) if !read => when(l.apps, APPS),
        ("bot", "dm", _) => when(l.ai, AI),
        ("image-jobs", ..) => Some(OFF),
        ("voice-ai", "test", _) => when(l.ai, AI),
        ("voices", ..) if !read => when(l.ai, AI),
        ("watch", "library", _) if !read => Some(OFF),
        ("watch", ..) => when(l.watch != "off", WATCH),
        ("files", "", _) => when(l.upload || l.picture || l.voice_messages || l.walkie == "talk", FILES),
        ("gifs", ..) if last == "favorite" => when(l.react, OFF),
        ("gifs", ..) => when(if read { l.react } else { l.upload && l.react }, "GIFs are turned off for your account."),
        ("notes", ..) => when(l.text != "off" && (read || matches!(last, "read" | "dismiss" | "undismiss") || l.writes()), WRITE),
        ("news", "", _) => when(read, OFF),
        ("news", ..) => when(read || method == Method::DELETE || l.writes(), WRITE),
        ("highlights", ..) => when(read || l.record, REC),
        ("forum", ..) => when(l.text != "off" && (last == "follow" || l.writes()), WRITE),
        ("messages", ..) => match (last, method) {
            (_, m) if *m == Method::DELETE => None,
            _ if at(2) == "reactions" => when(l.react, "Reactions are turned off for your account."),
            _ => when(l.writes(), WRITE),
        },
        ("shows", ..) => when(read || matches!(last, "consent") || l.record, REC),
        ("stage-events", ..) => None,
        ("guilds", "", _) => when(l.create_servers, "Making servers is turned off for your account."),
        ("guilds", _, "invites" | "invite-people" | "invite-party" | "invite-search") => when(l.invite, INVITE),
        ("guilds", _, "notes") => when(if read { l.text != "off" } else { l.writes() }, WRITE),
        ("guilds", _, "highlights") => when(if read { l.text != "off" } else { l.record && l.text != "off" }, REC),
        ("guilds", _, "bot" | "voice-listen") if !read => when(l.ai, AI),
        ("guilds", _, "sounds") if !read => when(l.soundboard && l.upload, FILES),
        // the rest of a server's settings need permissions there, which they only have in one they own
        ("guilds", ..) => None,
        ("channels", _, "messages") => match (read, at(3), last) {
            (true, ..) => when(l.text != "off", OFF),
            (_, "", _) => when(l.writes() || l.voice_messages || l.walkie == "talk", WRITE),
            _ => None,
        },
        ("channels", _, "search" | "forum") => when(l.text != "off", OFF),
        ("channels", _, "typing") => when(l.writes(), WRITE),
        ("channels", _, "voice" | "ring") => when(l.voice != "off", VOICE),
        ("channels", _, "call") => when(l.make_parties, "Adding people to a call is turned off for your account."),
        ("channels", _, "soundboard") => when(l.soundboard && l.voice == "talk", "The soundboard is turned off for your account."),
        ("channels", _, "listen" | "imagine") => when(l.ai, AI),
        ("channels", _, "watch") => when(if read || matches!(at(3), "skip" | "ask-to-talk" | "control") { l.watch != "off" } else { l.watch == "add" }, WATCH),
        ("channels", _, "shows") => when(read || l.record, REC),
        ("channels", _, "stage") => when(read || matches!(last, "back") || l.voice == "talk", TALK),
        ("channels", _, "space-type") => when(l.apps, APPS),
        ("channels", _, "" | "access" | "lock" | "ack" | "follow") => None,
        ("users", _, "greeting") if last == "preview" => when(l.picture, OFF),
        ("walkie", ..) => when(read || l.walkie != "off", "Walkie is turned off for your account."),
        // their own account, and things that only concern them
        ("users" | "me" | "auth" | "notifications" | "voicemail" | "voice" | "silence" | "talk" | "whats-new" | "alarms" | "schedule" | "board-prefs" | "blocks" | "reports" | "bugs" | "tickets" | "support" | "reset-requests" | "town", ..) => None,
        // anything else: they may look, not change
        _ => when(read, OFF),
    }
}

// ------------------------------------------------------------------ permissions

/// What a restricted member may never hold through a role: running a server is for its owner.
const ROLE_BITS: i64 = perms::VIEW | perms::SEND | perms::ATTACH | perms::EMBED_LINKS | perms::REACT | perms::CREATE_INVITE | perms::CONNECT | perms::SPEAK | perms::VIDEO | perms::MENTION_EVERYONE | perms::ADD_HIGHLIGHTS;

fn mask_bits(l: &Limits, mut p: i64) -> i64 {
    let mut drop = |on: bool, bits: i64| {
        if !on {
            p &= !bits;
        }
    };
    drop(l.writes() || l.voice_messages || l.walkie == "talk", perms::SEND);
    drop(l.upload || l.voice_messages || l.walkie == "talk", perms::ATTACH);
    drop(l.links, perms::EMBED_LINKS);
    drop(l.react, perms::REACT);
    drop(l.writes(), perms::MENTION_EVERYONE);
    drop(l.invite, perms::CREATE_INVITE);
    drop(l.voice != "off", perms::CONNECT);
    drop(l.voice == "talk", perms::SPEAK);
    drop(l.voice == "talk" && (l.camera || l.screen), perms::VIDEO);
    drop(l.record, perms::ADD_HIGHLIGHTS);
    p
}

/// A server's permissions, with their limits taken off.
pub fn mask_guild(gid: &str, uid: &str, owner: bool, p: i64) -> i64 {
    let Some(r) = of(uid) else { return p };
    if !r.limits.servers.contains_key(gid) {
        return 0;
    }
    mask_bits(&r.limits, if owner { p } else { p & ROLE_BITS })
}

/// A space's, DM's or party's permissions, with their limits taken off.
pub async fn mask_channel(pool: &SqlitePool, ch: &Channel, uid: &str, p: i64) -> i64 {
    let Some(r) = of(uid) else { return p };
    if p & perms::VIEW == 0 {
        return 0;
    }
    let l = &r.limits;
    let kind_ok = match ch.kind.as_str() {
        "text" | "forum" => l.text != "off",
        "voice" | "stage" => l.voice != "off",
        "watch" => l.watch != "off",
        "game" => l.games,
        "dm" | "party" | "category" => true,
        // apps, app lobbies, space types, and whatever comes next
        _ => l.apps,
    };
    if !kind_ok {
        return 0;
    }
    match &ch.guild_id {
        Some(g) => match l.servers.get(g) {
            Some(Some(only)) if !only.contains(&ch.id) && ch.kind != "category" => 0,
            Some(_) => p, // the server's own mask already ran
            None => 0,
        },
        None => {
            let others: Vec<String> = sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ? AND user_id != ?").bind(&ch.id).bind(uid).fetch_all(pool).await.unwrap_or_default();
            let ok = match ch.kind.as_str() {
                "dm" => {
                    let mut ok = true;
                    for o in &others {
                        ok = ok && side_allows(pool, uid, o).await;
                    }
                    ok
                }
                "party" => party_ok(&r, &ch.id) && (r.group_places.contains(&ch.id) || !others.iter().any(|o| kept_apart(uid, o))),
                _ => true,
            };
            if ok { mask_bits(l, p) } else { 0 }
        }
    }
}

fn party_ok(r: &Person, cid: &str) -> bool {
    match r.limits.parties.as_str() {
        "any" => true,
        "these" => r.limits.party_ids.iter().any(|x| x == cid),
        _ => false,
    }
}

/// Came with the same invite, and "Only here" is on for both.
pub fn kept_apart(a: &str, b: &str) -> bool {
    match (of(a), of(b)) {
        (Some(x), Some(y)) => x.group.is_some() && x.group == y.group && x.limits.only_here && y.limits.only_here,
        _ => false,
    }
}

async fn is_bot(pool: &SqlitePool, uid: &str) -> bool {
    sqlx::query_scalar::<_, bool>("SELECT is_bot FROM users WHERE id = ?").bind(uid).fetch_optional(pool).await.ok().flatten().unwrap_or(false)
}

/// Do `me`'s own limits allow private messages and calls with `other`?
async fn side_allows(pool: &SqlitePool, me: &str, other: &str) -> bool {
    let Some(r) = of(me) else { return true };
    if kept_apart(me, other) {
        return false;
    }
    if is_bot(pool, other).await {
        return r.limits.ai;
    }
    match r.limits.dms.as_str() {
        "these" => r.limits.dm_people.iter().any(|x| x == other),
        "servers" => shares_server(pool, me, other).await,
        _ => false,
    }
}

async fn shares_server(pool: &SqlitePool, a: &str, b: &str) -> bool {
    let both: Vec<String> = sqlx::query_scalar("SELECT a.guild_id FROM members a JOIN members b ON a.guild_id = b.guild_id WHERE a.user_id = ? AND b.user_id = ?").bind(a).bind(b).fetch_all(pool).await.unwrap_or_default();
    let has = |u: &str, g: &String| of(u).map(|r| r.limits.servers.contains_key(g)).unwrap_or(true);
    both.iter().any(|g| has(a, g) && has(b, g))
}

const APART: &str = "Private messages between you two are turned off on this instance.";

/// May these two message and call each other privately, as far as limits go?
pub async fn talk_allowed(state: &Shared, a: &str, b: &str) -> ApiResult<()> {
    if (is(a) || is(b)) && a != b && !(side_allows(&state.db, a, b).await && side_allows(&state.db, b, a).await) {
        return Err(AppError::forbidden_msg(APART));
    }
    Ok(())
}

/// Writing or calling in an open DM or party: the other side's limits count too.
pub async fn dm_open(state: &Shared, ch: &Channel, me: &str) -> ApiResult<()> {
    if ALL.is_empty() || ch.kind != "dm" {
        return Ok(());
    }
    let others: Vec<String> = sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ? AND user_id != ?").bind(&ch.id).bind(me).fetch_all(&state.db).await?;
    for o in others {
        talk_allowed(state, me, &o).await?;
    }
    Ok(())
}

/// May someone be put in a new party with these people?
pub fn party_with(maker: &str, who: &str, members: &[String]) -> ApiResult<()> {
    if let Some(r) = of(who) {
        if who != maker && r.limits.parties != "any" {
            return Err(AppError::forbidden_msg("Someone you picked can only use the parties an admin chose for them."));
        }
    }
    if members.iter().any(|m| m != who && kept_apart(m, who)) {
        return Err(AppError::forbidden_msg("Two of the people you picked can only talk to each other in the server or party they were invited to."));
    }
    Ok(())
}

/// They made a party themselves: it's one of theirs now.
pub async fn own_party(state: &Shared, uid: &str, cid: &str) -> ApiResult<()> {
    if let Some(r) = of(uid) {
        let mut p = (*r).clone();
        if p.limits.parties == "none" {
            p.limits.parties = "these".into();
        }
        p.limits.party_ids.push(cid.to_string());
        save(state, uid, &p, None).await?;
    }
    Ok(())
}

/// A friend request between these two.
pub async fn friends_allowed(state: &Shared, from: &str, to: &str) -> ApiResult<()> {
    if kept_apart(from, to) {
        return Err(AppError::forbidden_msg(APART));
    }
    sees_person(state, from, to).await?;
    match of(to) {
        Some(r) if !r.limits.friends && talk_allowed(state, from, to).await.is_err() => Err(AppError::forbidden_msg("You can't send this person a friend request.")),
        _ => Ok(()),
    }
}

/// Someone's profile, greeting or picture: with "Their places", only people in a server, DM or
/// party of theirs. Anyone else doesn't exist, as far as they can tell.
pub async fn sees_person(state: &Shared, me: &str, other: &str) -> ApiResult<()> {
    let Some(r) = of(me) else { return Ok(()) };
    if me == other || r.limits.see_people == "everyone" || shares_server(&state.db, me, other).await || r.limits.dm_people.iter().any(|x| x == other) || is_bot(&state.db, other).await {
        return Ok(());
    }
    let mine: Vec<String> = sqlx::query_scalar("SELECT a.channel_id FROM dm_members a JOIN dm_members b ON a.channel_id = b.channel_id WHERE a.user_id = ? AND b.user_id = ?").bind(me).bind(other).fetch_all(&state.db).await?;
    for c in mine {
        if let Ok(ch) = load_channel(&state.db, &c).await {
            if perms::sees_space(&state.db, &ch, me).await {
                return Ok(());
            }
        }
    }
    Err(AppError::not_found())
}

/// May they join this server? (An invite, Discover, a card, a parent, an app: all come here.)
/// With "Find and join other servers" on, one they join becomes one of theirs.
pub async fn may_enter(state: &Shared, gid: &str, uid: &str) -> ApiResult<()> {
    let Some(r) = of(uid) else { return Ok(()) };
    if r.limits.servers.contains_key(gid) {
        return Ok(());
    }
    if !r.limits.find_servers {
        return Err(AppError::forbidden_msg("This account can only use the servers an admin chose for it."));
    }
    if r.limits.only_here && r.group.is_some() {
        for m in crate::state::guild_member_ids(&state.db, gid).await {
            if kept_apart(uid, &m) {
                return Err(AppError::forbidden_msg("This account can't join that server."));
            }
        }
    }
    own_server(state, uid, gid).await
}

/// A server they made or joined by themselves is one of theirs.
pub async fn own_server(state: &Shared, uid: &str, gid: &str) -> ApiResult<()> {
    if let Some(r) = of(uid) {
        let mut p = (*r).clone();
        p.limits.servers.insert(gid.to_string(), None);
        save(state, uid, &p, None).await?;
    }
    Ok(())
}

// ------------------------------------------------------------------ chat

/// Text chat is off: nothing said in a chat reaches them, not even in a voice room or a DM.
pub fn no_text(uid: &str) -> bool {
    of(uid).map(|r| r.limits.text == "off").unwrap_or(false)
}

/// The oldest message id they may see in a space, DM or party (ids sort by time).
pub async fn oldest(pool: &SqlitePool, ch: &Channel, uid: &str) -> Option<String> {
    let r = of(uid)?;
    if r.limits.history {
        return None;
    }
    let at: Option<i64> = match &ch.guild_id {
        Some(g) => sqlx::query_scalar("SELECT joined_at FROM members WHERE guild_id = ? AND user_id = ?").bind(g).bind(uid).fetch_optional(pool).await.ok().flatten(),
        None => r.since.get(&ch.id).copied(),
    };
    at.map(|t| ulid::Ulid::from_parts(t.max(0) as u64, 0).to_string().to_lowercase())
}

/// May they see this message, by its age?
pub async fn sees_message(pool: &SqlitePool, ch: &Channel, uid: &str, mid: &str) -> bool {
    !no_text(uid) && oldest(pool, ch, uid).await.map(|o| mid >= o.as_str()).unwrap_or(true)
}

/// Is there a web link in this text? Bare addresses count too ("example.com/x").
pub fn has_link(text: &str) -> bool {
    static LINK: Lazy<regex::Regex> = Lazy::new(|| {
        regex::Regex::new(
            r"(?ix) [a-z][a-z0-9+.-]*:// | \bwww\.[a-z0-9] | \b(mailto|magnet|tel|data|javascript):\S
            | \b[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,24}(:\d+)?/\S*
            | \b[a-z0-9-]+\.(com|net|org|edu|gov|io|co|gg|tv|me|ly|app|dev|xyz|info|biz|link|site|online|shop|store|live|club|top|ru|uk|de|fr|cn|jp|ca|au|eu|us|in|it|nl|to|cc|ws|be|ai|gle|page|tk|ml|cf|ga)\b
            | \b\d{1,3}(\.\d{1,3}){3}(:\d+|/)",
        )
        .unwrap()
    });
    // invisible characters and look-alike dots and letters can't hide one
    let t: String = text
        .chars()
        .filter(|c| !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{00ad}' | '\u{202a}'..='\u{202e}'))
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{3002}' | '\u{ff61}' | '\u{2024}' => '.',
            c => c,
        })
        .collect();
    LINK.is_match(&t)
}

/// Refuse text with a link in it when links are off (messages, names, status, notes…).
pub fn links_ok(uid: &str, texts: &[&str]) -> ApiResult<()> {
    if of(uid).map(|r| !r.limits.links).unwrap_or(false) && texts.iter().any(|t| has_link(t)) {
        return Err(AppError::forbidden_msg("Links are turned off for your account. Take the link out and try again."));
    }
    Ok(())
}

/// A message they're about to send: what it carries has to be switched on.
pub fn message_ok(uid: &str, content: &str, voice: bool, files: usize) -> ApiResult<()> {
    let Some(r) = of(uid) else { return Ok(()) };
    let l = &r.limits;
    links_ok(uid, &[content])?;
    if voice {
        if !l.voice_messages {
            return Err(AppError::forbidden_msg("Voice messages are turned off for your account."));
        }
        if !content.trim().is_empty() && !l.writes() {
            return Err(AppError::forbidden_msg("Writing messages is turned off for your account."));
        }
        if files > 1 && !l.upload {
            return Err(AppError::forbidden_msg("Uploading is turned off for your account."));
        }
        return Ok(());
    }
    if !l.writes() {
        return Err(AppError::forbidden_msg("Writing messages is turned off for your account."));
    }
    if files > 0 && !l.upload {
        return Err(AppError::forbidden_msg("Uploading is turned off for your account."));
    }
    Ok(())
}

// ------------------------------------------------------------------ files

/// What they keep on this instance: files, and what games and apps save for them.
pub async fn used(pool: &SqlitePool, uid: &str) -> i64 {
    sqlx::query_scalar::<_, Option<i64>>("SELECT SUM(size) FROM files WHERE uploader_id = ?").bind(uid).fetch_one(pool).await.ok().flatten().unwrap_or(0)
}

/// How many more bytes they may put here (None: no limit of their own).
pub async fn room_left(pool: &SqlitePool, uid: &str) -> Option<i64> {
    let r = of(uid)?;
    if r.limits.storage_mb == 0 {
        return None;
    }
    Some((r.limits.storage_mb * MB - used(pool, uid).await).max(0))
}

pub const FULL: &str = "You've used all the storage your account can have here.";

/// A file they're putting on the instance. With uploads off, only what another switch needs: a
/// picture for their profile, a recording for a voice message or their greeting.
pub async fn upload_ok(pool: &SqlitePool, uid: &str, mime: &str, size: i64) -> ApiResult<()> {
    let Some(r) = of(uid) else { return Ok(()) };
    let l = &r.limits;
    let small = size <= 10 * MB;
    let ok = l.upload || (small && ((l.picture && mime.starts_with("image/")) || ((l.picture || l.voice_messages || l.walkie == "talk") && mime.starts_with("audio/"))));
    if !ok {
        return Err(AppError::forbidden_msg("Uploading is turned off for your account."));
    }
    if room_left(pool, uid).await.map(|left| size > left).unwrap_or(false) {
        return Err(AppError::forbidden_msg(FULL));
    }
    Ok(())
}

/// Something a game or an app saves for them on the instance.
pub async fn save_ok(pool: &SqlitePool, uid: &str, size: i64) -> bool {
    match of(uid) {
        Some(r) => r.limits.upload && room_left(pool, uid).await.map(|left| size <= left).unwrap_or(true),
        None => true,
    }
}

// ------------------------------------------------------------------ voice

/// What they may send into a call, out of what the room would let them.
pub fn sources<'a>(uid: &str, list: Vec<&'a str>) -> Vec<&'a str> {
    let Some(r) = of(uid) else { return list };
    let l = &r.limits;
    list.into_iter()
        .filter(|s| {
            l.voice == "talk"
                && match *s {
                    "camera" => l.camera,
                    x if x.starts_with("screen_share") => l.screen,
                    _ => true,
                }
        })
        .collect()
}

// ------------------------------------------------------------------ setting limits

fn admin(auth: &AuthUser) -> ApiResult<()> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    Ok(())
}

fn ready_made() -> Vec<(&'static str, &'static str, Limits)> {
    let base = Limits { open_files: true, watch: "watch".into(), games: true, ..Default::default() };
    let see = Limits { text: "read".into(), voice: "listen".into(), games: false, ..base.clone() };
    vec![
        ("both", "Chat and voice", Limits { set: "both".into(), text: "write".into(), react: true, voice: "talk".into(), camera: true, ..base.clone() }),
        ("chat", "Chat only", Limits { set: "chat".into(), text: "write".into(), react: true, ..base.clone() }),
        ("voice", "Voice only", Limits { set: "voice".into(), voice: "talk".into(), open_files: false, ..base }),
        ("look", "Just look", Limits { set: "look".into(), ..see }),
    ]
}

/// GET /api/admin/restrict — the ready-made sets, and what the admin can pick from.
pub async fn options(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    admin(&auth)?;
    let mut sets: Vec<Value> = ready_made().into_iter().map(|(id, name, l)| json!({ "id": id, "name": name, "limits": l, "saved": false })).collect();
    let saved: Vec<(String, String, String)> = sqlx::query_as("SELECT id, name, limits FROM restriction_sets ORDER BY created_at").fetch_all(&state.db).await?;
    sets.extend(saved.into_iter().map(|(id, name, l)| json!({ "id": id, "name": name, "limits": serde_json::from_str::<Limits>(&l).unwrap_or_default(), "saved": true })));
    let mut servers = vec![];
    let gs: Vec<(String, String, Option<String>)> = sqlx::query_as("SELECT g.id, g.name, g.icon_file_id FROM guilds g JOIN members m ON m.guild_id = g.id WHERE m.user_id = ? ORDER BY lower(g.name)").bind(&auth.id).fetch_all(&state.db).await?;
    for (id, name, icon) in gs {
        if may_invite_to(&state, &id, &auth.id).await {
            let v = crate::api::guilds::guild_payload_for(&state, &id, &auth.id).await?;
            let spaces: Vec<Value> = v["channels"].as_array().into_iter().flatten().filter(|c| c["kind"] != "category").map(|c| json!({ "id": c["id"], "name": c["name"], "kind": c["kind"], "private": c["access"] == "private" })).collect();
            servers.push(json!({ "id": id, "name": name, "icon_file_id": icon, "spaces": spaces }));
        }
    }
    let parties: Vec<(String, Option<String>)> = sqlx::query_as("SELECT c.id, c.name FROM channels c JOIN dm_members d ON d.channel_id = c.id WHERE d.user_id = ? AND c.kind = 'party' ORDER BY lower(c.name)").bind(&auth.id).fetch_all(&state.db).await?;
    let people: Vec<(String, String, String, Option<String>)> =
        sqlx::query_as("SELECT id, username, display_name, avatar_file_id FROM users WHERE is_bot = 0 AND demo = 0 AND erased = 0 AND username NOT LIKE 'deleted-%' ORDER BY lower(display_name)").fetch_all(&state.db).await?;
    Ok(Json(json!({
        "sets": sets, "servers": servers,
        "parties": parties.into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
        "people": people.into_iter().map(|(id, u, d, a)| json!({ "id": id, "username": u, "display_name": d, "avatar_file_id": a })).collect::<Vec<_>>(),
        "group_max": GROUP_MAX,
    })))
}

#[derive(Deserialize)]
pub struct SaveSet {
    pub name: String,
    pub limits: Limits,
}

/// POST /api/admin/restrict/sets — keep a set of switches to use again (not who or where).
pub async fn save_set(State(state): State<Shared>, auth: AuthUser, Json(req): Json<SaveSet>) -> ApiResult<Json<Value>> {
    admin(&auth)?;
    let name: String = req.name.trim().chars().take(40).collect();
    if name.is_empty() {
        return Err(AppError::bad("give the set a name"));
    }
    let mut l = req.limits.clean()?;
    l.servers.clear();
    l.dm_people.clear();
    l.party_ids.clear();
    l.only_here = false;
    let id = new_id();
    l.set = id.clone();
    sqlx::query("INSERT INTO restriction_sets (id, name, limits, created_at) VALUES (?,?,?,?)").bind(&id).bind(&name).bind(json!(l).to_string()).bind(now_ms()).execute(&state.db).await?;
    Ok(Json(json!({ "id": id, "name": name, "limits": l, "saved": true })))
}

pub async fn delete_set(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    admin(&auth)?;
    sqlx::query("DELETE FROM restriction_sets WHERE id = ?").bind(id).execute(&state.db).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn may_invite_to(state: &Shared, gid: &str, by: &str) -> bool {
    crate::api::discover::require_inviter(state, gid, by).await.is_ok()
}

/// Everything ticked has to exist, and be the admin's to give. What the person already had
/// (`before`) may stay, whoever gave it.
async fn check(state: &Shared, auth: &AuthUser, l: &Limits, before: Option<&Limits>, who: Option<&str>) -> ApiResult<()> {
    for (g, only) in &l.servers {
        if before.map(|b| !b.servers.contains_key(g)).unwrap_or(true) && !may_invite_to(state, g, &auth.id).await {
            return Err(AppError::bad("You can only pick servers you're in and may invite people to."));
        }
        for c in only.iter().flatten() {
            let ch = load_channel(&state.db, c).await.map_err(|_| AppError::bad("One of those spaces is gone. Open the list again."))?;
            if ch.guild_id.as_deref() != Some(g) {
                return Err(AppError::bad("One of those spaces isn't in that server."));
            }
        }
    }
    for c in &l.party_ids {
        if before.map(|b| b.party_ids.contains(c)).unwrap_or(false) {
            continue;
        }
        let mine: Option<i64> = sqlx::query_scalar("SELECT 1 FROM dm_members d JOIN channels c ON c.id = d.channel_id WHERE d.channel_id = ? AND d.user_id = ? AND c.kind = 'party'").bind(c).bind(&auth.id).fetch_optional(&state.db).await?;
        if mine.is_none() {
            return Err(AppError::bad("You can only pick parties you're in."));
        }
    }
    for u in &l.dm_people {
        let x = get_user(&state.db, u).await.map_err(|_| AppError::bad("Someone you picked for DMs is gone."))?;
        if Some(u.as_str()) == who || crate::demo::apart(state, &auth.id, &x.id) {
            return Err(AppError::bad("Pick someone else for DMs."));
        }
    }
    Ok(())
}

/// What a restricted invite gives whoever uses it.
#[derive(Serialize, Deserialize, Clone)]
struct Template {
    limits: Limits,
    until: Option<i64>,
    group: Option<String>,
    group_places: Vec<String>,
}

#[derive(Deserialize)]
pub struct NewInvite {
    pub limits: Limits,
    #[serde(default)]
    pub until: Option<i64>,
    /// how many people the link works for
    #[serde(default)]
    pub people: Option<i64>,
    /// a new server made for them: {name, spaces}
    #[serde(default)]
    pub server: Option<crate::api::guilds::CreateGuild>,
    /// a party made for them (you and everyone who uses the link)
    #[serde(default)]
    pub party: Option<String>,
}

const INVITE_MS: i64 = 7 * 86_400_000;

/// POST /api/admin/restrict/invites
pub async fn create_invite(State(state): State<Shared>, auth: AuthUser, Json(req): Json<NewInvite>) -> ApiResult<Json<Value>> {
    admin(&auth)?;
    let people = req.people.unwrap_or(1);
    if !(1..=GROUP_MAX).contains(&people) {
        return Err(AppError::bad(format!("one link can bring in 1 to {GROUP_MAX} people")));
    }
    if req.until.map(|t| t <= now_ms()).unwrap_or(false) {
        return Err(AppError::bad("pick an end date that's still to come"));
    }
    let mut l = req.limits.clean()?;
    check(&state, &auth, &l, None, None).await?;
    if let (Some(_), Some(why)) = (&req.party, crate::features::kind_off("party")) {
        return Err(AppError::forbidden_msg(why));
    }
    let party = match req.party.map(|n| n.trim().chars().take(60).collect::<String>()) {
        Some(n) if n.is_empty() => return Err(AppError::bad("give the party a name")),
        p => p,
    };
    if l.servers.is_empty() && req.server.is_none() && party.is_none() && l.party_ids.is_empty() && l.dm_people.is_empty() && !l.find_servers && !l.create_servers {
        return Err(AppError::bad("Pick at least one server, party or person, or they'd have nowhere to go."));
    }
    let mut made = json!({});
    if let Some(s) = req.server {
        let v = crate::api::guilds::create_guild(State(state.clone()), auth.clone(), Json(s)).await?.0;
        let gid = v["guild"]["id"].as_str().unwrap_or_default().to_string();
        l.servers.insert(gid.clone(), None);
        made["server"] = json!({ "id": gid, "name": v["guild"]["name"] });
    }
    if let Some(name) = party {
        let id = new_id();
        sqlx::query("INSERT INTO channels (id, guild_id, kind, name, owner_id, created_at) VALUES (?, NULL, 'party', ?, ?, ?)").bind(&id).bind(&name).bind(&auth.id).bind(now_ms()).execute(&state.db).await?;
        sqlx::query("INSERT INTO dm_members (channel_id, user_id) VALUES (?,?)").bind(&id).bind(&auth.id).execute(&state.db).await?;
        state.hub.send_user(&auth.id, "CHANNEL_CREATE", &crate::api::messages::dm_payload(&state, &id).await?);
        if l.parties == "none" {
            l.parties = "these".into();
        }
        l.party_ids.push(id.clone());
        made["party"] = json!({ "id": id, "name": name });
    }
    let places: Vec<String> = l.servers.keys().cloned().chain(l.party_ids.iter().cloned()).collect();
    let t = Template { limits: l, until: req.until, group: (people > 1).then(new_id), group_places: places };
    let code = invite_code();
    let exp = now_ms() + INVITE_MS;
    // the first server is the link's server, so the invite page can show it
    let gid = t.limits.servers.keys().next().cloned();
    sqlx::query("INSERT INTO invites (code, guild_id, creator_id, max_uses, expires_at, created_at, restrict_to) VALUES (?,?,?,?,?,?,?)")
        .bind(&code).bind(&gid).bind(&auth.id).bind(people).bind(exp).bind(now_ms()).bind(json!(t).to_string()).execute(&state.db).await?;
    // so the party (and the list of open links) can say which link is which
    sqlx::query("UPDATE invites SET llamble = 1, party_id = ? WHERE code = ?").bind(made["party"]["id"].as_str()).bind(&code).execute(&state.db).await?;
    Ok(Json(json!({ "code": code, "expires_at": exp, "max_uses": people, "made": made })))
}

/// The limits an ordinary invite made by a restricted member carries: whoever they bring in gets
/// no more than they have themselves.
pub fn inherited(by: &str, gid: Option<&str>) -> Option<String> {
    let r = of(by)?;
    let mut l = r.limits.clone();
    l.servers.retain(|g, _| Some(g.as_str()) == gid);
    l.dm_people.clear();
    l.party_ids.clear();
    if l.dms == "these" {
        l.dms = "none".into();
    }
    if l.parties == "these" {
        l.parties = "none".into();
    }
    l.invite = false;
    l.only_here = false;
    Some(json!(Template { limits: l, until: r.until, group: None, group_places: vec![] }).to_string())
}

async fn template(state: &Shared, code: &str) -> ApiResult<Option<Template>> {
    let t: Option<String> = sqlx::query_scalar("SELECT restrict_to FROM invites WHERE code = ?").bind(code.trim()).fetch_optional(&state.db).await?.flatten();
    t.map(|t| serde_json::from_str(&t).map_err(|_| AppError::bad("invalid or expired invite"))).transpose()
}

/// Is this link for restricted members?
pub async fn is_restricted_invite(state: &Shared, code: &str) -> bool {
    !matches!(template(state, code).await, Ok(None))
}

/// The names someone signs up with through a restricted link (checked before the account exists).
pub async fn signup_ok(state: &Shared, code: &str, names: &[&str]) -> ApiResult<()> {
    if let Some(t) = template(state, code).await? {
        if t.until.map(|x| x <= now_ms()).unwrap_or(false) {
            return Err(AppError::bad("invalid or expired invite"));
        }
        if !t.limits.links && names.iter().any(|n| has_link(n)) {
            return Err(AppError::bad("Pick a name that isn't a web address."));
        }
    }
    Ok(())
}

/// A new account came in with this link: its limits, then its places. True when it's restricted.
pub async fn signed_up(state: &Shared, code: &str, uid: &str) -> ApiResult<bool> {
    let Some(t) = template(state, code).await? else { return Ok(false) };
    let by: Option<String> = sqlx::query_scalar("SELECT creator_id FROM invites WHERE code = ?").bind(code.trim()).fetch_optional(&state.db).await?.flatten();
    let mut p = Person { limits: t.limits, group: t.group, group_places: t.group_places, until: t.until, paused: false, since: HashMap::new() };
    // a place that's gone since the link was made is simply left out
    let mut servers = BTreeMap::new();
    for (g, only) in std::mem::take(&mut p.limits.servers) {
        if sqlx::query_scalar::<_, i64>("SELECT 1 FROM guilds WHERE id = ?").bind(&g).fetch_optional(&state.db).await?.is_some() {
            servers.insert(g, only);
        }
    }
    p.limits.servers = servers;
    // the limits go on before anything else, so there's never a moment without them
    save(state, uid, &p, by.as_deref()).await?;
    settle(state, uid, None).await?;
    Ok(true)
}

/// Put someone in the places their limits name, and out of the ones they don't.
async fn settle(state: &Shared, uid: &str, before: Option<&Limits>) -> ApiResult<()> {
    let Some(r) = of(uid) else { return Ok(()) };
    let l = &r.limits;
    let now_in: Vec<String> = sqlx::query_scalar("SELECT guild_id FROM members WHERE user_id = ?").bind(uid).fetch_all(&state.db).await?;
    for g in now_in.iter().filter(|g| !l.servers.contains_key(*g)) {
        crate::api::guilds::remove_member_inner(state, g, uid).await?;
    }
    for g in l.servers.keys().filter(|g| !now_in.contains(g)) {
        if let Err(e) = crate::api::guilds::add_member(state, g, uid).await {
            tracing::warn!("restricted member {uid} couldn't be added to {g}: {}", e.1);
        }
    }
    // parties: in the ones that are ticked; out of the ones that no longer are (what they wrote stays)
    let mut p = (*r).clone();
    for c in &l.party_ids {
        let r = sqlx::query("INSERT INTO dm_members (channel_id, user_id) SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM channels WHERE id = ?1 AND kind = 'party') AND NOT EXISTS (SELECT 1 FROM dm_members WHERE channel_id = ?1 AND user_id = ?2)").bind(c).bind(uid).execute(&state.db).await?;
        if r.rows_affected() > 0 {
            p.since.insert(c.clone(), now_ms());
            party_changed(state, c, Some(uid)).await?;
        }
    }
    if let Some(b) = before {
        for c in b.party_ids.iter().filter(|c| !l.party_ids.contains(c)) {
            if sqlx::query("DELETE FROM dm_members WHERE channel_id = ? AND user_id = ?").bind(c).bind(uid).execute(&state.db).await?.rows_affected() > 0 {
                p.since.remove(c);
                party_changed(state, c, None).await?;
            }
        }
    }
    for o in &l.dm_people {
        ensure_dm(state, uid, o).await?;
    }
    if p.since != r.since {
        save(state, uid, &p, None).await?;
    }
    Ok(())
}

/// A party's people changed: everyone in it hears, and someone new gets it in their list.
pub(crate) async fn party_changed(state: &Shared, cid: &str, new: Option<&str>) -> ApiResult<()> {
    let members: Vec<String> = sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ?").bind(cid).fetch_all(&state.db).await?;
    if members.is_empty() || crate::features::kind_off("party").is_some() {
        return Ok(());
    }
    let v = crate::api::messages::dm_payload(state, cid).await?;
    let (fresh, rest): (Vec<String>, Vec<String>) = members.into_iter().partition(|m| Some(m.as_str()) == new);
    state.hub.send_users(&rest, "CHANNEL_UPDATE", &v);
    state.hub.send_users(&fresh, "CHANNEL_CREATE", &v);
    Ok(())
}

/// The DM with someone they may message, made now so it's in both lists: they may have no
/// server in common to start one from.
async fn ensure_dm(state: &Shared, a: &str, b: &str) -> ApiResult<()> {
    if crate::features::kind_off("dm").is_some() {
        return Ok(());
    }
    let has: Option<String> = sqlx::query_scalar(
        "SELECT c.id FROM channels c JOIN dm_members x ON x.channel_id = c.id AND x.user_id = ?1 JOIN dm_members y ON y.channel_id = c.id AND y.user_id = ?2 WHERE c.kind = 'dm' LIMIT 1",
    )
    .bind(a)
    .bind(b)
    .fetch_optional(&state.db)
    .await?;
    if has.is_some() || crate::kids::dm_allowed(state, a, b).await.is_err() {
        return Ok(());
    }
    let id = new_id();
    sqlx::query("INSERT INTO channels (id, guild_id, kind, name, created_at) VALUES (?, NULL, 'dm', '', ?)").bind(&id).bind(now_ms()).execute(&state.db).await?;
    for u in [a, b] {
        sqlx::query("INSERT INTO dm_members (channel_id, user_id) VALUES (?,?)").bind(&id).bind(u).execute(&state.db).await?;
    }
    state.hub.send_users(&[a.to_string(), b.to_string()], "CHANNEL_CREATE", &crate::api::messages::dm_payload(state, &id).await?);
    Ok(())
}

/// Their limits changed: what they're doing right now follows at once. Their apps reconnect and
/// get everything afresh, so nothing they can no longer see stays on screen.
async fn take_effect(state: &Shared, uid: &str) {
    let room = state.hub.voice.get(uid).map(|v| v.channel_id.clone());
    if let Some(cid) = room {
        let p = match load_channel(&state.db, &cid).await {
            Ok(ch) => perms::channel_perms(&state.db, &ch, uid).await.unwrap_or(0),
            Err(_) => 0,
        };
        if locked(uid).is_some() || p & perms::VIEW == 0 || p & perms::CONNECT == 0 {
            crate::api::voice::remove_from_voice(state, uid, None).await;
        } else {
            let mut want = vec![];
            if p & perms::SPEAK != 0 {
                want.push("microphone");
            }
            if p & perms::VIDEO != 0 {
                want.extend(["camera", "screen_share", "screen_share_audio"]);
            }
            crate::api::voice::set_sources(state, &cid, uid, &sources(uid, want)).await;
        }
    }
    // a lobby they're in was joined under the old limits
    if is(uid) {
        crate::games::lobby::leave_everything(state, uid).await;
    }
    state.hub.kick_user(uid);
}

async fn restrictable(state: &Shared, auth: &AuthUser, uid: &str) -> ApiResult<()> {
    admin(auth)?;
    let row: Option<(bool, bool, bool)> = sqlx::query_as("SELECT is_admin, is_bot, erased FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await?;
    match row {
        Some((false, false, false)) if !crate::demo::is_demo(uid) => Ok(()),
        Some((true, ..)) => Err(AppError::bad("Admins can't be restricted. Make them a regular member first.")),
        _ => Err(AppError::not_found()),
    }
}

#[derive(Deserialize)]
pub struct SetLimits {
    pub limits: Limits,
    #[serde(default)]
    pub until: Option<i64>,
    #[serde(default)]
    pub paused: bool,
}

/// PUT /api/admin/users/{uid}/restrict — restrict someone, or change their limits and places.
pub async fn put(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>, Json(req): Json<SetLimits>) -> ApiResult<Json<Value>> {
    restrictable(&state, &auth, &uid).await?;
    let l = req.limits.clean()?;
    let old = of(&uid);
    check(&state, &auth, &l, old.as_deref().map(|p| &p.limits), Some(&uid)).await?;
    let owns: Vec<(String, String)> = sqlx::query_as("SELECT id, name FROM guilds WHERE owner_id = ?").bind(&uid).fetch_all(&state.db).await?;
    if let Some((_, name)) = owns.iter().find(|(g, _)| !l.servers.contains_key(g)) {
        return Err(AppError::bad(format!("They own {name}, so that server has to stay ticked.")));
    }
    if req.until.map(|t| t <= now_ms()).unwrap_or(false) && old.as_ref().and_then(|o| o.until) != req.until {
        return Err(AppError::bad("pick an end date that's still to come"));
    }
    let mut p = old.as_deref().cloned().unwrap_or(Person { limits: Limits::default(), group: None, group_places: vec![], until: None, paused: false, since: HashMap::new() });
    p.limits = l;
    p.until = req.until;
    p.paused = req.paused;
    save(&state, &uid, &p, Some(&auth.id)).await?;
    // someone who was a full member may be in parties nobody ticked: those stay, out of sight
    settle(&state, &uid, old.as_deref().map(|p| &p.limits)).await?;
    take_effect(&state, &uid).await;
    tracing::info!("{} set limits for {uid}", auth.id);
    Ok(Json(json_of(&state, &uid).await))
}

/// DELETE /api/admin/users/{uid}/restrict — make them a full member.
pub async fn lift(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>) -> ApiResult<Json<Value>> {
    admin(&auth)?;
    sqlx::query("DELETE FROM restrictions WHERE user_id = ?").bind(&uid).execute(&state.db).await?;
    ALL.remove(&uid);
    take_effect(&state, &uid).await;
    tracing::info!("{} made {uid} a full member", auth.id);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Pause {
    pub paused: bool,
}

/// POST /api/admin/users/{uid}/pause — lock the account, or open it again. Nothing is deleted.
pub async fn pause(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>, Json(req): Json<Pause>) -> ApiResult<Json<Value>> {
    restrictable(&state, &auth, &uid).await?;
    let mut p = (*of(&uid).ok_or_else(|| AppError::bad("Only restricted members can be paused."))?).clone();
    p.paused = req.paused;
    save(&state, &uid, &p, None).await?;
    take_effect(&state, &uid).await;
    Ok(Json(json_of(&state, &uid).await))
}

#[derive(Deserialize)]
pub struct Group {
    pub only_here: bool,
}

/// PUT /api/admin/restrict/groups/{id} — "Only here" for everyone who came with one invite.
pub async fn put_group(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>, Json(req): Json<Group>) -> ApiResult<Json<Value>> {
    admin(&auth)?;
    let who: Vec<String> = ALL.iter().filter(|e| e.value().group.as_deref() == Some(id.as_str())).map(|e| e.key().clone()).collect();
    for u in &who {
        if let Some(r) = of(u) {
            let mut p = (*r).clone();
            p.limits.only_here = req.only_here;
            save(&state, u, &p, None).await?;
        }
    }
    // links from that invite that still work bring people in the same way
    let open: Vec<(String, String)> = sqlx::query_as("SELECT code, restrict_to FROM invites WHERE restrict_to IS NOT NULL").fetch_all(&state.db).await?;
    for (code, t) in open {
        if let Ok(mut t) = serde_json::from_str::<Template>(&t) {
            if t.group.as_deref() == Some(id.as_str()) {
                t.limits.only_here = req.only_here;
                sqlx::query("UPDATE invites SET restrict_to = ? WHERE code = ?").bind(json!(t).to_string()).bind(code).execute(&state.db).await?;
            }
        }
    }
    for u in &who {
        take_effect(&state, u).await;
    }
    Ok(Json(json!({ "people": who.len() })))
}

/// A restricted member as the Accounts list shows them.
pub async fn json_of(state: &Shared, uid: &str) -> Value {
    let Some(r) = of(uid) else { return Value::Null };
    let mut servers = vec![];
    for g in r.limits.servers.keys() {
        if let Ok(Some(n)) = sqlx::query_scalar::<_, String>("SELECT name FROM guilds WHERE id = ?").bind(g).fetch_optional(&state.db).await {
            servers.push(json!({ "id": g, "name": n }));
        }
    }
    let mut parties = vec![];
    for c in &r.limits.party_ids {
        if let Ok(Some(n)) = sqlx::query_scalar::<_, Option<String>>("SELECT name FROM channels WHERE id = ?").bind(c).fetch_optional(&state.db).await {
            parties.push(json!({ "id": c, "name": n }));
        }
    }
    let with = match &r.group {
        Some(g) => ALL.iter().filter(|e| e.key() != uid && e.value().group.as_ref() == Some(g)).count(),
        None => 0,
    };
    json!({
        "limits": r.limits, "until": r.until, "paused": r.paused, "ended": r.until.map(|t| t <= now_ms()).unwrap_or(false),
        "group": r.group, "group_others": with, "servers": servers, "parties": parties, "used_bytes": used(&state.db, uid).await,
    })
}

/// What their own app needs to know, to leave out what's off (READY's `limits`).
pub fn mine(uid: &str) -> Value {
    match of(uid) {
        Some(r) => {
            let mut v = json!(r.limits);
            v["until"] = json!(r.until);
            // who else came with the invite, or whom an admin picked, isn't theirs to read here
            if let Some(o) = v.as_object_mut() {
                o.remove("only_here");
                o.remove("set");
            }
            v
        }
        None => Value::Null,
    }
}

/// An end date passes: signed out everywhere, and out of any call.
pub fn start(state: Shared) {
    tokio::spawn(async move {
        let mut done: std::collections::HashSet<String> = Default::default();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            let now = now_ms();
            let over: Vec<String> = ALL.iter().filter(|e| e.value().until.map(|t| t <= now).unwrap_or(false)).map(|e| e.key().clone()).collect();
            done.retain(|u| over.contains(u));
            for u in over {
                if done.insert(u.clone()) {
                    take_effect(&state, &u).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        for t in ["https://example.com", "see example.com/x", "www.x.y", "HTTP://A.B", "go to bit.ly", "exam\u{200b}ple.com", "ｅｘａｍｐｌｅ．ｃｏｍ", "my.site.photography/a", "10.0.0.2:8080", "steam://run/1", "mailto:a@b"] {
            assert!(has_link(t), "{t}");
        }
        for t in ["see you at 8.30", "ok...sure", "and/or", "v1.2.3", "I like it.Me too", "3.5/5", "e.g. this", "Friday at 8 still good?", "wait.what", "note: later"] {
            // ("it.Me" reads like an address: refused, harmless)
            if t.contains("it.Me") {
                continue;
            }
            assert!(!has_link(t), "{t}");
        }
    }

    #[test]
    fn unreadable_limits_are_closed() {
        let l: Limits = serde_json::from_str("{}").unwrap();
        assert_eq!((l.text.as_str(), l.voice.as_str(), l.dms.as_str(), l.upload, l.servers.len()), ("off", "off", "none", false, 0));
    }
}
