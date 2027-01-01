//! What this whole instance offers: the Master Admin turns things off here (Settings → Features)
//! and they are gone for everyone, the Master Admin included. DMs, parties, calls, Walkie, voice rooms,
//! shows, Watch Parties, games, voice in game lobbies, apps, cameras and screen sharing.
//!
//! Off means refused, not only hidden: the permission check every space, DM and party goes
//! through (`mask_channel`, called from perms.rs) says no, and requests that aren't about one
//! chat are stopped by `gate`. Nothing is deleted: turned on again, it's all back.
//!
//! What stays whatever is off: text chat in servers, friends, blocking, reporting, help, and
//! the text chat of game lobbies while games are on.
//!
//! Games and Watch Parties keep the settings they always had (`games_enabled`, `watch_party`);
//! the rest is `ServerSettings::features`. Everything starts on, so an update changes nothing.
//! Games and apps come from the Llamble Store: without the instance's Llamble account linked,
//! both are off whatever their switches say (Bran, Dec 30).
//!
//! This is the instance's own word and goes before anything narrower: server roles, and the
//! limits of restricted members (restrict.rs), can't turn on what's off here.
use crate::error::{ApiResult, AppError};
use crate::models::Channel;
use crate::perms;
use crate::settings::ServerSettings;
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::http::Method;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

/// The switches kept with the server's settings. A field missing from what's saved is on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Features {
    /// chats between two people (the AI's own chat is one)
    pub dms: bool,
    /// with DMs off: kids and their parents can still message each other (never call)
    pub dms_parents: bool,
    pub parties: bool,
    /// ringing and talking in a DM or party, and voicemail
    pub calls: bool,
    /// hold to talk in a DM or party, and it plays out loud on their side (walkie.rs)
    pub walkie: bool,
    /// Voice & Video spaces in servers
    pub voice_rooms: bool,
    /// show spaces (a stage with an audience)
    pub shows: bool,
    /// a game lobby's own voice; its text chat is always there
    pub lobby_voice: bool,
    /// apps, app spaces, app lobbies and space types
    pub apps: bool,
    pub cameras: bool,
    pub screens: bool,
}

impl Default for Features {
    fn default() -> Self {
        Features { dms: true, dms_parents: true, parties: true, calls: true, walkie: true, voice_rooms: true, shows: true, lobby_voice: true, apps: true, cameras: true, screens: true }
    }
}

/// Everything that can be off, with the two that live in the older settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    pub f: Features,
    pub games: bool,
    pub watch: bool,
    /// this instance is linked to a Llamble account
    pub linked: bool,
}

impl Now {
    fn of(s: &ServerSettings) -> Now {
        Now { f: s.features, games: s.games_enabled, watch: s.watch_party, linked: LINKED.load(Ordering::Relaxed) }
    }
    /// Apps, app spaces, app lobbies and space types.
    pub fn apps(&self) -> bool {
        self.f.apps && self.linked
    }
    /// Calls happen in a DM or a party: with both off there is nowhere to call.
    pub fn calls(&self) -> bool {
        self.f.calls && (self.f.dms || self.f.parties)
    }
    /// Walkie too.
    pub fn walkie(&self) -> bool {
        self.f.walkie && (self.f.dms || self.f.parties)
    }
}

/// What's on right now. A copy of the settings, because permissions are checked in places that
/// only have the database.
static NOW: RwLock<Now> = RwLock::new(Now {
    f: Features { dms: true, dms_parents: true, parties: true, calls: true, walkie: true, voice_rooms: true, shows: true, lobby_voice: true, apps: true, cameras: true, screens: true },
    games: true,
    watch: true,
    linked: true,
});

static LINKED: AtomicBool = AtomicBool::new(true);

/// The Llamble account was linked or unlinked (games/store.rs), or this is what was saved. It
/// counts from the next `learn`, so whoever is in an app then is taken out like any other change.
pub fn set_linked(on: bool) {
    LINKED.store(on, Ordering::Relaxed);
}

