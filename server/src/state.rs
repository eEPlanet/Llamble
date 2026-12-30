use crate::config::Config;
use crate::error::{now_ms, sha256_hex, AppError};
use crate::models::Channel;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use dashmap::DashMap;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

pub type Shared = Arc<AppState>;

pub struct AppState {
    pub db: SqlitePool,
    pub cfg: Config,
    pub hub: Hub,
    pub secret: Vec<u8>,
    pub bot_id: String,
    pub bot: crate::bot::BotRuntime,
    pub ai: crate::ai::AiManager,
    pub remote: crate::remote::Remote,
    pub voice: crate::voice_server::VoiceServer,
    pub settings: std::sync::RwLock<crate::settings::ServerSettings>,
    /// failed sign-in attempts (brute-force protection)
    pub login_guard: LoginGuard,
}

/// Counts failed sign-ins per address and per address+username in a sliding window.
#[derive(Default)]
pub struct LoginGuard {
    fails: DashMap<String, Vec<i64>>,
}

impl LoginGuard {
    const WINDOW_MS: i64 = 15 * 60 * 1000;
    const PER_ACCOUNT: usize = 8; // wrong passwords for one username from one address
    const PER_ADDRESS: usize = 30; // wrong passwords from one address, any usernames

    fn keys(ip: &str, username: &str) -> [String; 2] {
        [format!("ip:{ip}"), format!("acct:{ip}:{}", username.trim().to_lowercase())]
    }

    /// Minutes to wait if this address/username is currently blocked.
    pub fn blocked(&self, ip: &str, username: &str) -> Option<i64> {
        let now = now_ms();
        let [a, b] = Self::keys(ip, username);
        let mut wait = None;
        // relayed visitors all arrive from this machine, so only the per-account limit applies
        let local = Self::is_local(ip);
        for (k, limit) in [(a, Self::PER_ADDRESS), (b, Self::PER_ACCOUNT)] {
            if local && limit == Self::PER_ADDRESS {
                continue;
            }
            if let Some(mut v) = self.fails.get_mut(&k) {
                v.retain(|t| now - t < Self::WINDOW_MS);
                if v.len() >= limit {
                    let oldest = v[v.len() - limit];
                    let mins = ((oldest + Self::WINDOW_MS - now) / 60_000).max(1);
                    wait = Some(wait.map_or(mins, |w: i64| w.max(mins)));
                }
            }
        }
        wait
    }

    fn is_local(ip: &str) -> bool {
        ip.parse::<std::net::IpAddr>().map(|i| i.is_loopback()).unwrap_or(false)
    }

    pub fn fail(&self, ip: &str, username: &str) {
        let now = now_ms();
        for k in Self::keys(ip, username) {
            self.fails.entry(k).or_default().push(now);
        }
        if self.fails.len() > 50_000 {
            self.fails.retain(|_, v| v.last().map(|t| now - t < Self::WINDOW_MS).unwrap_or(false));
        }
    }

    pub fn success(&self, ip: &str, username: &str) {
        let [_, b] = Self::keys(ip, username);
        self.fails.remove(&b);
    }
}

/// The connecting client's IP (from the socket, never from headers a client can fake).
pub struct ClientIp(pub String);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip().to_string())
            .unwrap_or_else(|| "unknown".into());
        Ok(ClientIp(ip))
    }
}

