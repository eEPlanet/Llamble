//! Voice/video/screen share. Media flows through a self-hosted LiveKit SFU; this server
//! authorizes joins (mints short-lived LiveKit tokens) and tracks who is in which channel.
use crate::error::{ApiResult, AppError};
use crate::models::{get_user, load_channel};
use crate::perms::{self, require_channel};
use crate::state::{channel_audience, AuthUser, Shared, VoiceState};
use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

/// How long a voice room token from `join` works.
const TOKEN_S: i64 = 6 * 3600;

async fn mint_livekit_token(state: &Shared, room: &str, identity: &str, name: &str, sources: &[&str]) -> ApiResult<String> {
    let t = mint_token_ttl(state, room, identity, name, sources, TOKEN_S).await?;
    TOKENS.entry(identity.to_string()).or_default().insert(room.to_string(), crate::error::now_ms());
    BARRED.remove(&(identity.to_string(), room.to_string()));
    Ok(t)
}

/// The voice rooms each person got a token for, and when (it works for TOKEN_S).
static TOKENS: once_cell::sync::Lazy<dashmap::DashMap<String, std::collections::HashMap<String, i64>>> = once_cell::sync::Lazy::new(Default::default);
/// People taken out of a room who may still hold a working token for it: (person, room) ->
/// until when. The voice watcher puts them out again if they come back with it.
static BARRED: once_cell::sync::Lazy<dashmap::DashMap<(String, String), i64>> = once_cell::sync::Lazy::new(Default::default);

/// Kicked, banned or left a server (`guild`), or their account is gone (None): out of that
/// server's voice rooms right away, on the voice server too, and kept out even with a token
/// they still hold. Their own app hears they're out ("You were removed from the voice room").
pub async fn remove_from_voice(state: &Shared, user_id: &str, guild: Option<&str>) {
    let now = crate::error::now_ms();
    let in_guild: Option<std::collections::HashSet<String>> = match guild {
        Some(g) => Some(sqlx::query_scalar::<_, String>("SELECT id FROM channels WHERE guild_id = ?").bind(g).fetch_all(&state.db).await.unwrap_or_default().into_iter().collect()),
        None => None,
    };
    let counts = |room: &str| in_guild.as_ref().map(|s| s.contains(room)).unwrap_or(true);
    let mut rooms: Vec<String> = TOKENS
        .get(user_id)
        .map(|t| t.iter().filter(|(r, at)| now - **at < TOKEN_S * 1000 && counts(r)).map(|(r, _)| r.clone()).collect())
        .unwrap_or_default();
    let current = state.hub.voice.get(user_id).map(|v| (v.channel_id.clone(), v.guild_id.clone()));
    if let Some((room, gid)) = current {
        if guild.is_none() || gid.as_deref() == guild {
            leave_voice(state, user_id).await;
            state.hub.send_user(user_id, "VOICE_STATE_UPDATE", &json!({ "user_id": user_id, "channel_id": null, "guild_id": gid }));
            if !rooms.contains(&room) {
                rooms.push(room);
            }
        }
    }
    for room in rooms {
        let at = TOKENS.get(user_id).and_then(|t| t.get(&room).copied()).unwrap_or(now);
        BARRED.insert((user_id.to_string(), room.clone()), at + TOKEN_S * 1000);
        if let Some(mut t) = TOKENS.get_mut(user_id) {
            t.remove(&room);
        }
        let (st, u) = (state.clone(), user_id.to_string());
        tokio::spawn(async move {
            remove_participant(&st, &room, &u).await;
        });
    }
}

/// The voice watcher's part: anyone barred from a room who is back in it on the voice server
/// (with an old token) is put out again; bars end when the tokens would have.
async fn sweep_barred(state: &Shared) {
    let now = crate::error::now_ms();
    BARRED.retain(|_, until| *until > now);
    let bars: Vec<(String, String)> = BARRED.iter().map(|e| e.key().clone()).collect();
    let mut by_room: std::collections::HashMap<String, Vec<String>> = Default::default();
    for (u, room) in bars {
        // came back the proper way (a new token from join): not barred any more
        if state.hub.voice.get(&u).map(|v| v.channel_id == room).unwrap_or(false) {
            continue;
        }
        by_room.entry(room).or_default().push(u);
    }
    for (room, users) in by_room {
        let Some(present) = room_identities(state, &room).await else { continue };
        for u in users.into_iter().filter(|u| present.contains(u)) {
            tracing::info!("{u} came back into voice room {room} after being removed: out again");
            remove_participant(state, &room, &u).await;
        }
    }
}

/// A voice server token good for `ttl_s` seconds (to join; the voice server refreshes it while
/// connected). Game voice rooms use short ones, so an old token can't get anyone back in.
pub async fn mint_token_ttl(state: &Shared, room: &str, identity: &str, name: &str, sources: &[&str], ttl_s: i64) -> ApiResult<String> {
    mint_token_grants(state, room, identity, name, sources, ttl_s, true).await
}

/// A token for a room that only lets you listen: nothing may be sent into it (no tracks, no
/// data). Game voice gives these to players who are out of a match.
pub async fn mint_listen_token(state: &Shared, room: &str, identity: &str, name: &str, ttl_s: i64) -> ApiResult<String> {
    mint_token_grants(state, room, identity, name, &[], ttl_s, false).await
}

