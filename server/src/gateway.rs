use crate::api::guilds::guild_payload_for;
use crate::api::messages::dm_payload;
use crate::models::get_user;
use crate::state::{auth_token, AuthUser, Shared};
use axum::extract::ws::{Message as WsMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
pub struct GwQ {
    pub access_token: Option<String>,
    /// opened only to show a ringing call: don't show this person online (yet)
    #[serde(default)]
    pub quiet: Option<u8>,
}

pub async fn upgrade(State(state): State<Shared>, Query(q): Query<GwQ>, ip: crate::state::ClientIp, ws: WebSocketUpgrade) -> Result<Response, crate::error::AppError> {
    let token = q.access_token.ok_or_else(crate::error::AppError::unauthorized)?;
    let auth = auth_token(&state, &token).await?;
    let quiet = q.quiet == Some(1);
    // the address this Llamble sees (a direct-link candidate for a player-hosted game's host)
    let peer: Option<std::net::IpAddr> = ip.0.parse().ok();
    // a player-hosted server's lines can be as big as its snaps (16 KB) plus framing
    Ok(ws.max_message_size(96 * 1024).on_upgrade(move |sock| session(state, auth, sock, quiet, peer)))
}

async fn ready_payload(state: &Shared, auth: &AuthUser) -> anyhow::Result<Value> {
    let user = get_user(&state.db, &auth.id).await?;
    let gids: Vec<String> = sqlx::query_scalar("SELECT guild_id FROM members WHERE user_id = ? ORDER BY joined_at")
        .bind(&auth.id)
        .fetch_all(&state.db)
        .await?;
    let mut guilds = vec![];
    for g in &gids {
        if crate::perms::guild_perms(&state.db, g, &auth.id).await.unwrap_or(0) & crate::perms::VIEW == 0 {
            continue; // (a restricted member's limits left it out)
        }
        if let Ok(p) = guild_payload_for(state, g, &auth.id).await {
            guilds.push(p);
        }
    }
    let mut dm_ids: Vec<String> = sqlx::query_scalar("SELECT channel_id FROM dm_members WHERE user_id = ?")
        .bind(&auth.id)
        .fetch_all(&state.db)
        .await?;
    if crate::restrict::is(&auth.id) || crate::features::kind_off("dm").is_some() || crate::features::kind_off("party").is_some() {
        // the DMs and parties they may use now; the others are kept, out of sight
        let mut keep = vec![];
        for c in dm_ids {
            if let Ok(ch) = crate::models::load_channel(&state.db, &c).await {
                if crate::perms::sees_space(&state.db, &ch, &auth.id).await {
                    keep.push(c);
                }
            }
        }
        dm_ids = keep;
    }
    let mut dms = vec![];
    for c in &dm_ids {
        if let Ok(p) = dm_payload(state, c).await {
            dms.push(p);
        }
    }
    let reads: Vec<(String, String)> = sqlx::query_as("SELECT channel_id, last_read_id FROM read_states WHERE user_id = ?")
        .bind(&auth.id)
        .fetch_all(&state.db)
        .await?;
    let related = state.related_users(&auth.id).await;
    let presences: Vec<Value> = related
        .iter()
        .filter(|u| state.hub.shown(u) && status_of(state, u) != "invisible")
        .map(|u| json!({ "user_id": u, "status": status_of(state, u), "game": game_of(u), "hidden": hidden(u) }))
        .collect();
    let voice: Vec<Value> = state
        .hub
        .voice
        .iter()
        .filter(|v| match &v.guild_id {
            Some(g) => gids.contains(g),
            None => dm_ids.contains(&v.channel_id),
        })
        .map(|v| serde_json::to_value(v.value()).unwrap())
        .collect();
    let setup = crate::firstsetup::for_ready(state, auth).await;
    // a demo account sees none of the owner's extras (their AI, their movies)
    let demo = crate::demo::is_demo(&auth.id);
    Ok(json!({
        "user": user,
        // a restricted member's limits, so their app leaves out what's off (null: a full member)
        "limits": crate::restrict::mine(&auth.id),
        // their kids, or a kid's parents: who they can still message when DMs are turned off here
        "family": crate::kids::family(state, &auth.id).await,
        "guilds": guilds,
        "dms": dms,
        "friends": crate::api::social::list_friends(axum::extract::State(state.clone()), auth.clone()).await.map(|j| j.0).unwrap_or(json!([])),
        "read_states": reads.into_iter().map(|(c, m)| json!({ "channel_id": c, "last_read_id": m })).collect::<Vec<_>>(),
        "presences": presences,
        "blocked": crate::api::safety::my_blocks(state, &auth.id).await,
        "stages": crate::api::stage::live_for(state, &auth.id).await,
        "my_status": { "status": status_of(state, &auth.id), "hide_activity": hidden(&auth.id) },
        "silence": crate::silence::prefs(state, &auth.id).await,
        // what updates brought (null: a demo account, or Llamble Play)
        "whats_new": crate::whatsnew::mine(state, &auth.id).await,
        // not seen the tutorial yet: the app offers it
        // (LLAMBLE_SKIP_TUTORIAL=1: automated tests sign in fresh accounts and don't want the tour)
        // (the Master Admin of a new instance: after the first-time setup)
        "tutorial_new": !crate::firstsetup::open(&setup) && std::env::var("LLAMBLE_SKIP_TUTORIAL").as_deref() != Ok("1") && sqlx::query_scalar::<_, Option<i64>>("SELECT tutorial_at FROM users WHERE id = ?").bind(&auth.id).fetch_one(&state.db).await.ok().flatten().is_none(),
        "setup": setup,
        // who's reading which chats (the app shows only the chats this person can see)
        "viewers": visible_viewers(state, &auth.id).await,
        "voice_states": voice,
        "shows": crate::shows::active_for(state, &auth.id).await,
        "config": {
            "voice_enabled": crate::voice_server::enabled(state),
            "voice_ai": if demo { json!({ "available": false, "notice": "", "guilds": [] }) } else { crate::voicebot::config_json(state).await },
            "images": if demo { json!({ "enabled": false }) } else { crate::images::config_json(state).await },
            "max_upload_bytes": state.s().max_upload_bytes(),
            "guild_create": state.s().guild_create,
            "people_name": state.s().people_name,
            "member_invites": state.s().member_invites,
            "walkie": { "on": crate::walkie::on() && !demo, "keep_hours": state.s().walkie_keep_hours },
            "games": { "on": state.s().games_enabled },
            "watch": crate::settings::watch_json(&state.s(), demo),
            // what the whole instance has turned off: the app leaves it out
            "features": crate::features::json(),
            "media": {
                "max_share": state.s().max_share,
                "max_camera": state.s().max_camera,
                "mic_default_kbps": state.s().mic_default_kbps,
                "mic_max_kbps": state.s().mic_max_kbps,
                "server_recording": state.s().allow_server_recording,
            },
            "public_domain": crate::remote::public_domain(state).await,
            "version": crate::config::server_version(),
            "client_download": crate::config::client_download_url(),
            "bot": if demo { Value::Null } else { json!({ "id": state.bot_id, "name": state.s().bot_name, "server_backend": crate::ai::server_llama_url(state).await.is_some(), "worker_policy": crate::bot::gpu_policy(state).await }) },
        }
    }))
}

/// Set when the server is stopping (an update, a restart). Every connection is closed politely,
/// spread over a few seconds (SHUTDOWN_SPREAD_MS), and each app is told to wait a random few seconds before
/// reconnecting. Without this, every phone's connection broke in the same instant and they all
/// reconnected at once: a burst a router's attack detection (e.g. CrowdSec's port-scan check)
/// can mistake for an attack and ban the server for.
pub static SHUTDOWN: once_cell::sync::Lazy<tokio::sync::watch::Sender<bool>> = once_cell::sync::Lazy::new(|| tokio::sync::watch::channel(false).0);

/// Connections are closed at random moments over this long when the server stops.
pub const SHUTDOWN_SPREAD_MS: u64 = 3_000;
/// Apps are told to come back at a random moment in this range (if the server isn't back by
/// then, they add their own random wait that grows with each try).
pub const RESTART_RETRY_MS: std::ops::Range<u64> = 2_000..15_000;

/// The server is stopping: wait this connection's random turn to close, then return when to
/// tell its app to come back (ms).
pub async fn shutdown_turn() -> u64 {
    use rand::Rng;
    let (pause, retry) = {
        let mut r = rand::thread_rng();
        (r.gen_range(0..SHUTDOWN_SPREAD_MS), r.gen_range(RESTART_RETRY_MS))
    };
    tokio::time::sleep(Duration::from_millis(pause)).await;
    retry
}

pub static STATUSES: once_cell::sync::Lazy<dashmap::DashMap<String, String>> = once_cell::sync::Lazy::new(Default::default);

/// What each person is playing right now (Windows app game detection), shown as "Playing X".
static GAMES: once_cell::sync::Lazy<dashmap::DashMap<String, String>> = once_cell::sync::Lazy::new(Default::default);

fn game_of(uid: &str) -> Option<String> {
    GAMES.get(uid).map(|g| g.clone())
}

async fn set_game(state: &Shared, uid: &str, game: Option<String>) {
    let changed = match &game {
        Some(g) => GAMES.insert(uid.to_string(), g.clone()).as_ref() != Some(g),
        None => GAMES.remove(uid).is_some(),
    };
    if changed {
        state.emit_related(uid, "ACTIVITY_UPDATE", &json!({ "user_id": uid, "game": game })).await;
    }
}

fn status_of(_state: &Shared, uid: &str) -> String {
    STATUSES.get(uid).map(|s| s.clone()).unwrap_or_else(|| "online".into())
}

/// Which chat each connection has open right now (connection → (user, space)). Shown in the
/// sidebar as who's "here" in a chat. Rooms (voice / Watch Party) use voice states instead.
static VIEWING: once_cell::sync::Lazy<dashmap::DashMap<u64, (String, String)>> = once_cell::sync::Lazy::new(Default::default);

/// Has this person got this space open on some device right now?
pub fn has_open(uid: &str, cid: &str) -> bool {
    VIEWING.iter().any(|e| e.value().0 == uid && e.value().1 == cid)
}

/// Everyone shown as reading each chat (hidden and invisible people are left out).
fn viewers_json(uid_filter: impl Fn(&str) -> bool) -> Vec<serde_json::Value> {
    let mut seen = std::collections::BTreeSet::new();
    VIEWING
        .iter()
        .filter(|e| uid_filter(&e.value().0))
        .filter_map(|e| {
            let (u, c) = e.value().clone();
            seen.insert((u.clone(), c.clone())).then(|| json!({ "user_id": u, "channel_id": c }))
        })
        .collect()
}

/// The reading list, only for chats this person can see.
async fn visible_viewers(state: &Shared, me: &str) -> Vec<serde_json::Value> {
    let mut out = vec![];
    let mut ok_cache: std::collections::HashMap<String, bool> = Default::default();
    for v in viewers_json(shown_reading) {
        let c = v["channel_id"].as_str().unwrap_or_default().to_string();
        let ok = match ok_cache.get(&c) {
            Some(b) => *b,
            None => {
                let b = match crate::models::load_channel(&state.db, &c).await {
                    Ok(ch) => crate::perms::require_channel(&state.db, &ch, me, crate::perms::VIEW).await.is_ok(),
                    Err(_) => false,
                };
                ok_cache.insert(c.clone(), b);
                b
            }
        };
        if ok {
            out.push(v);
        }
    }
    out
}

/// Chat is live, so "Hide what I'm doing" doesn't hide you there (no lurking in ambush).
/// Invisible people (who look offline) aren't listed.
fn shown_reading(uid: &str) -> bool {
    STATUSES.get(uid).map(|s| s.as_str() != "invisible").unwrap_or(true)
}

/// Tell the people who can see a chat who is reading it now.
async fn announce_viewers(state: &Shared, cid: &str) {
    let Ok(ch) = crate::models::load_channel(&state.db, cid).await else { return };
    let users: Vec<String> = {
        let mut v: Vec<String> = VIEWING.iter().filter(|e| e.value().1 == cid && shown_reading(&e.value().0)).map(|e| e.value().0.clone()).collect();
        v.sort();
        v.dedup();
        v
    };
    state.emit_channel(&ch, "VIEWERS_UPDATE", &json!({ "channel_id": cid, "user_ids": users })).await;
}

/// A connection opened a chat (or closed it: None).
async fn set_viewing(state: &Shared, conn_id: u64, uid: &str, cid: Option<String>) {
    let before = VIEWING.get(&conn_id).map(|e| e.value().1.clone());
    if before == cid {
        return;
    }
    match &cid {
        Some(c) => {
            VIEWING.insert(conn_id, (uid.to_string(), c.clone()));
        }
        None => {
            VIEWING.remove(&conn_id);
        }
    }
    for c in [before, cid].into_iter().flatten() {
        announce_viewers(state, &c).await;
    }
}

/// Someone's status changed: refresh the chats they're reading (they may now be hidden).
async fn refresh_viewing_of(state: &Shared, uid: &str) {
    let chats: Vec<String> = VIEWING.iter().filter(|e| e.value().0 == uid).map(|e| e.value().1.clone()).collect();
    for c in chats {
        announce_viewers(state, &c).await;
    }
}

/// People who've turned on "Hide what I'm doing".
pub static HIDDEN: once_cell::sync::Lazy<dashmap::DashSet<String>> = once_cell::sync::Lazy::new(Default::default);

fn hidden(uid: &str) -> bool {
    HIDDEN.contains(uid)
}

/// What others see as someone's status (invisible shows as offline).
fn shown_status(state: &Shared, uid: &str) -> String {
    let s = status_of(state, uid);
    if s == "invisible" { "offline".into() } else { s }
}

/// The status and "hide what I'm doing" saved on the account, loaded the first time it's needed.
async fn load_status(state: &Shared, uid: &str) {
    if STATUSES.contains_key(uid) {
        return;
    }
    let r: Option<(String, bool)> = sqlx::query_as("SELECT status, hide_activity FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    let (st, hide) = r.unwrap_or_else(|| ("online".into(), false));
    STATUSES.insert(uid.to_string(), st);
    if hide {
        HIDDEN.insert(uid.to_string());
    }
}

/// What others see right now: offline when nothing of theirs is shown (only a ringing phone).
fn visible_status(state: &Shared, uid: &str) -> String {
    if state.hub.shown(uid) { shown_status(state, uid) } else { "offline".into() }
}

async fn session(state: Shared, auth: AuthUser, sock: WebSocket, quiet: bool, peer: Option<std::net::IpAddr>) {
    let (mut sink, mut stream) = sock.split();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();

    // Register before taking the READY snapshot: anything that happens while READY is
    // being built (someone else coming online, joining voice...) is queued on `tx` and
    // delivered right after it. Registering afterwards lost those events, which is why
    // people could be missing from lists after everyone reconnected at once (restarts).
    let worker_tx = tx.clone();
    load_status(&state, &auth.id).await;
    let shown_before = state.hub.shown(&auth.id);
    let (conn_id, _first) = state.hub.register(&auth.id, tx);
    // real-time game frames for this connection (binary messages)
    let rtq = state.hub.register_bin(&auth.id, conn_id);
    if quiet {
        state.hub.set_quiet(conn_id, true);
    }
    if !quiet && !shown_before {
        // (an invisible person coming online stays "offline" to everyone)
        let status = shown_status(&state, &auth.id);
        state.emit_related(&auth.id, "PRESENCE_UPDATE", &json!({ "user_id": auth.id, "status": status, "hidden": hidden(&auth.id) })).await;
    }
    let ready = match ready_payload(&state, &auth).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("ready failed: {e:#}");
            let _ = sink.close().await;
            if state.hub.unregister(&auth.id, conn_id) {
                state.emit_related(&auth.id, "PRESENCE_UPDATE", &json!({ "user_id": auth.id, "status": "offline" })).await;
            }
            return;
        }
    };
    if sink.send(WsMsg::Text(json!({ "t": "READY", "d": ready }).to_string().into())).await.is_err() {
        if state.hub.unregister(&auth.id, conn_id) {
            state.emit_related(&auth.id, "PRESENCE_UPDATE", &json!({ "user_id": auth.id, "status": "offline" })).await;
        }
        return;
    }
    // an alarm still ringing rings on this device too
    crate::api::alarms::on_ready(&state, &auth.id).await;
    // back within a game lobby's grace period
    crate::games::lobby::on_online(&state, &auth.id).await;

    let mut last_seen = Instant::now();
    let mut ping = tokio::time::interval(Duration::from_secs(25));
    let mut rtt_ping = tokio::time::interval(Duration::from_millis(crate::games::rt::RTT_PING_MS));
    rtt_ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut stopping = SHUTDOWN.subscribe();
    loop {
        tokio::select! {
            _ = async { let _ = stopping.wait_for(|s| *s).await; } => {
                let retry = shutdown_turn().await;
                let _ = sink.send(WsMsg::Text(json!({ "t": "RESTARTING", "d": { "retry_in_ms": retry } }).to_string().into())).await;
                let _ = sink.send(WsMsg::Close(Some(axum::extract::ws::CloseFrame { code: 1012, reason: "restarting".into() }))).await;
                break;
            },
            out = rx.recv() => match out {
                Some(text) if text == crate::state::KICK => { let _ = sink.close().await; break }
                Some(text) => if sink.send(WsMsg::Text(text.into())).await.is_err() { break },
                None => break, // kicked
            },
            _ = rtq.notify.notified() => {
                // a real-time game's frames and messages: what's waiting now, in order (newer
                // unreliable ones replace older ones only while this socket is backed up).
                // Text events queued before them go first (a game's start before its snaps).
                let mut failed = false;
                let mut gone = false;
                loop {
                    match rx.try_recv() {
                        Ok(text) if text == crate::state::KICK => { gone = true; break }
                        Ok(text) => if sink.send(WsMsg::Text(text.into())).await.is_err() { failed = true; break },
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                        Err(_) => { gone = true; break }
                    }
                }
                if failed || gone { break; }
                for item in rtq.take() {
                    let r = match item {
                        crate::state::RtItem::Bin(b) => sink.send(WsMsg::Binary(b)).await,
                        crate::state::RtItem::Text(t) => sink.send(WsMsg::Text(t.into())).await,
                    };
                    if r.is_err() { failed = true; break; }
                }
                if failed { break; }
            },
            inc = stream.next() => match inc {
                Some(Ok(WsMsg::Text(t))) => {
                    last_seen = Instant::now();
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        match v["op"].as_str() {
                            Some("ping") => { let _ = sink.send(WsMsg::Text(json!({"t":"PONG"}).to_string().into())).await; }
                            Some("presence") => {
                                // status (saved on the account, so every device agrees) and/or
                                // "hide what I'm doing"
                                let mut changed = false;
                                if let Some(st) = v["status"].as_str().filter(|s| ["online", "idle", "dnd", "invisible"].contains(s)) {
                                    STATUSES.insert(auth.id.clone(), st.to_string());
                                    let _ = sqlx::query("UPDATE users SET status = ? WHERE id = ?").bind(st).bind(&auth.id).execute(&state.db).await;
                                    changed = true;
                                }
                                if let Some(h) = v["hide_activity"].as_bool() {
                                    if h { HIDDEN.insert(auth.id.clone()); } else { HIDDEN.remove(&auth.id); }
                                    let _ = sqlx::query("UPDATE users SET hide_activity = ? WHERE id = ?").bind(h).bind(&auth.id).execute(&state.db).await;
                                    changed = true;
                                }
                                if changed {
                                    refresh_viewing_of(&state, &auth.id).await;
                                    if status_of(&state, &auth.id) == "invisible" || hidden(&auth.id) {
                                        set_game(&state, &auth.id, None).await;
                                    }
                                    let shown = visible_status(&state, &auth.id);
                                    state.emit_related(&auth.id, "PRESENCE_UPDATE", &json!({ "user_id": auth.id, "status": shown, "hidden": hidden(&auth.id) })).await;
                                    // the person's other devices pick up the change too
                                    state.hub.send_user(&auth.id, "MY_STATUS", &json!({ "status": status_of(&state, &auth.id), "hide_activity": hidden(&auth.id) }));
                                }
                            }
                            Some("awake") => {
                                // the person is really using this device now (answered, or
                                // opened the app themselves): show them online
                                if state.hub.is_quiet(conn_id) {
                                    let before = state.hub.shown(&auth.id);
                                    state.hub.set_quiet(conn_id, false);
                                    if !before {
                                        let status = shown_status(&state, &auth.id);
                                        state.emit_related(&auth.id, "PRESENCE_UPDATE", &json!({ "user_id": auth.id, "status": status, "game": game_of(&auth.id), "hidden": hidden(&auth.id) })).await;
                                    }
                                }
                            }
                            Some("viewing") => {
                                // the chat this device has open (and is looking at), or null;
                                // a phone that's only ringing isn't "reading" anything
                                let cid = if state.hub.is_quiet(conn_id) { None } else { v["channel_id"].as_str().map(str::to_string) };
                                let ok = match &cid {
                                    Some(c) => match crate::models::load_channel(&state.db, c).await {
                                        // chat spaces, rooms (voice, Watch) whose chat you can be in without talking,
                                        // and app lobbies (who is on a lobby is what keeps it open)
                                        Ok(ch) => ((ch.guild_id.is_some() && ["text", "voice", "watch", "forum", "stage"].contains(&ch.kind.as_str())) || ch.kind == crate::apps::lobbies::KIND) && crate::perms::require_channel(&state.db, &ch, &auth.id, crate::perms::VIEW).await.is_ok(),
                                        Err(_) => false,
                                    },
                                    None => true,
                                };
                                if ok {
                                    set_viewing(&state, conn_id, &auth.id, cid).await;
                                }
                            }
                            Some("activity") => {
                                let game: Option<String> = v["game"]
                                    .as_str()
                                    .map(|g| g.trim().chars().filter(|c| !c.is_control()).take(80).collect::<String>())
                                    .filter(|g| !g.is_empty());
                                // invisible people don't announce what they're playing either
                                let game = if status_of(&state, &auth.id) == "invisible" || hidden(&auth.id) { None } else { game };
                                let game = game.filter(|g| crate::restrict::links_ok(&auth.id, &[g]).is_ok());
                                set_game(&state, &auth.id, game).await;
                            }
                            Some("worker_register") => {
                                if crate::bot::worker_eligible(&state, &auth.id).await {
                                    state.bot.workers.insert(conn_id, crate::bot::Worker {
                                        user_id: auth.id.clone(),
                                        tx: worker_tx.clone(),
                                        gpu: v["gpu"].as_str().unwrap_or("GPU").chars().take(80).collect(),
                                        vram_mb: v["vram_mb"].as_i64().unwrap_or(0),
                                        model: v["model"].as_str().unwrap_or("").chars().take(120).collect(),
                                        active: 0,
                                        available: v["available"].as_bool().unwrap_or(true),
                                        reason: v["reason"].as_str().unwrap_or("").chars().take(80).collect(),
                                        images: v["images"].as_bool().unwrap_or(false),
                                    });
                                    let _ = sink.send(WsMsg::Text(json!({"t":"WORKER_ACCEPTED","d":{}}).to_string().into())).await;
                                    tracing::info!("GPU worker online: {} ({})", auth.id, v["gpu"]);
                                } else {
                                    let policy = crate::bot::gpu_policy(&state).await;
                                    let _ = sink.send(WsMsg::Text(json!({"t":"WORKER_REJECTED","d":{"reason": crate::bot::rejection_reason(&policy)}}).to_string().into())).await;
                                }
                            }
                            Some("worker_unregister") => crate::bot::worker_gone(&state, conn_id),
                            Some("worker_status") => {
                                if let Some(mut w) = state.bot.workers.get_mut(&conn_id) {
                                    w.available = v["available"].as_bool().unwrap_or(false);
                                    w.reason = v["reason"].as_str().unwrap_or("").chars().take(80).collect();
                                    if let Some(b) = v["images"].as_bool() {
                                        w.images = b;
                                    }
                                }
                            }
                            // a real-time game's input and messages (llamble-rt/1), never through the lobby calls
                            Some("game_rt") => crate::games::rt::from_app(&state, &auth, &v).await,
                            // player-hosted games (games/hostlink.rs): this app can host (or
                            // connect direct), a line from the server it runs, that server
                            // stopped, a direct link up or down, a player's direct link lost,
                            // and a coordinated game's relayed message
                            Some("game_host_ready") if crate::restrict::of(&auth.id).map(|r| !r.limits.host_lobbies).unwrap_or(false) => {}
                            Some("game_host_ready") => crate::games::hostlink::ready(&auth.id, conn_id, worker_tx.clone(), &v, peer),
                            Some("game_host_gone") => crate::games::hostlink::gone(conn_id),
                            Some("game_host_line") => crate::games::hostlink::line(&auth.id, conn_id, &v),
                            Some("game_host_exit") => crate::games::hostlink::exit(&auth.id, conn_id, &v),
                            Some("game_host_direct") => crate::games::hostlink::direct(&state, &auth.id, conn_id, &v),
                            Some("game_link_lost") => crate::games::hostlink::link_lost(&state, &auth.id, &v),
                            Some("game_coord") => crate::games::hostlink::coord(&state, &auth.id, &v),
                            // a space type's people (town.rs): opened it, moved, closed it
                            Some("town") => crate::town::from_app(&state, &auth, conn_id, &v).await,
                            Some("job_chunk") | Some("job_tools") | Some("job_done") | Some("job_error") => crate::bot::job_event(&state, conn_id, &v),
                            _ => {}
                        }
                    }
                }
                Some(Ok(WsMsg::Binary(b))) => {
                    // a real-time game's frame (llamble-rt/1 binary)
                    last_seen = Instant::now();
                    crate::games::rt::from_app_bin(&state, &auth, &b).await;
                }
                Some(Ok(WsMsg::Pong(p))) => {
                    last_seen = Instant::now();
                    // our round-trip ping for a member in a real-time game
                    if p.len() == 12 && &p[..4] == b"llrt" {
                        let sent = i64::from_le_bytes(p[4..12].try_into().unwrap_or([0; 8]));
                        crate::games::rt::set_rtt(&auth.id, crate::error::now_ms() - sent);
                    }
                }
                Some(Ok(WsMsg::Ping(_))) => last_seen = Instant::now(),
                Some(Ok(WsMsg::Close(_))) | None | Some(Err(_)) => break,
            },
            _ = rtt_ping.tick() => {
                // members in a real-time match: a ping every couple of seconds for the round trip
                // (browsers answer pings by themselves, so games need nothing for it)
                if crate::games::rt::in_match(&auth.id) {
                    let mut p = b"llrt".to_vec();
                    p.extend_from_slice(&crate::error::now_ms().to_le_bytes());
                    if sink.send(WsMsg::Ping(p.into())).await.is_err() { break; }
                }
            }
            _ = ping.tick() => {
                if last_seen.elapsed() > Duration::from_secs(90) { break; }
                if sink.send(WsMsg::Ping(Vec::new().into())).await.is_err() { break; }
            }
        }
    }

    crate::bot::worker_gone(&state, conn_id);
    crate::games::hostlink::gone(conn_id);
    crate::town::leave(&state, &auth.id, conn_id);
    set_viewing(&state, conn_id, &auth.id, None).await;
    let was_shown = state.hub.shown(&auth.id);
    let last = state.hub.unregister(&auth.id, conn_id);
    if last {
        // in a game lobby: their seat and slot are kept for the grace period
        crate::games::lobby::on_offline(&state, &auth.id).await;
    }
    if was_shown && !last && !state.hub.shown(&auth.id) {
        // only a ringing phone is left: they look offline
        state.emit_related(&auth.id, "PRESENCE_UPDATE", &json!({ "user_id": auth.id, "status": "offline" })).await;
    }
    if last {
        // grace period so a quick reconnect doesn't flap presence / drop voice
        let st = state.clone();
        let uid = auth.id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(8)).await;
            if !st.hub.shown(&uid) {
                set_game(&st, &uid, None).await;
                st.emit_related(&uid, "PRESENCE_UPDATE", &json!({ "user_id": uid, "status": "offline" })).await;
            }
            if !st.hub.is_online(&uid) {
                // The chat connection says nothing about the call: a phone in another app can lose
                // it while the call (a separate connection to the voice server) carries on. Who's
                // in a call is decided by the voice server alone (voice::watch_calls); only a
                // server without one falls back to the chat connection.
                if !crate::voice_server::enabled(&st) {
                    crate::api::voice::leave_voice(&st, &uid).await;
                }
            }
        });
    }
}