impl AppState {
    /// current admin-editable server settings
    pub fn s(&self) -> crate::settings::ServerSettings {
        self.settings.read().unwrap().clone()
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct VoiceState {
    pub user_id: String,
    pub channel_id: String,
    pub guild_id: Option<String>,
    pub muted: bool,
    pub deafened: bool,
    pub video: bool,
    pub screen: bool,
    /// talking with friends only: only friends hear them, and they hear only friends
    #[serde(default)]
    pub friends_only: bool,
}

#[derive(Default)]
pub struct Hub {
    next: AtomicU64,
    conns: DashMap<String, Vec<(u64, UnboundedSender<String>)>>,
    pub voice: DashMap<String, VoiceState>,
    /// connections that don't make their person look online: a phone app opened only to show
    /// a ringing call. They still get everything; they just aren't announced until "awake".
    quiet: dashmap::DashSet<u64>,
    /// each connection's real-time game frames (binary WebSocket messages)
    bins: DashMap<String, Vec<(u64, std::sync::Arc<RtOut>)>>,
}

/// A connection's outgoing real-time game frames and messages (binary frames, and the JSON
/// `GAME_RT` snaps and messages), in the order they were sent. Nothing is paced or dropped while
/// the socket keeps up. Only when it's backed up (an unreliable item has waited
/// `RT_STALE_MS`, or too much is waiting) does the newest unreliable item per key (sender and
/// stream) replace the older ones still waiting, so a slow socket never builds a backlog of
/// stale snaps. Reliable items (messages, full snaps) are never replaced.
#[derive(Default)]
pub struct RtOut {
    q: std::sync::Mutex<RtQ>,
    pub notify: tokio::sync::Notify,
    /// unreliable items replaced by newer ones (a backed-up socket), and reliable ones past
    /// RT_RELIABLE_MAX
    pub dropped: AtomicU64,
}

/// One thing for the socket: a binary frame or a text (JSON) message.
#[derive(Clone)]
pub enum RtItem {
    Bin(axum::body::Bytes),
    Text(String),
}

#[derive(Default)]
struct RtQ {
    /// (key for unreliable items, when it was queued, the item)
    items: std::collections::VecDeque<(Option<u32>, i64, RtItem)>,
}

/// reliable items waiting for one connection, at most (the oldest go past this: that socket
/// is hopelessly behind)
const RT_RELIABLE_MAX: usize = 4096;
/// an unreliable item that has waited this long means the socket isn't keeping up
const RT_STALE_MS: i64 = 25;
/// ... and so does this many items waiting (a burst at once is fine below this)
const RT_BACKED_ITEMS: usize = 1024;

impl RtOut {
    pub fn push(&self, key: u32, reliable: bool, item: RtItem) {
        let now = crate::error::now_ms();
        {
            let mut q = self.q.lock().unwrap();
            if reliable {
                q.items.push_back((None, now, item));
                if q.items.iter().filter(|x| x.0.is_none()).count() > RT_RELIABLE_MAX {
                    if let Some(i) = q.items.iter().position(|x| x.0.is_none()) {
                        q.items.remove(i);
                        self.dropped.fetch_add(1, Ordering::Relaxed);
                    }
                }
            } else {
                let backed = q.items.len() >= RT_BACKED_ITEMS || q.items.iter().any(|x| x.0 == Some(key) && now - x.1 >= RT_STALE_MS);
                if backed {
                    let before = q.items.len();
                    q.items.retain(|x| x.0 != Some(key));
                    self.dropped.fetch_add((before - q.items.len()) as u64, Ordering::Relaxed);
                }
                q.items.push_back((Some(key), now, item));
            }
        }
        self.notify.notify_one();
    }

    /// Everything waiting, in order.
    pub fn take(&self) -> Vec<RtItem> {
        let mut q = self.q.lock().unwrap();
        q.items.drain(..).map(|x| x.2).collect()
    }
}

/// Told to a connection's own loop (never sent to the app): close now.
pub const KICK: &str = "\0kick";

impl Hub {
    /// A connection's queue for real-time game frames.
    pub fn register_bin(&self, user_id: &str, conn: u64) -> std::sync::Arc<RtOut> {
        let q = std::sync::Arc::new(RtOut::default());
        self.bins.entry(user_id.to_string()).or_default().push((conn, q.clone()));
        q
    }

    /// A binary frame to every connection of a person.
    pub fn send_bin(&self, user_id: &str, key: u16, reliable: bool, b: axum::body::Bytes) {
        if let Some(e) = self.bins.get(user_id) {
            for (_, q) in e.iter() {
                q.push(key as u32, reliable, RtItem::Bin(b.clone()));
            }
        }
    }

    /// A real-time game's JSON event (`GAME_RT`) to every connection of a person, in order with
    /// its binary frames (`key` above 0xffff, so JSON and binary never replace each other).
    pub fn send_rt_text(&self, user_id: &str, key: u32, reliable: bool, t: &str, d: &impl Serialize) {
        let payload = json!({ "t": t, "d": d }).to_string();
        if let Some(e) = self.bins.get(user_id) {
            for (_, q) in e.iter() {
                q.push(key, reliable, RtItem::Text(payload.clone()));
            }
        }
    }

    /// Real-time items dropped for a person so far because their socket was backed up.
    pub fn rt_dropped(&self, user_id: &str) -> u64 {
        self.bins.get(user_id).map(|e| e.iter().map(|(_, q)| q.dropped.load(Ordering::Relaxed)).sum()).unwrap_or(0)
    }

    /// Is this person shown online (any connection that isn't quiet)?
    pub fn shown(&self, uid: &str) -> bool {
        self.conns.get(uid).map(|e| e.iter().any(|(i, _)| !self.quiet.contains(i))).unwrap_or(false)
    }

    pub fn set_quiet(&self, conn: u64, on: bool) {
        if on {
            self.quiet.insert(conn);
        } else {
            self.quiet.remove(&conn);
        }
    }

    pub fn is_quiet(&self, conn: u64) -> bool {
        self.quiet.contains(&conn)
    }

    /// Can anything of theirs be reached right now: an open Llamble, or the phone's listener?
    pub fn reachable(&self, uid: &str) -> bool {
        self.conns.contains_key(uid) || crate::pushes::listening(uid)
    }

    pub fn register(&self, user_id: &str, tx: UnboundedSender<String>) -> (u64, bool) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut e = self.conns.entry(user_id.to_string()).or_default();
        let first = e.is_empty();
        e.push((id, tx));
        (id, first)
    }

    /// Returns true if this was the user's last connection.
    pub fn unregister(&self, user_id: &str, conn: u64) -> bool {
        self.quiet.remove(&conn);
        let empty = self.bins.get_mut(user_id).map(|mut e| {
            e.retain(|(i, _)| *i != conn);
            e.is_empty()
        });
        if empty == Some(true) {
            self.bins.remove_if(user_id, |_, e| e.is_empty());
        }
        let mut last = false;
        if let Some(mut e) = self.conns.get_mut(user_id) {
            e.retain(|(i, _)| *i != conn);
            last = e.is_empty();
        }
        if last {
            self.conns.remove(user_id);
        }
        last
    }

    pub fn online_users(&self) -> Vec<String> {
        self.conns.iter().map(|e| e.key().clone()).collect()
    }

    pub fn is_online(&self, uid: &str) -> bool {
        self.conns.contains_key(uid)
    }

    pub fn send_user(&self, user_id: &str, t: &str, d: &impl Serialize) {
        crate::apps::places::event_sent(t);
        let payload = json!({ "t": t, "d": d }).to_string();
        self.send_raw(user_id, &payload);
    }

    fn send_raw(&self, user_id: &str, payload: &str) {
        if let Some(e) = self.conns.get(user_id) {
            for (_, tx) in e.iter() {
                let _ = tx.send(payload.to_string());
            }
        }
    }

    pub fn send_users(&self, users: &[String], t: &str, d: &impl Serialize) {
        crate::apps::places::event_sent(t);
        let payload = json!({ "t": t, "d": d }).to_string();
        for u in users {
            self.send_raw(u, &payload);
        }
    }

    pub fn kick_user(&self, user_id: &str) {
        // each socket loop ends when it reads this, so nothing sent after it is delivered; the
        // loop then takes itself off the list (which is what shows them offline)
        self.send_raw(user_id, KICK);
    }
}

pub async fn guild_member_ids(db: &SqlitePool, guild_id: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT user_id FROM members WHERE guild_id = ?")
        .bind(guild_id)
        .fetch_all(db)
        .await
        .unwrap_or_default()
}

pub async fn channel_audience(db: &SqlitePool, ch: &Channel) -> Vec<String> {
    if crate::features::off(db, ch).await.is_some() {
        return vec![]; // turned off on this instance: nobody has it
    }
    match &ch.guild_id {
        Some(g) if ch.access == "private" => {
            // a private space: only the people who may see it
            let mut out = vec![];
            for u in guild_member_ids(db, g).await {
                if crate::perms::sees_space(db, ch, &u).await {
                    out.push(u);
                }
            }
            out
        }
        Some(g) => {
            // restricted members don't see every space in a server they're in
            let mut out = vec![];
            for u in guild_member_ids(db, g).await {
                if !crate::restrict::is(&u) || crate::perms::sees_space(db, ch, &u).await {
                    out.push(u);
                }
            }
            out
        }
        None => sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ?")
            .bind(&ch.id)
            .fetch_all(db)
            .await
            .unwrap_or_default(),
    }
}

impl AppState {
    pub async fn emit_guild(&self, guild_id: &str, t: &str, d: &impl Serialize) {
        let ids = guild_member_ids(&self.db, guild_id).await;
        self.hub.send_users(&ids, t, d);
    }
    /// A space was made or changed: everyone who may see it hears about it; when it's private,
    /// everyone else in the server hears it's gone (they no longer see it).
    pub async fn emit_space(&self, ch: &Channel, t: &str, d: &impl Serialize) {
        let Some(g) = &ch.guild_id else { return };
        let (mut yes, mut no) = (vec![], vec![]);
        let off = crate::features::kind_off(&ch.kind).is_some();
        for u in guild_member_ids(&self.db, g).await {
            if !off && (ch.access != "private" && !crate::restrict::is(&u)) || crate::perms::sees_space(&self.db, ch, &u).await {
                yes.push(u);
            } else {
                no.push(u);
            }
        }
        self.hub.send_users(&yes, t, d);
        if t != "CHANNEL_DELETE" {
            self.hub.send_users(&no, "CHANNEL_DELETE", &serde_json::json!({ "id": ch.id, "guild_id": g }));
        }
    }
    pub async fn emit_channel(&self, ch: &Channel, t: &str, d: &impl Serialize) {
        let mut ids = channel_audience(&self.db, ch).await;
        if is_chat_event(t) && ids.iter().any(|u| crate::restrict::is(u)) {
            // text chat off, or a message from before they joined: nothing about it reaches them
            let v = serde_json::to_value(d).unwrap_or(Value::Null);
            let mid = v["message_id"].as_str().or(v["id"].as_str()).unwrap_or("~").to_string();
            let mut keep = vec![];
            for u in ids {
                if !crate::restrict::is(&u) || crate::restrict::sees_message(&self.db, ch, &u, &mid).await {
                    keep.push(u);
                }
            }
            ids = keep;
        }
        // A voice & video space's chat is only for the people in the space (in its call, or
        // with it open after hanging up). Everyone else just hears that there's something new
        // (and whether it mentions them), for the unread dot and the red number.
        if ch.kind == "voice" && is_chat_event(t) {
            let (inside, outside): (Vec<String>, Vec<String>) = ids.into_iter().partition(|u| self.in_space(u, &ch.id));
            self.hub.send_users(&inside, t, d);
            if t == "MESSAGE_CREATE" {
                let v = serde_json::to_value(d).unwrap_or(Value::Null);
                let content = v["content"].as_str().unwrap_or_default();
                let everyone = content.contains("@everyone") || content.contains("@here");
                for u in outside {
                    let mentions = everyone || content.contains(&format!("<@{u}>"));
                    self.hub.send_user(&u, "SPACE_ACTIVITY", &json!({ "channel_id": ch.id, "guild_id": ch.guild_id, "message_id": v["id"], "author_id": v["author"]["id"], "mentions_me": mentions }));
                }
            }
            return;
        }
        self.hub.send_users(&ids, t, d);
    }
    /// In this space now: in its call, or with it open (a chat you stayed in after hanging up).
    pub fn in_space(&self, uid: &str, cid: &str) -> bool {
        self.hub.voice.iter().any(|v| v.user_id == uid && v.channel_id == cid) || crate::gateway::has_open(uid, cid)
    }
    /// Everyone who shares a guild or DM with this user (for presence/profile updates).
    pub async fn related_users(&self, user_id: &str) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT DISTINCT m2.user_id FROM members m1 JOIN members m2 ON m1.guild_id = m2.guild_id WHERE m1.user_id = ?1
             UNION SELECT DISTINCT d2.user_id FROM dm_members d1 JOIN dm_members d2 ON d1.channel_id = d2.channel_id WHERE d1.user_id = ?1
             UNION SELECT other_id FROM friends WHERE user_id = ?1 AND state = 'friend'",
        )
        .bind(user_id)
        .fetch_all(&self.db)
        .await
        .unwrap_or_default()
    }
    pub async fn emit_related(&self, user_id: &str, t: &str, d: &Value) {
        let ids = self.related_users(user_id).await;
        self.hub.send_users(&ids, t, d);
    }
}