async fn mint_token_grants(state: &Shared, room: &str, identity: &str, name: &str, sources: &[&str], ttl_s: i64, data: bool) -> ApiResult<String> {
    let (key, secret) = crate::voice_server::credentials(state).await.ok_or_else(|| AppError::bad("voice not configured"))?;
    let now = chrono_now();
    let claims = json!({
        "iss": key,
        "sub": identity,
        "name": name,
        "nbf": now - 10,
        "exp": now + ttl_s,
        "video": {
            "room": room,
            "roomJoin": true,
            "canSubscribe": true,
            "canPublish": !sources.is_empty(),
            "canPublishData": data,
            // allowed everything (talk + video): no list, which also lets through tracks of
            // no particular kind, like a show's music player; otherwise only what's allowed
            "canPublishSources": if sources.len() >= 4 { &[][..] } else { sources },
        }
    });
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &claims,
        &jsonwebtoken::EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| anyhow::anyhow!(e).into())
}

fn chrono_now() -> i64 {
    crate::error::now_ms() / 1000
}

pub async fn broadcast_voice(state: &Shared, channel_id: &str, payload: Value) {
    if let Ok(ch) = load_channel(&state.db, channel_id).await {
        let mut ids = channel_audience(&state.db, &ch).await;
        ids.extend(call_guests(channel_id).into_iter().filter(|g| !ids.contains(g)).collect::<Vec<_>>());
        state.hub.send_users(&ids, "VOICE_STATE_UPDATE", &payload);
    }
}

pub async fn leave_voice(state: &Shared, user_id: &str) {
    if let Some((_, vs)) = state.hub.voice.remove(user_id) {
        ring_on_leave(state, &vs.channel_id, user_id).await;
        // last one out: Llamble forgets what was said in this call
        let empty = !state.hub.voice.iter().any(|v| v.channel_id == vs.channel_id);
        if empty {
            crate::voicebot::forget_channel(&vs.channel_id);
        }
        broadcast_voice(state, &vs.channel_id, json!({ "user_id": user_id, "channel_id": null, "guild_id": vs.guild_id })).await;
        crate::api::watch::left_room(state, &vs.channel_id, user_id).await;
        crate::api::stage::left_room(state, &vs.channel_id, user_id).await;
        // a lobby's call: their game voice follows (and they're out of voice for its people)
        crate::games::voice::resync_user(state, user_id);
        // "Move this call to the lobby" ends with the call, so calling back is a normal call
        // (spawned: a lobby action can be what's ending the call)
        let (st, u, c) = (state.clone(), user_id.to_string(), vs.channel_id.clone());
        tokio::spawn(async move { crate::games::lobby::left_call(&st, &u, &c).await });
        // the call is over: people added to it can't come back in, and anyone who tapped
        // Answer and is still connecting is told it ended (they'd only find an empty call)
        if empty {
            call_emptied(state, &vs.channel_id, user_id).await;
        }
    }
}

pub async fn join(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    crate::kids::check_quiet(&state, &auth.id).await?;
    if !crate::voice_server::enabled(&state) {
        return Err(AppError::bad("voice isn't available on this server"));
    }
    crate::settings::learn_lan_ip(&state, &headers).await;
    // the built-in voice server may still be (re)starting, e.g. right after the server
    // learned its address or after an update: give it a moment instead of failing the call
    crate::voice_server::wait_ready(&state, std::time::Duration::from_secs(12)).await;
    let ch = load_channel(&state.db, &cid).await?;
    let app_lobby = ch.kind == crate::apps::lobbies::KIND && crate::apps::lobbies::voice_ok(&state, &ch.id).await;
    if !(ch.kind == "voice" || ch.kind == "dm" || ch.kind == "party" || ch.kind == "watch" || ch.kind == "stage" || app_lobby) {
        return Err(AppError::bad("that isn't a voice room"));
    }
    if ch.kind == "watch" && crate::features::kind_off("watch").is_none() {
        crate::api::watch::kid_may_join(&state, &auth).await?;
    }
    // someone added to a DM or party call joins with talk + video, without seeing the chat
    let guest = ch.guild_id.is_none() && is_guest(&cid, &auth.id);
    // a locked room: only people already in it, and staff who can lock spaces, get in
    let already = state.hub.voice.get(&auth.id).map(|v| v.channel_id == cid).unwrap_or(false);
    let p = if guest {
        perms::SPEAK | perms::VIDEO
    } else {
        let p = perms::channel_perms(&state.db, &ch, &auth.id).await?;
        if p & perms::VIEW == 0 {
            return Err(perms::refusal(&state.db, &ch, &auth.id, perms::CONNECT, AppError::not_found()).await);
        }
        if !already && !perms::open_to(&ch, p) {
            return Err(AppError::forbidden_msg("This space is locked right now."));
        }
        if p & perms::CONNECT == 0 {
            return Err(perms::refusal(&state.db, &ch, &auth.id, perms::CONNECT, AppError::forbidden()).await);
        }
        p
    };
    // a Watch Party already playing: late joiners come in with their mic held (no barging in)
    let held = ch.kind == "watch" && p & perms::SPEAK != 0 && crate::api::watch::hold_on_join(&state, &cid, &auth.id, p).await;
    if ch.kind == "stage" && !guest {
        crate::api::stage::may_join(&state, &cid, &auth.id, p).await?;
    }
    let mut sources = vec![];
    if ch.kind == "stage" {
        // a show: only the people on stage send anything; the audience watches
        sources = crate::api::stage::sources_for(&state, &cid, &auth.id, p).await;
    } else if p & perms::SPEAK != 0 && !held {
        sources.push("microphone");
    }
    if ch.kind == "stage" {
    } else if ch.kind == "watch" {
        // a Watch Party: talk, plus a video file streamed from your device (sent as a
        // "screen share" track; the app offers no real screen sharing or camera here)
        if p & perms::VIDEO != 0 && state.s().watch_device_stream {
            sources.extend(["screen_share", "screen_share_audio"]);
        }
    } else if p & perms::VIDEO != 0 {
        sources.extend(["camera", "screen_share", "screen_share_audio"]);
    }
    // a restricted member: camera and screen sharing are separate switches, and a guest in a
    // call has no permissions to go by
    if guest && crate::restrict::of(&auth.id).map(|r| r.limits.voice == "off").unwrap_or(false) {
        return Err(AppError::forbidden_msg("Voice rooms are turned off for your account."));
    }
    crate::restrict::dm_open(&state, &ch, &auth.id).await?;
    let sources = crate::features::sources(&ch.kind, crate::restrict::sources(&auth.id, sources));
    let user = get_user(&state.db, &auth.id).await?;
    let token = mint_livekit_token(&state, &cid, &auth.id, &user.display_name, &sources).await?;
    JOINED.insert(auth.id.clone(), (cid.clone(), sources.iter().map(|s| s.to_string()).collect()));

    // moving between channels: announce leave from the old one
    if let Some(old) = state.hub.voice.get(&auth.id).map(|v| v.channel_id.clone()) {
        if old != cid {
            leave_voice(&state, &auth.id).await;
        }
    }
    let vs = VoiceState {
        user_id: auth.id.clone(),
        channel_id: cid.clone(),
        guild_id: ch.guild_id.clone(),
        muted: p & perms::SPEAK == 0 || held || (ch.kind == "stage" && !sources.contains(&"microphone")),
        deafened: false,
        video: false,
        screen: false,
        friends_only: false,
    };
    state.hub.voice.insert(auth.id.clone(), vs.clone());
    broadcast_voice(&state, &cid, serde_json::to_value(&vs).unwrap()).await;
    // one voice at a time: in a voice room, out of a lobby's own voice
    crate::games::voice::joined_call(&state, &auth.id, &cid);
    ring_on_join(&state, &cid, &auth.id).await;
    if ch.kind == "watch" {
        // a movie that stopped when everyone left carries on for whoever comes back
        crate::api::watch::someone_came_back(&state, &cid).await;
    }
    let url = crate::voice_server::client_url(&state, &headers).await;
    let (can_speak, can_video) = if ch.kind == "stage" { (sources.contains(&"microphone"), sources.contains(&"camera")) } else { (p & perms::SPEAK != 0 && !held, p & perms::VIDEO != 0) };
    let limits = crate::restrict::of(&auth.id);
    let can_camera = can_video && crate::features::now().f.cameras && limits.as_ref().map(|r| r.limits.camera).unwrap_or(true);
    let can_screen = can_video && (crate::features::now().f.screens || ch.kind == "watch") && limits.as_ref().map(|r| r.limits.screen).unwrap_or(true);
    Ok(Json(json!({ "url": url, "token": token, "room": cid, "can_speak": can_speak, "held": held, "can_video": can_video, "can_camera": can_camera, "can_screen": can_screen })))
}