pub fn now() -> Now {
    *NOW.read().unwrap()
}

/// The settings were loaded or saved (settings.rs). Gives back what was on before.
pub fn learn(s: &ServerSettings) -> Now {
    std::mem::replace(&mut *NOW.write().unwrap(), Now::of(s))
}

pub const DMS: &str = "DMs are turned off on this instance.";
pub const PARTIES: &str = "Parties are turned off on this instance.";
pub const CALLS: &str = "Calls are turned off on this instance.";
pub const WALKIE: &str = "Walkie is turned off on this instance.";
pub const VOICE: &str = "Voice rooms are turned off on this instance.";
pub const SHOWS: &str = "Shows are turned off on this instance.";
pub const WATCH: &str = "Watch Parties are turned off on this instance.";
pub const GAMES: &str = "Games are turned off on this instance.";
pub const LOBBY_VOICE: &str = "Voice in game lobbies is turned off on this instance.";
pub const APPS: &str = "Apps are turned off on this instance.";
pub const APPS_LINK: &str = "Apps need this instance to be linked to a Llamble account.";

/// Why there are no apps, when there aren't.
fn no_apps(n: &Now) -> &'static str {
    if n.f.apps {
        APPS_LINK
    } else {
        APPS
    }
}

/// Why a kind of space (or DM, party) isn't there for anyone; None when it's on.
pub fn kind_off(kind: &str) -> Option<&'static str> {
    let n = now();
    let (on, why) = match kind {
        "dm" => (n.f.dms, DMS),
        "party" => (n.f.parties, PARTIES),
        "voice" => (n.f.voice_rooms, VOICE),
        "stage" => (n.f.shows, SHOWS),
        "watch" => (n.watch, WATCH),
        "game" => (n.games, GAMES),
        "app" | "space_type" | crate::apps::lobbies::KIND => (n.apps(), no_apps(&n)),
        _ => (true, ""),
    };
    (!on).then_some(why)
}

/// A kid's chat with their own parents, which stays open while DMs are off (if left on).
async fn family_dm(pool: &SqlitePool, cid: &str) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM guardians g JOIN dm_members k ON k.user_id = g.kid_id AND k.channel_id = ?1
         JOIN dm_members p ON p.user_id = g.guardian_id AND p.channel_id = ?1 LIMIT 1",
    )
    .bind(cid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .is_some()
}

/// Is this chat or space out of everyone's sight? The reason, or None when it's there.
pub async fn off(pool: &SqlitePool, ch: &Channel) -> Option<&'static str> {
    let why = kind_off(&ch.kind)?;
    if ch.kind == "dm" && now().f.dms_parents && family_dm(pool, &ch.id).await {
        return None;
    }
    Some(why)
}

/// Permissions in a space, DM or party, less what the instance has turned off.
pub async fn mask_channel(pool: &SqlitePool, ch: &Channel, p: i64) -> i64 {
    if p == 0 || off(pool, ch).await.is_some() {
        return 0;
    }
    let n = now();
    let mut p = p;
    if matches!(ch.kind.as_str(), "dm" | "party") && (!n.calls() || kind_off(&ch.kind).is_some()) {
        p &= !(perms::CONNECT | perms::SPEAK | perms::VIDEO);
    }
    // (a Watch Party has no cameras: "video" there is playing a file from your own device)
    if !n.f.cameras && !n.f.screens && ch.kind != "watch" {
        p &= !perms::VIDEO;
    }
    p
}

/// The words for a refusal that comes from here: `need` was asked of someone who would have had
/// it (`had`) if the instance hadn't turned it off.
pub async fn why(pool: &SqlitePool, ch: &Channel, had: i64, need: i64) -> Option<&'static str> {
    if had & perms::VIEW == 0 {
        return None; // (not theirs anyway: it doesn't exist, as far as they can tell)
    }
    if let Some(w) = off(pool, ch).await {
        return Some(w);
    }
    let left = mask_channel(pool, ch, had).await;
    (need & perms::CONNECT != 0 && had & perms::CONNECT != 0 && left & perms::CONNECT == 0).then_some(CALLS)
}