#[derive(Clone, Debug)]
pub struct AuthUser {
    pub id: String,
    /// Master Admin or Instance Admin
    pub is_admin: bool,
    /// Master Admin: the only one who can change the server (NAS) itself
    pub is_master: bool,
    pub is_kid: bool,
    pub token_hash: String,
}

pub fn token_from_parts(parts: &Parts) -> Option<String> {
    if let Some(h) = parts.headers.get("authorization").and_then(|v| v.to_str().ok()) {
        if let Some(t) = h.strip_prefix("Bearer ") {
            return Some(t.trim().to_string());
        }
    }
    let q = parts.uri.query()?;
    url::form_urlencoded::parse(q.as_bytes())
        .find(|(k, _)| k == "access_token")
        .map(|(_, v)| v.into_owned())
}

pub async fn auth_token(state: &AppState, token: &str) -> Result<AuthUser, AppError> {
    let hash = sha256_hex(token.as_bytes());
    let row: Option<(String, bool, i64, String, bool)> = sqlx::query_as(
        "SELECT s.user_id, u.is_admin, s.last_seen, u.instance_role, u.is_kid FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?",
    )
    .bind(&hash)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, is_admin, last_seen, role, is_kid)) = row else { return Err(AppError::unauthorized()) };
    if let Some(why) = crate::restrict::locked(&id) {
        // (401: the app signs out, and says why)
        return Err(AppError(axum::http::StatusCode::UNAUTHORIZED, why.into()));
    }
    let is_master = role == "master";
    let now = now_ms();
    if now - last_seen > 60_000 {
        let _ = sqlx::query("UPDATE sessions SET last_seen = ? WHERE token_hash = ?")
            .bind(now)
            .bind(&hash)
            .execute(&state.db)
            .await;
    }
    Ok(AuthUser { id, is_admin: is_admin || is_master, is_master, is_kid, token_hash: hash })
}

impl FromRequestParts<Shared> for AuthUser {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &Shared) -> Result<Self, Self::Rejection> {
        let token = token_from_parts(parts).ok_or_else(AppError::unauthorized)?;
        let u = auth_token(state, &token).await?;
        // the demo account (app store reviewers) is sealed off from the rest of the instance
        if crate::demo::is_demo(&u.id) {
            if let Some(why) = crate::demo::blocked(&parts.method, parts.uri.path()) {
                return Err(AppError::forbidden_msg(why));
            }
        }
        // a restricted member: only what an admin left on
        if let Some(why) = crate::restrict::gate(&u.id, &parts.method, parts.uri.path()) {
            return Err(AppError::forbidden_msg(why));
        }
        // turned off for the whole instance
        if let Some(why) = crate::features::gate(&parts.method, parts.uri.path(), u.is_admin) {
            return Err(AppError::forbidden_msg(why));
        }
        Ok(u)
    }
}

/// Events that carry what's said in a chat.
fn is_chat_event(t: &str) -> bool {
    t.starts_with("MESSAGE_") || t.starts_with("REACTION_") || t.starts_with("TYPING_") || t == "CHANNEL_CLEARED"
}