pub async fn leave(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    leave_voice(&state, &auth.id).await;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct VoiceUpdate {
    pub muted: Option<bool>,
    pub deafened: Option<bool>,
    pub video: Option<bool>,
    pub screen: Option<bool>,
    pub friends_only: Option<bool>,
}

pub async fn update(State(state): State<Shared>, auth: AuthUser, Json(req): Json<VoiceUpdate>) -> ApiResult<Json<Value>> {
    let vs = {
        let mut e = state.hub.voice.get_mut(&auth.id).ok_or_else(|| AppError::bad("not in voice"))?;
        if let Some(v) = req.muted { e.muted = v; }
        if let Some(v) = req.deafened { e.deafened = v; }
        let f = crate::features::now().f;
        if let Some(v) = req.video { e.video = v && f.cameras; }
        if let Some(v) = req.screen { e.screen = v && f.screens; }
        if let Some(v) = req.friends_only { e.friends_only = v; }
        e.clone()
    };
    broadcast_voice(&state, &vs.channel_id, serde_json::to_value(&vs).unwrap()).await;
    Ok(Json(serde_json::to_value(&vs).unwrap()))
}

// ---------------------------------------------------------------- ringing
//
// Calling someone (a DM, or a party) rings their devices like a phone until one of these:
// - they answer (tap Answer, or join)  -> stops ringing on their other devices. The tap counts
//                                         the moment it reaches the server, before their call
//                                         connects; a tap that arrives after the ring ended is
//                                         a missed call for them (the server decides which came first)
// - they decline                       -> the caller is told
// - the caller hangs up first          -> "missed call" in the chat
// - nobody answers in RING_SECS        -> "missed call" in the chat
// One ring per channel at a time; everyone still being rung is in `waiting`.

const RING_SECS: u64 = 30;

struct Ring {
    id: u64,
    from: String,
    waiting: Vec<String>,
    /// people added to a call already going: no "missed call" note in a chat they can't see
    added: bool,
    /// tapped Answer (their call may still be connecting): the ring isn't "missed" anymore
    answered: Vec<String>,
}

/// Answers counted lately (channel, person) -> when: the same answer can come twice (the phone's
/// notification sends it at once, then the app when it opens) and is still a yes.
static ANSWERED: once_cell::sync::Lazy<dashmap::DashMap<(String, String), std::time::Instant>> = once_cell::sync::Lazy::new(Default::default);
/// tapped Answer, not joined yet: (channel, person) -> that answer's number. Joining clears it.
static CONNECTING: once_cell::sync::Lazy<dashmap::DashMap<(String, String), u64>> = once_cell::sync::Lazy::new(Default::default);
static ANSWER_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// after tapping Answer, how long the call has to really connect before the caller is told
/// they didn't make it (and can leave a voicemail)
const SHOW_UP_SECS: u64 = 20;

static RINGS: once_cell::sync::Lazy<dashmap::DashMap<String, Ring>> = once_cell::sync::Lazy::new(Default::default);
static RING_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Deserialize, Default)]
pub struct RingReq {
    /// an urgent call: rings through Do Not Disturb with the alarm sound, marked URGENT
    #[serde(default)]
    pub urgent: bool,
}