/// What may be sent into a voice room, out of `list`.
pub fn sources<'a>(kind: &str, list: Vec<&'a str>) -> Vec<&'a str> {
    let f = now().f;
    list.into_iter()
        .filter(|s| match *s {
            "camera" => f.cameras,
            x if x.starts_with("screen_share") => f.screens || kind == "watch",
            _ => true,
        })
        .collect()
}

/// Requests that aren't about one chat or space (those go through `mask_channel`). Admins can
/// still look after the apps that are installed while apps are off.
pub fn gate(method: &Method, path: &str, admin: bool) -> Option<&'static str> {
    let n = now();
    let path = path.trim_end_matches('/');
    let s: Vec<&str> = path.strip_prefix("/api/")?.split('/').collect();
    let at = |i: usize| s.get(i).copied().unwrap_or("");
    let last = s.last().copied().unwrap_or("");
    let when = |on: bool, why: &'static str| if on { None } else { Some(why) };
    match (at(0), at(1), at(2)) {
        ("bot", "dm", _) => when(n.f.dms, DMS),
        ("parties", ..) => when(n.f.parties, PARTIES),
        // (missed Walkie messages wait in Voicemail too; the list leaves out the kind that's off)
        ("voicemail", ..) if method != Method::DELETE => when(n.calls() || n.walkie(), CALLS),
        ("walkie", ..) if method != Method::GET => when(n.walkie(), WALKIE),
        ("own", ..) => when(n.apps(), no_apps(&n)),
        ("apps", ..) => {
            let using = matches!(at(1), "bookmarks" | "spaces" | "lobbies" | "devices") || matches!(at(2), "open" | "here" | "context" | "call" | "upload" | "places");
            when(n.apps() || (admin && !using) || last == "my-data" || at(2) == "my-data", no_apps(&n))
        }
        ("space-types", ..) => when(n.apps() || (admin && method != Method::POST), no_apps(&n)),
        ("guilds", _, "invite-party") => when(n.f.parties, PARTIES),
        _ => None,
    }
}

/// For the apps (sign-in, and CONFIG_UPDATE when it changes): what to leave out.
pub fn json() -> Value {
    let n = now();
    let mut v = json!(n.f);
    v["calls"] = json!(n.calls());
    v["apps"] = json!(n.apps());
    v["walkie"] = json!(crate::walkie::on());
    v
}

// ------------------------------------------------------------------ the Features page

fn master(auth: &AuthUser) -> ApiResult<()> {
    if auth.is_master {
        Ok(())
    } else {
        Err(AppError::forbidden_msg("Only the Master Admin turns features on or off"))
    }
}

/// How many people are in each thing right now, so turning it off comes with a warning.
async fn in_use(state: &Shared) -> Value {
    let rooms: Vec<String> = state.hub.voice.iter().map(|v| v.channel_id.clone()).collect();
    let (mut calls, mut dm_calls, mut party_calls, mut voice, mut shows, mut watch, mut apps) = (0, 0, 0, 0, 0, 0, 0);
    for r in rooms {
        let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM channels WHERE id = ?").bind(&r).fetch_optional(&state.db).await.ok().flatten();
        match kind.as_deref() {
            Some("dm") => (calls, dm_calls) = (calls + 1, dm_calls + 1),
            Some("party") => (calls, party_calls) = (calls + 1, party_calls + 1),
            Some("voice") => voice += 1,
            Some("stage") => shows += 1,
            Some("watch") => watch += 1,
            Some(_) => apps += 1,
            None => {}
        }
    }
    let cameras = state.hub.voice.iter().filter(|v| v.video).count();
    let screens = state.hub.voice.iter().filter(|v| v.screen).count();
    json!({
        "dms": dm_calls, "parties": party_calls, "calls": calls, "voice_rooms": voice, "shows": shows, "watch": watch, "apps": apps,
        "games": crate::games::lobby::people_in_lobbies().await, "lobby_voice": crate::games::voice::people(), "cameras": cameras, "screens": screens,
    })
}