/// For DMs and parties: ring the other people in it.
pub async fn ring(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, body: Option<Json<RingReq>>) -> ApiResult<Json<Value>> {
    let urgent = body.map(|b| b.0.urgent).unwrap_or(false);
    let ch = load_channel(&state.db, &cid).await?;
    if ch.kind != "dm" && ch.kind != "party" {
        return Err(AppError::bad("only DMs and parties can ring"));
    }
    require_channel(&state.db, &ch, &auth.id, perms::CONNECT).await?;
    crate::restrict::dm_open(&state, &ch, &auth.id).await?;
    // already in the call don't need ringing
    let in_call: Vec<String> = state.hub.voice.iter().filter(|v| v.channel_id == cid).map(|v| v.user_id.clone()).collect();
    let mut others: Vec<String> = channel_audience(&state.db, &ch).await.into_iter().filter(|u| u != &auth.id && !in_call.contains(u)).collect();
    // nobody rings someone who's blocked them (or whom they've blocked)
    let mut open = vec![];
    for u in others.drain(..) {
        // (nor someone whose voice calls are turned off)
        let voice_off = crate::restrict::of(&u).map(|r| r.limits.voice == "off").unwrap_or(false);
        if !voice_off && !crate::api::safety::blocked_either(&state, &auth.id, &u).await {
            open.push(u);
        }
    }
    let others = open;
    if others.is_empty() {
        return Ok(Json(json!({ "ok": true, "ringing": 0 })));
    }
    // only ring people something of theirs can hear: an open Llamble, or their phone's listener.
    // Nobody reachable: say so straight away (and leave a "missed call") instead of ringing nothing.
    let (ids, unreachable): (Vec<String>, Vec<String>) = others.into_iter().partition(|u| state.hub.reachable(u));
    if ids.is_empty() {
        missed_call_note(&state, &cid, &auth.id).await;
        return Ok(Json(json!({ "ok": true, "ringing": 0, "unreachable": unreachable })));
    }
    let id = RING_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    RINGS.insert(cid.clone(), Ring { id, from: auth.id.clone(), waiting: ids.clone(), added: false, answered: vec![] });
    // a new call here: earlier answers in this chat are about calls that are over
    ANSWERED.retain(|(c, _), _| c != &cid);
    let caller = get_user(&state.db, &auth.id).await.map(|u| u.display_name).unwrap_or_else(|_| "Someone".into());
    let place = if ch.kind == "party" { Some(ch.name.clone()) } else { None };
    for u in &ids {
        // silenced: nothing rings for them, and it ends as a missed call. The caller isn't told
        let Some(through) = crate::silence::alert(&state, &ch, &auth.id, u, urgent, false).await else { continue };
        state.hub.send_user(u, "CALL_RING", &json!({ "channel_id": cid, "from": auth.id, "ring_id": id, "seconds": RING_SECS, "party": place, "urgent": urgent }));
        crate::pushes::call(u, &cid, id, &caller, place.as_deref(), &auth.id, false, urgent, through);
    }
    // nobody answered in time
    let (st, c) = (state.clone(), cid.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(RING_SECS)).await;
        if RINGS.get(&c).map(|r| r.id == id).unwrap_or(false) {
            end_ring(&st, &c, "missed").await;
        }
    });
    Ok(Json(json!({ "ok": true, "ringing": ids.len(), "ring_id": id, "unreachable": unreachable })))
}

/// The whole ring is over: stop it everywhere, and leave a "missed call" when nobody picked up.
async fn end_ring(state: &Shared, cid: &str, reason: &str) {
    let Some((_, r)) = RINGS.remove(cid) else { return };
    // someone already tapped Answer: the call is on, it isn't missed
    let reason = if reason == "missed" && !r.answered.is_empty() { "answered" } else { reason };
    let mut all = r.waiting.clone();
    all.push(r.from.clone());
    state.hub.send_users(&all, "CALL_RING_END", &json!({ "channel_id": cid, "ring_id": r.id, "reason": reason }));
    for u in &r.waiting {
        crate::pushes::call_end(u, cid, r.id);
    }
    if (reason == "missed" || reason == "cancelled") && !r.added {
        missed_call_note(state, cid, &r.from).await;
    }
}

/// Calls were turned off (or DMs, or parties): what's ringing there stops, everywhere, and
/// nothing is left in a chat nobody can open.
pub async fn rings_off(state: &Shared) {
    let ringing: Vec<String> = RINGS.iter().map(|r| r.key().clone()).collect();
    for cid in ringing {
        let from = RINGS.get(&cid).map(|r| r.from.clone()).unwrap_or_default();
        let open = match load_channel(&state.db, &cid).await {
            Ok(ch) => perms::channel_perms(&state.db, &ch, &from).await.unwrap_or(0) & perms::CONNECT != 0,
            Err(_) => false,
        };
        if !open {
            end_ring(state, &cid, "off").await;
        }
    }
}

/// Cameras or screen sharing were turned on or off: what someone in a room may send follows,
/// and nobody is shown with a camera that's gone.
pub async fn refresh_video(state: &Shared, ch: &crate::models::Channel, uid: &str, p: i64) {
    let f = crate::features::now().f;
    if ch.kind == "stage" {
        crate::api::stage::refresh_sources(state, ch, uid).await;
    } else {
        let mut want = vec![];
        if p & perms::SPEAK != 0 {
            want.push("microphone");
        }
        if p & perms::VIDEO != 0 {
            want.extend(["camera", "screen_share", "screen_share_audio"]);
        }
        let want = crate::features::sources(&ch.kind, crate::restrict::sources(uid, want));
        JOINED.insert(uid.to_string(), (ch.id.clone(), want.iter().map(|s| s.to_string()).collect()));
        set_sources(state, &ch.id, uid, &want).await;
    }
    let changed = {
        let Some(mut v) = state.hub.voice.get_mut(uid) else { return };
        let was = (v.video, v.screen);
        v.video &= f.cameras;
        v.screen &= f.screens;
        (was != (v.video, v.screen)).then(|| v.clone())
    };
    if let Some(vs) = changed {
        broadcast_voice(state, &ch.id, serde_json::to_value(&vs).unwrap()).await;
    }
}

/// "📞 Missed call" in the chat, from the caller, so the other person sees it later.
/// (the bell knows it by this: pushes.rs)
pub const MISSED: &str = "📞 Missed call";
async fn missed_call_note(state: &Shared, cid: &str, from: &str) {
    let who = AuthUser { id: from.to_string(), is_admin: false, is_master: false, is_kid: false, token_hash: String::new() };
    let req = crate::api::messages::CreateMsg { content: MISSED.into(), reply_to: None, attachments: vec![], nonce: None, effect: None, shared_from: None, voice: None, ..Default::default() };
    let _ = crate::api::messages::create_message(State(state.clone()), who, Path(cid.to_string()), axum::http::HeaderMap::new(), Json(req)).await;
}

/// Someone stopped being rung (answered or declined). Ends the ring when nobody is left.
async fn stop_ringing_one(state: &Shared, cid: &str, user: &str, reason: &str) {
    let (rid, from, left) = {
        let Some(mut r) = RINGS.get_mut(cid) else { return };
        if !r.waiting.iter().any(|u| u == user) {
            return;
        }
        r.waiting.retain(|u| u != user);
        (r.id, r.from.clone(), r.waiting.len())
    };
    // their other devices stop ringing
    state.hub.send_users(&[user.to_string()], "CALL_RING_END", &json!({ "channel_id": cid, "ring_id": rid, "reason": reason }));
    crate::pushes::call_end(user, cid, rid);
    if reason == "declined" {
        state.hub.send_users(&[from.clone()], "CALL_DECLINED", &json!({ "channel_id": cid, "by": user }));
    }
    if left == 0 {
        // everyone answered or declined: nothing more to ring (no missed-call note)
        let ended = RINGS.remove_if(cid, |_, r| r.id == rid).is_some();
        if ended {
            let reason = if reason == "answered" { "answered" } else { "declined" };
            state.hub.send_users(&[from], "CALL_RING_END", &json!({ "channel_id": cid, "ring_id": rid, "reason": reason }));
        }
    }
}

#[derive(Deserialize)]
pub struct RingAnswer {
    /// "declined" (someone being rung) or "cancelled" (the caller hung up before an answer)
    pub reason: String,
}

pub async fn ring_end(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(req): Json<RingAnswer>) -> ApiResult<Json<Value>> {
    let from = RINGS.get(&cid).map(|r| r.from.clone());
    match (req.reason.as_str(), from) {
        ("cancelled", Some(f)) if f == auth.id => end_ring(&state, &cid, "cancelled").await,
        ("declined", Some(_)) => stop_ringing_one(&state, &cid, &auth.id, "declined").await,
        _ => {}
    }
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/channels/{cid}/ring/answer: tapped Answer. Counts right away, before the call
/// connects. `answered: false` means the ring was already over (a missed call for them).
pub async fn ring_answer(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>) -> ApiResult<Json<Value>> {
    let key = (cid.clone(), auth.id.clone());
    ANSWERED.retain(|_, t| t.elapsed().as_secs() < 60);
    // decided here, one at a time with the ring's own timer: whichever comes first wins
    let caller = {
        let ringing = RINGS.get_mut(&cid);
        match ringing {
            Some(mut r) if r.waiting.iter().any(|u| u == &auth.id) => {
                r.answered.push(auth.id.clone());
                r.from.clone()
            }
            // not being rung now: yes only if it's the same answer arriving again (the phone's
            // notification sent it, then the app) and someone is still in the call to answer;
            // otherwise the call already ended (the caller hung up, or nobody answered in time)
            _ => {
                let someone = state.hub.voice.iter().any(|v| v.channel_id == cid && v.user_id != auth.id);
                return Ok(Json(json!({ "answered": ANSWERED.contains_key(&key) && someone })));
            }
        }
    };
    ANSWERED.insert(key.clone(), std::time::Instant::now());
    let n = ANSWER_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    CONNECTING.insert(key.clone(), n);
    stop_ringing_one(&state, &cid, &auth.id, "answered").await;
    // their call has a little while to really connect; if it never does (they never joined),
    // the caller is told. Joining and leaving again in that time isn't "never connected".
    let (st, c, who) = (state.clone(), cid.clone(), auth.id.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(SHOW_UP_SECS)).await;
        if CONNECTING.remove_if(&key, |_, v| *v == n).is_some() {
            st.hub.send_users(&[caller.clone()], "CALL_NO_SHOW", &json!({ "channel_id": c, "by": who }));
            // tapped Answer but never got in: a missed call for them, unless the call happened
            // anyway (someone else in a party picked up)
            let others = st.hub.voice.iter().any(|v| v.channel_id == c && v.user_id != caller);
            if !others {
                missed_call_note(&st, &c, &caller).await;
            }
        }
    });
    Ok(Json(json!({ "answered": true })))
}