/// Voicemail stays this long after Calls are switched off, then deletes itself.
pub const VOICEMAIL_DAYS: i64 = 30;

/// What there is to lose, said before Walkie or Calls are switched off.
async fn recordings(state: &Shared) -> Value {
    let count = |col: &'static str| async move {
        let sql = format!("SELECT COUNT(*) FROM voice_notes WHERE {col} = 1");
        sqlx::query_scalar::<_, i64>(&sql).fetch_one(&state.db).await.unwrap_or(0)
    };
    json!({ "walkie": count("walkie").await, "voicemail": count("voicemail").await, "walkie_hours": state.s().walkie_keep_hours, "voicemail_days": VOICEMAIL_DAYS })
}

/// Delete the voicemail of an instance whose Calls have been off for VOICEMAIL_DAYS.
pub async fn clean_up_voicemail(state: &Shared) -> usize {
    let s = state.s();
    if s.features.calls || s.calls_off_at == 0 || crate::error::now_ms() - s.calls_off_at < std::env::var("LLAMBLE_VOICEMAIL_KEEP_S").ok().and_then(|v| v.parse::<i64>().ok()).map(|v| v * 1000).unwrap_or(VOICEMAIL_DAYS * 86_400_000) {
        return 0;
    }
    let ids: Vec<String> = sqlx::query_scalar("SELECT message_id FROM voice_notes WHERE voicemail = 1 LIMIT 5000").fetch_all(&state.db).await.unwrap_or_default();
    for id in &ids {
        crate::api::messages::remove_message(state, id).await;
    }
    ids.len()
}

async fn page(state: &Shared) -> ApiResult<Value> {
    let s = state.s();
    let kids: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_kid = 1").fetch_one(&state.db).await?;
    // the switches as they were set (calls stays as chosen while DMs and parties are off)
    let mut on = json!(s.features);
    on["games"] = json!(s.games_enabled);
    on["watch"] = json!(s.watch_party);
    Ok(json!({
        "on": on,
        "games_linked": crate::games::store::linked(state).await.is_some(),
        "kids": kids > 0,
        "in_use": in_use(state).await,
        "recordings": recordings(state).await,
    }))
}

/// GET /api/admin/features
pub async fn get(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    master(&auth)?;
    Ok(Json(page(&state).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub dms: Option<bool>,
    pub dms_parents: Option<bool>,
    pub parties: Option<bool>,
    pub calls: Option<bool>,
    pub walkie: Option<bool>,
    pub voice_rooms: Option<bool>,
    pub shows: Option<bool>,
    pub watch: Option<bool>,
    pub games: Option<bool>,
    pub lobby_voice: Option<bool>,
    pub apps: Option<bool>,
    pub cameras: Option<bool>,
    pub screens: Option<bool>,
}

/// PUT /api/admin/features: only the switches named change.
pub async fn put(State(state): State<Shared>, auth: AuthUser, Json(r): Json<Change>) -> ApiResult<Json<Value>> {
    master(&auth)?;
    if r.games == Some(true) && !state.s().games_enabled && crate::games::store::linked(&state).await.is_none() {
        return Err(AppError::bad("Link this instance to your Llamble account first (Settings, Games)."));
    }
    let mut s = state.s();
    let before = json!(s);
    let had_calls = s.features.calls;
    let f = &mut s.features;
    for (to, v) in [
        (&mut f.dms, r.dms),
        (&mut f.dms_parents, r.dms_parents),
        (&mut f.parties, r.parties),
        (&mut f.calls, r.calls),
        (&mut f.walkie, r.walkie),
        (&mut f.voice_rooms, r.voice_rooms),
        (&mut f.shows, r.shows),
        (&mut f.lobby_voice, r.lobby_voice),
        (&mut f.apps, r.apps),
        (&mut f.cameras, r.cameras),
        (&mut f.screens, r.screens),
        (&mut s.watch_party, r.watch),
        (&mut s.games_enabled, r.games),
    ] {
        if let Some(v) = v {
            *to = v;
        }
    }
    if s.features.calls {
        s.calls_off_at = 0;
    } else if had_calls {
        s.calls_off_at = crate::error::now_ms();
    }
    crate::settings::save(&state, &s).await?;
    crate::stafflog::settings_changed(&state, &auth.id, &before, &json!(s)).await;
    Ok(Json(page(&state).await?))
}

/// Saved settings changed what's on (from the Features page, or the older Games and Watch Party
/// switches): whoever is in something that's off now is taken out, and every app is told.
pub async fn take_effect(state: &Shared, before: Now) {
    let n = now();
    if n == before {
        return;
    }
    // apps first: the page goes away before the room does, so nobody reads it as a lost call
    let online = crate::demo::without(state.hub.online_users());
    let s = state.s();
    let told = json!({ "features": json(), "games": { "on": s.games_enabled }, "watch": crate::settings::watch_json(&s, false), "walkie": { "on": crate::walkie::on(), "keep_hours": s.walkie_keep_hours } });
    state.hub.send_users(&online, "CONFIG_UPDATE", &told);
    let demo: Vec<String> = state.hub.online_users().into_iter().filter(|u| !online.contains(u)).collect();
    state.hub.send_users(&demo, "CONFIG_UPDATE", &json!({ "features": json(), "games": { "on": s.games_enabled }, "watch": crate::settings::watch_json(&s, true), "walkie": { "on": false, "keep_hours": s.walkie_keep_hours } }));
    crate::api::voice::rings_off(state).await;
    let rooms: Vec<(String, String)> = state.hub.voice.iter().map(|v| (v.user_id.clone(), v.channel_id.clone())).collect();
    for (uid, cid) in rooms {
        let Ok(ch) = crate::models::load_channel(&state.db, &cid).await else { continue };
        let p = perms::channel_perms(&state.db, &ch, &uid).await.unwrap_or(0);
        if p & perms::VIEW == 0 || p & perms::CONNECT == 0 {
            crate::api::voice::remove_from_voice(state, &uid, None).await;
        } else if (n.f.cameras, n.f.screens) != (before.f.cameras, before.f.screens) && ch.kind != "watch" {
            crate::api::voice::refresh_video(state, &ch, &uid, p).await;
        }
    }
    if before.apps() && !n.apps() {
        let st = state.clone();
        // (each program gets a few seconds to finish its writes)
        tokio::spawn(async move {
            crate::apps::runtime::stop_all().await;
            crate::apps::announce(&st).await;
        });
    }
    if before.apps() != n.apps() {
        crate::apps::announce(state).await;
        crate::apps::places::poke();
    }
    if before.games && !n.games {
        crate::games::lobby::close_all(state).await;
    }
    if !n.f.lobby_voice {
        crate::games::voice::all_out(state);
    }
    // a lobby's voice may be the call it started from: worked out again with what's on now
    crate::games::lobby::resync_voice(state).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_settings_without_a_switch_have_it_on() {
        let f: Features = serde_json::from_value(json!({ "dms": false })).unwrap();
        assert!(!f.dms && f.parties && f.calls && f.apps && f.dms_parents);
        assert_eq!(serde_json::from_value::<Features>(json!({})).unwrap(), Features::default());
    }

    #[test]
    fn calls_need_somewhere_to_call() {
        let f = Features::default();
        let n = |f: Features| Now { f, games: true, watch: true, linked: true };
        assert!(n(f).calls());
        assert!(n(Features { dms: false, ..f }).calls());
        assert!(!n(Features { dms: false, parties: false, ..f }).calls());
        assert!(!n(Features { calls: false, ..f }).calls());
        assert!(n(Features { calls: false, dms: false, ..f }).walkie());
        assert!(!n(Features { dms: false, parties: false, ..f }).walkie());
        assert!(!n(Features { walkie: false, ..f }).walkie());
        assert!(n(f).apps() && !n(Features { apps: false, ..f }).apps());
        assert!(!Now { linked: false, ..n(f) }.apps());
    }
}