/// The last person left a DM or party call while someone who tapped Answer was still connecting
/// (a slow phone; the caller gave up on "Answered, connecting…"): the call is over for them too.
/// Their apps hear CALL_RING_END "cancelled" and show a missed call instead of an empty call.
async fn call_emptied(state: &Shared, cid: &str, last: &str) {
    ANSWERED.retain(|(c, _), _| c != cid);
    let late: Vec<String> = CONNECTING.iter().filter(|e| e.key().0 == cid).map(|e| e.key().1.clone()).collect();
    if late.is_empty() {
        return;
    }
    for u in &late {
        CONNECTING.remove(&(cid.to_string(), u.clone()));
    }
    state.hub.send_users(&late, "CALL_RING_END", &json!({ "channel_id": cid, "ring_id": 0, "reason": "cancelled" }));
    for u in &late {
        crate::pushes::call_end(u, cid, 0);
    }
    // they never got in: a missed call (the no-show timer that would have left it is cleared above)
    missed_call_note(state, cid, last).await;
}

/// Joining a call answers its ring; the caller leaving before anyone answers cancels it.
async fn ring_on_join(state: &Shared, cid: &str, user: &str) {
    CONNECTING.remove(&(cid.to_string(), user.to_string()));
    stop_ringing_one(state, cid, user, "answered").await;
}
async fn ring_on_leave(state: &Shared, cid: &str, user: &str) {
    let is_caller = RINGS.get(cid).map(|r| r.from == user).unwrap_or(false);
    let alone = !state.hub.voice.iter().any(|v| v.channel_id == cid && v.user_id != user);
    if is_caller && alone {
        end_ring(state, cid, "cancelled").await;
    }
}

// ---------------------------------------------------------------- adding people to a call
//
// Adding someone to a call (DM or party) makes a new party: everyone in the call plus who was
// added, with its own fresh chat, named after the people in it. The call moves there (CALL_MOVED)
// and the added people are rung. The party is "unsaved": when the call ends everyone is asked to
// keep it (with a name) or delete it; anything written in its chat keeps it; if nobody keeps it,
// it's deleted a while after the call ends. Adding someone to an unsaved call party just adds
// them to it. The DM or party the call started in is never changed.

/// nobody's on a call in this unsaved party since (ms); deleted after UNSAVED_GRACE
static CALL_PARTY_EMPTY: once_cell::sync::Lazy<dashmap::DashMap<String, i64>> = once_cell::sync::Lazy::new(Default::default);
const UNSAVED_GRACE_MS: i64 = 15 * 60_000;

pub fn call_guests(_cid: &str) -> Vec<String> {
    vec![]
}
fn is_guest(_cid: &str, _uid: &str) -> bool {
    false
}

#[derive(Deserialize)]
pub struct AddToCall {
    pub user_ids: Vec<String>,
}

pub async fn add_to_call(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(req): Json<AddToCall>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    if ch.guild_id.is_some() || (ch.kind != "dm" && ch.kind != "party") {
        return Err(AppError::bad("people can only be added to DM and party calls"));
    }
    if !state.hub.voice.get(&auth.id).map(|v| v.channel_id == cid).unwrap_or(false) {
        return Err(AppError::bad("join the call first"));
    }
    if req.user_ids.is_empty() || req.user_ids.len() > 10 {
        return Err(AppError::bad("add 1 to 10 people at a time"));
    }
    // the call moves to a party of its own, so there have to be parties
    if let Some(why) = crate::features::kind_off("party") {
        return Err(AppError::forbidden_msg(why));
    }
    let members = channel_audience(&state.db, &ch).await;
    let in_call: Vec<String> = state.hub.voice.iter().filter(|v| v.channel_id == cid).map(|v| v.user_id.clone()).collect();
    let mut added = vec![];
    for u in req.user_ids {
        if u == auth.id || in_call.contains(&u) || added.contains(&u) {
            continue;
        }
        if !members.contains(&u) && !crate::api::social::is_friend(&state, &auth.id, &u).await {
            return Err(AppError::bad("you can only add your friends to a call"));
        }
        if crate::api::safety::blocked_either(&state, &auth.id, &u).await {
            return Err(AppError::bad("you can't add this person to a call"));
        }
        crate::restrict::party_with(&auth.id, &u, &members)?;
        crate::restrict::party_with(&auth.id, &u, &in_call)?;
        crate::restrict::party_with(&auth.id, &u, &added)?;
        added.push(u);
    }
    if added.is_empty() {
        return Ok(Json(json!({ "ok": true, "ringing": 0, "party_id": cid })));
    }
    let unsaved: bool = ch.kind == "party" && sqlx::query_scalar("SELECT unsaved FROM channels WHERE id = ?").bind(&cid).fetch_one(&state.db).await.unwrap_or(false);
    let pid = if unsaved {
        // already the call's own party: they just join it
        for u in &added {
            sqlx::query("INSERT OR IGNORE INTO dm_members (channel_id, user_id) VALUES (?,?)").bind(&cid).bind(u).execute(&state.db).await?;
        }
        let all: Vec<String> = sqlx::query_scalar("SELECT user_id FROM dm_members WHERE channel_id = ?").bind(&cid).fetch_all(&state.db).await?;
        let v = crate::api::messages::dm_payload(&state, &cid).await?;
        state.hub.send_users(&added, "CHANNEL_CREATE", &v);
        state.hub.send_users(&all, "CHANNEL_UPDATE", &v);
        cid.clone()
    } else {
        // a new party: everyone on the call (in a DM, both of you even if they're still being
        // rung) plus who was added
        let mut people: Vec<String> = vec![auth.id.clone()];
        let base: Vec<String> = if ch.kind == "dm" { members.clone() } else { in_call.clone() };
        for u in base.iter().chain(added.iter()) {
            if !people.contains(u) {
                people.push(u.clone());
            }
        }
        let name = crate::api::social::default_party_name(&state, "", &people).await;
        let id = crate::error::new_id();
        sqlx::query("INSERT INTO channels (id, guild_id, kind, name, owner_id, created_at, unsaved) VALUES (?, NULL, 'party', ?, ?, ?, 1)").bind(&id).bind(&name).bind(&auth.id).bind(crate::error::now_ms()).execute(&state.db).await?;
        for u in &people {
            sqlx::query("INSERT INTO dm_members (channel_id, user_id) VALUES (?,?)").bind(&id).bind(u).execute(&state.db).await?;
        }
        let v = crate::api::messages::dm_payload(&state, &id).await?;
        state.hub.send_users(&people, "CHANNEL_CREATE", &v);
        // everyone on the call goes over to it
        state.hub.send_users(&in_call, "CALL_MOVED", &json!({ "from": cid, "to": id }));
        id
    };
    // ring the added people in the party (those who can be reached)
    let (added, unreachable): (Vec<String>, Vec<String>) = added.into_iter().partition(|u| state.hub.reachable(u));
    if added.is_empty() {
        return Ok(Json(json!({ "ok": true, "ringing": 0, "party_id": pid, "unreachable": unreachable })));
    }
    let ring_id = {
        let mut e = RINGS.entry(pid.clone()).or_insert_with(|| Ring { id: RING_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed), from: auth.id.clone(), waiting: vec![], added: true, answered: vec![] });
        for u in &added {
            if !e.waiting.contains(u) {
                e.waiting.push(u.clone());
            }
        }
        e.id
    };
    let caller = get_user(&state.db, &auth.id).await.map(|u| u.display_name).unwrap_or_else(|_| "Someone".into());
    let place: String = sqlx::query_scalar("SELECT name FROM channels WHERE id = ?").bind(&pid).fetch_one(&state.db).await.unwrap_or_default();
    let party = load_channel(&state.db, &pid).await?;
    for u in &added {
        let Some(through) = crate::silence::alert(&state, &party, &auth.id, u, false, false).await else { continue };
        state.hub.send_users(&[u.clone()], "CALL_RING", &json!({ "channel_id": pid, "from": auth.id, "ring_id": ring_id, "seconds": RING_SECS, "party": place, "with": in_call }));
        crate::pushes::call(u, &pid, ring_id, &caller, Some(&place), &auth.id, false, false, through);
    }
    let (st, c) = (state.clone(), pid.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(RING_SECS)).await;
        if RINGS.get(&c).map(|r| r.id == ring_id).unwrap_or(false) {
            end_ring(&st, &c, "missed").await;
        }
    });
    Ok(Json(json!({ "ok": true, "ringing": added.len(), "ring_id": ring_id, "party_id": pid, "unreachable": unreachable })))
}

/// Unsaved call parties nobody has been on a call in for a while are deleted (nobody kept them
/// and nothing was written in them).
pub async fn sweep_call_parties(state: &Shared) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM channels WHERE kind = 'party' AND unsaved = 1").fetch_all(&state.db).await.unwrap_or_default();
    let now = crate::error::now_ms();
    for id in ids {
        if state.hub.voice.iter().any(|v| v.channel_id == id) || RINGS.contains_key(&id) {
            CALL_PARTY_EMPTY.remove(&id);
            continue;
        }
        let since = *CALL_PARTY_EMPTY.entry(id.clone()).or_insert(now);
        if now - since >= UNSAVED_GRACE_MS {
            CALL_PARTY_EMPTY.remove(&id);
            tracing::info!("call party {id} was never kept: deleting it");
            crate::api::social::drop_party(state, &id).await;
        }
    }
}

#[derive(serde::Deserialize)]
pub struct LockReq {
    pub locked: bool,
}

/// POST /api/channels/{cid}/lock {locked} — staff lock a room on the fly: nobody new comes in.
pub async fn lock(State(state): State<Shared>, auth: AuthUser, Path(cid): Path<String>, Json(req): Json<LockReq>) -> ApiResult<Json<Value>> {
    let ch = load_channel(&state.db, &cid).await?;
    if ch.guild_id.is_none() || ch.kind == "category" {
        return Err(AppError::bad("only a server's spaces can be locked"));
    }
    let p = perms::channel_perms(&state.db, &ch, &auth.id).await?;
    if p & (perms::LOCK_SPACES | perms::MANAGE_CHANNELS) == 0 {
        return Err(AppError::forbidden_msg("you can't lock this space"));
    }
    sqlx::query("UPDATE channels SET locked = ? WHERE id = ?").bind(req.locked).bind(&cid).execute(&state.db).await?;
    let ch = load_channel(&state.db, &cid).await?;
    state.emit_space(&ch, "CHANNEL_UPDATE", &ch).await;
    crate::stafflog::Line::by(&auth.id, "spaces", if req.locked { "Locked the space {space}" } else { "Unlocked the space {space}" }).space(&ch).save(&state).await;
    Ok(Json(serde_json::to_value(&ch).unwrap()))
}

/// What each person could send when they joined their call: (room, sources). Team voice turns
/// a player's call off for a game and gives this back afterwards.
pub static JOINED: once_cell::sync::Lazy<dashmap::DashMap<String, (String, Vec<String>)>> = once_cell::sync::Lazy::new(Default::default);

/// Change what someone in a room may send, live (e.g. give a held Watch Party guest their mic).
pub async fn set_sources(state: &Shared, room: &str, identity: &str, sources: &[&str]) -> bool {
    let kind: String = match sources.iter().any(|s| *s != "microphone") {
        true => sqlx::query_scalar("SELECT kind FROM channels WHERE id = ?").bind(room).fetch_optional(&state.db).await.ok().flatten().unwrap_or_default(),
        false => String::new(),
    };
    let sources = crate::features::sources(&kind, crate::restrict::sources(identity, sources.to_vec()));
    let srcs: Vec<String> = sources.iter().map(|s| s.to_uppercase()).collect();
    update_permission(state, room, identity, json!({ "canSubscribe": true, "canPublish": !srcs.is_empty(), "canPublishData": true, "canPublishSources": srcs })).await
}

/// An admin token for one room (the voice server's room service).
async fn admin_token(state: &Shared, room: &str) -> Option<String> {
    let (key, secret) = crate::voice_server::credentials(state).await?;
    let now = chrono_now();
    let claims = json!({ "iss": key, "nbf": now - 10, "exp": now + 60, "video": { "room": room, "roomAdmin": true, "roomList": true } });
    jsonwebtoken::encode(&jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256), &claims, &jsonwebtoken::EncodingKey::from_secret(secret.as_bytes())).ok()
}

/// Take someone out of a voice server room (game voice: they're no longer allowed in it).
pub async fn remove_participant(state: &Shared, room: &str, identity: &str) -> bool {
    let Some(token) = admin_token(state, room).await else { return false };
    let url = format!("{}/twirp/livekit.RoomService/RemoveParticipant", crate::voice_server::internal_url(state).await);
    matches!(reqwest::Client::new().post(url).bearer_auth(token).json(&json!({ "room": room, "identity": identity })).timeout(std::time::Duration::from_secs(5)).send().await, Ok(r) if r.status().is_success())
}

/// Everyone in a voice server room, as the voice server describes them (identity, permission).
pub async fn room_participants(state: &Shared, room: &str) -> Option<Vec<Value>> {
    let token = admin_token(state, room).await?;
    let url = format!("{}/twirp/livekit.RoomService/ListParticipants", crate::voice_server::internal_url(state).await);
    let r = reqwest::Client::new().post(url).bearer_auth(token).json(&json!({ "room": room })).timeout(std::time::Duration::from_secs(5)).send().await.ok()?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Some(vec![]);
    }
    if !r.status().is_success() {
        return None;
    }
    let v: Value = r.json().await.ok()?;
    Some(v["participants"].as_array().cloned().unwrap_or_default())
}

/// Set someone's permission in a room, live (what they may receive and send).
pub async fn update_permission(state: &Shared, room: &str, identity: &str, permission: Value) -> bool {
    let Some(token) = admin_token(state, room).await else { return false };
    let url = format!("{}/twirp/livekit.RoomService/UpdateParticipant", crate::voice_server::internal_url(state).await);
    let body = json!({ "room": room, "identity": identity, "permission": permission });
    match reqwest::Client::new().post(url).bearer_auth(token).json(&body).timeout(std::time::Duration::from_secs(5)).send().await {
        Ok(r) if r.status().is_success() => true,
        Ok(r) => {
            tracing::warn!("voice server refused to change {identity}'s permissions: {}", r.status());
            false
        }
        Err(e) => {
            tracing::warn!("couldn't reach the voice server to change {identity}'s permissions: {e}");
            false
        }
    }
}

// ---------------------------------------------------------------- who's really in a call
//
// You're in a call until you hang up or your app really leaves the voice server. Every 15 s
// the voice server is asked who's in each room; someone listed here but gone from the room for
// 30 s straight (app killed, phone lost signal for good) is taken out. If the voice server
// can't be asked, nobody is taken out.

static MISSING: once_cell::sync::Lazy<dashmap::DashMap<String, i64>> = once_cell::sync::Lazy::new(Default::default);

async fn room_identities(state: &Shared, room: &str) -> Option<Vec<String>> {
    let (key, secret) = crate::voice_server::credentials(state).await?;
    let now = chrono_now();
    let claims = json!({ "iss": key, "nbf": now - 10, "exp": now + 60, "video": { "room": room, "roomAdmin": true, "roomList": true } });
    let token = jsonwebtoken::encode(&jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256), &claims, &jsonwebtoken::EncodingKey::from_secret(secret.as_bytes())).ok()?;
    let url = format!("{}/twirp/livekit.RoomService/ListParticipants", crate::voice_server::internal_url(state).await);
    let r = reqwest::Client::new().post(url).bearer_auth(token).json(&json!({ "room": room })).timeout(std::time::Duration::from_secs(5)).send().await.ok()?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Some(vec![]); // no such room: nobody's in it
    }
    if !r.status().is_success() {
        return None;
    }
    let v: Value = r.json().await.ok()?;
    Some(v["participants"].as_array().map(|a| a.iter().filter_map(|p| p["identity"].as_str().map(String::from)).collect()).unwrap_or_default())
}

pub fn watch_calls(state: Shared) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            sweep_call_parties(&state).await;
            if !crate::voice_server::enabled(&state) {
                continue;
            }
            sweep_barred(&state).await;
            let mut rooms: std::collections::HashMap<String, Vec<String>> = Default::default();
            for v in state.hub.voice.iter() {
                rooms.entry(v.channel_id.clone()).or_default().push(v.user_id.clone());
            }
            let now = crate::error::now_ms();
            for (room, users) in rooms {
                let Some(present) = room_identities(&state, &room).await else { continue };
                for u in users {
                    if present.contains(&u) {
                        MISSING.remove(&u);
                        continue;
                    }
                    let since = *MISSING.entry(u.clone()).or_insert(now);
                    if now - since >= 30_000 {
                        MISSING.remove(&u);
                        if state.hub.voice.get(&u).map(|v| v.channel_id == room).unwrap_or(false) {
                            tracing::info!("{u} left the voice server: taking them out of the call");
                            leave_voice(&state, &u).await;
                        }
                    }
                }
            }
        }
    });
}
