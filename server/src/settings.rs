//! Instance settings editable by admins from the app (stored in SQLite).
//! Environment variables only provide the first-boot defaults.
use crate::error::{ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServerSettings {
    /// the NAS's address on the home network (voice needs it); learned automatically
    pub lan_ip: Option<String>,
    pub max_upload_mb: u64,
    /// "admin" or "all"
    pub guild_create: String,
    pub unfurl_links: bool,
    pub bot_name: String,
    /// allow members to record calls on the server (used by show recording)
    pub allow_server_recording: bool,
    /// highest screen-share quality anyone may send: 720p30 … 2160p60, or native (their screen, up to 4K)
    pub max_share: String,
    /// highest camera quality: 360p | 720p | 1080p | 2160p
    pub max_camera: String,
    /// mic bitrate (kbps) for everyone who hasn't picked their own
    pub mic_default_kbps: u32,
    /// highest mic bitrate (kbps) anyone may send
    pub mic_max_kbps: u32,
    /// show Llamble news on Home (signed; checked every hour with a plain GET that sends nothing
    /// about this Llamble; the day's first check adds to the store's daily count of Llambles)
    pub llamble_news_enabled: bool,
    /// opt-in: once a day send the store this Llamble's version, how many members it has and
    /// how many matches each game had (never who, never anything said). Needs the store link.
    #[serde(default)]
    pub share_stats: bool,
    /// where the signed news file lives
    pub llamble_news_url: String,
    /// only accept the apps over HTTPS (the remote-access domain); plain HTTP gets told where
    /// to go instead. Never applies until HTTPS is actually working, nor to the NAS itself.
    #[serde(default)]
    pub require_https: bool,
    /// what this instance calls the people list: "Friends" (default), "Contacts", or its own word
    #[serde(default = "default_people_name")]
    pub people_name: String,
    /// who you can find when inviting people to a server: "connections" (your friends and
    /// people who share a server with you) or "everyone" on the instance. Kids never show
    /// up, except to their own parents.
    #[serde(default = "default_invite_search")]
    pub invite_search: String,
    /// any member (not kids) can send an "Invite to Llamble" link; off = admins only
    #[serde(default = "yes")]
    pub member_invites: bool,
    /// the Watch Party module: servers can add Watch Party spaces
    #[serde(default = "yes")]
    pub watch_party: bool,
    /// the instance's movie library (instance staff add movies; for self-hosted instances)
    #[serde(default = "yes")]
    pub watch_library: bool,
    /// members can stream a video file from their own device into a Watch Party
    #[serde(default = "yes")]
    pub watch_device_stream: bool,
    /// a Jellyfin server whose libraries Watch Parties can play (self-hosted)
    #[serde(default)]
    pub jellyfin_url: String,
    /// an API key made in Jellyfin's dashboard (stays on this server)
    #[serde(default)]
    pub jellyfin_key: String,
    /// which Jellyfin libraries are shared (their ids)
    #[serde(default)]
    pub jellyfin_libraries: Vec<String>,
    /// the Games module: installed games, lobbies, Home → Play (off until staff turn it on)
    #[serde(default)]
    pub games_enabled: bool,
    /// people the Master Admin names to help manage games (user ids)
    #[serde(default)]
    pub game_managers: Vec<String>,
    /// the Master Admin lets instance admins manage games (add games, turn games on or off,
    /// approve seat packs). Only the Master Admin links or unlinks the Llamble account.
    #[serde(default)]
    pub games_admins_manage: bool,
    /// the Master Admin lets the named game managers approve seat packs members lend
    #[serde(default)]
    pub games_managers_approve: bool,
    /// when a seat frees up, the next person in line joins automatically (off: they get an offer)
    #[serde(default = "yes")]
    pub game_waitlist_autojoin: bool,
    /// the highest game rating allowed here (e, e10, t, m, ao); Mature and up off by default
    #[serde(default = "default_max_rating")]
    pub games_max_rating: String,
    /// Game hosting on this Llamble: "llamble" (referees and game servers run here), "players"
    /// (none run here: every match is hosted on a player's PC, Llamble coordinates and relays)
    /// or "both" (Llamble chooses). Servers may pick a narrower setting (games::hosting).
    #[serde(default = "default_hosting")]
    pub games_hosting: String,
    /// player-hosted matches always go through the relay here (nobody connects direct)
    #[serde(default)]
    pub games_relay_only: bool,
    /// with "players": games that may still run on this Llamble ("package" or "package/game")
    #[serde(default)]
    pub games_hosting_exceptions: Vec<String>,
    /// new versions of installed games: "auto" (installed between matches, the default) or
    /// "ask" (managers see "Update available" and press Update)
    #[serde(default = "default_game_updates")]
    pub games_updates: String,
    /// where an open lobby may show (its reach): "here" (this Llamble), "sisters" (sister
    /// Llambles) and "network" (the stranger network). Only the ones listed are offered.
    #[serde(default = "default_lobby_reach")]
    pub games_lobby_reach: Vec<String>,
    /// a warm lobby (a game that starts its program when a lobby opens) stops keeping the game
    /// running after this many minutes with nobody pressing Start
    #[serde(default = "default_warm_minutes")]
    pub games_warm_minutes: u32,
    /// a lobby with no game going where nobody does anything (and nobody is on its voice) for
    /// this many minutes asks "Still here?" and then closes; 0: lobbies never close by themselves
    #[serde(default = "default_lobby_idle_minutes")]
    pub games_lobby_idle_minutes: u32,
    /// Walkie recordings nobody chose to keep delete themselves after this many hours
    #[serde(default = "default_walkie_keep_hours")]
    pub walkie_keep_hours: u32,
    /// when Calls were last switched off (ms; 0: they're on, or were off before this was
    /// noted). Voicemail goes VOICEMAIL_DAYS after that unless they come back on.
    #[serde(default)]
    pub calls_off_at: i64,
    /// legal hold: anything deleted (messages and their uploads, by anyone, for any reason)
    /// is hidden from everyone but kept for hold_days, readable only by the Master Admin.
    /// Off by default: deleted means gone.
    #[serde(default)]
    pub hold_deleted: bool,
    /// how long held posts are kept before they are erased for good
    #[serde(default = "default_hold_days")]
    pub hold_days: u32,
    /// Llamble Play: anyone may sign up with no invite. Off by default: only people with an
    /// invite from staff (testers) get in.
    #[serde(default)]
    pub play_signups_open: bool,
    /// what the whole instance has turned off (Settings, Features; see features.rs)
    #[serde(default)]
    pub features: crate::features::Features,
}

fn default_lobby_idle_minutes() -> u32 {
    15
}

fn default_walkie_keep_hours() -> u32 {
    72
}

fn default_hold_days() -> u32 {
    90
}

fn default_lobby_reach() -> Vec<String> {
    vec!["here".into()]
}

fn default_warm_minutes() -> u32 {
    10
}

fn default_game_updates() -> String {
    "auto".into()
}

fn default_hosting() -> String {
    "llamble".into()
}

fn default_max_rating() -> String {
    "t".into()
}

fn yes() -> bool {
    true
}

fn default_invite_search() -> String {
    "connections".into()
}

fn default_people_name() -> String {
    "Friends".into()
}

/// Opus bitrates offered in the apps (kbps).
pub const MIC_KBPS: [u32; 20] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 510];

impl ServerSettings {
    pub fn defaults(cfg: &crate::config::Config) -> Self {
        ServerSettings {
            lan_ip: None,
            max_upload_mb: cfg.max_upload_bytes / 1024 / 1024,
            guild_create: cfg.guild_create.clone(),
            unfurl_links: cfg.unfurl_links,
            bot_name: cfg.bot_name.clone(),
            allow_server_recording: false,
            max_share: "native".into(),
            max_camera: "2160p".into(),
            mic_default_kbps: 128,
            mic_max_kbps: 510,
            llamble_news_enabled: true,
            llamble_news_url: crate::api::news::default_url(),
            share_stats: false,
            require_https: false,
            people_name: default_people_name(),
            invite_search: default_invite_search(),
            member_invites: true,
            watch_party: true,
            watch_library: true,
            watch_device_stream: true,
            jellyfin_url: String::new(),
            jellyfin_key: String::new(),
            jellyfin_libraries: vec![],
            games_enabled: false,
            game_managers: vec![],
            games_admins_manage: false,
            games_managers_approve: false,
            game_waitlist_autojoin: true,
            games_max_rating: default_max_rating(),
            games_hosting: default_hosting(),
            games_relay_only: false,
            games_hosting_exceptions: vec![],
            games_updates: default_game_updates(),
            games_lobby_reach: default_lobby_reach(),
            games_warm_minutes: default_warm_minutes(),
            games_lobby_idle_minutes: default_lobby_idle_minutes(),
            walkie_keep_hours: default_walkie_keep_hours(),
            calls_off_at: 0,
            hold_deleted: false,
            hold_days: default_hold_days(),
            play_signups_open: false,
            features: Default::default(),
        }
    }
    pub fn max_upload_bytes(&self) -> u64 {
        self.max_upload_mb.max(1) * 1024 * 1024
    }
}

pub async fn load_into_cache(state: &Shared) {
    let mut s = ServerSettings::defaults(&state.cfg);
    if let Ok(Some(v)) = sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key = 'server'")
        .fetch_optional(&state.db)
        .await
    {
        if let Ok(saved) = serde_json::from_str::<Value>(&v) {
            // merge saved over defaults (tolerates fields added in later versions)
            let mut base = serde_json::to_value(&s).unwrap();
            if let (Some(b), Some(o)) = (base.as_object_mut(), saved.as_object()) {
                for (k, val) in o {
                    b.insert(k.clone(), val.clone());
                }
            }
            if let Ok(m) = serde_json::from_value(base) {
                s = m;
            }
        }
    }
    crate::walkie::keep_for(s.walkie_keep_hours);
    crate::features::set_linked(crate::games::store::linked(state).await.is_some());
    crate::features::learn(&s);
    *state.settings.write().unwrap() = s;
}

pub async fn save(state: &Shared, s: &ServerSettings) -> ApiResult<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('server', ?)")
        .bind(serde_json::to_string(s).unwrap())
        .execute(&state.db)
        .await?;
    crate::walkie::keep_for(s.walkie_keep_hours);
    *state.settings.write().unwrap() = s.clone();
    let before = crate::features::learn(s);
    crate::features::take_effect(state, before).await;
    Ok(())
}

/// Watch Parties, for the apps. A demo account sees none of the owner's movies.
pub fn watch_json(s: &ServerSettings, demo: bool) -> Value {
    let library = s.watch_library && !demo;
    json!({ "on": s.watch_party, "library": library, "device": s.watch_device_stream, "jellyfin": library && !s.jellyfin_url.is_empty() && !s.jellyfin_libraries.is_empty() })
}

pub async fn get(state: &Shared) -> ServerSettings {
    state.settings.read().unwrap().clone()
}

fn private_ipv4(host: &str) -> Option<String> {
    let ip: std::net::Ipv4Addr = host.split(':').next()?.parse().ok()?;
    (ip.is_private()).then(|| ip.to_string())
}

/// Learn the NAS's home-network IP from how clients reach it (e.g. Host: 192.168.1.20:8090).
pub async fn learn_lan_ip(state: &Shared, headers: &HeaderMap) {
    let Some(host) = headers.get("host").and_then(|h| h.to_str().ok()) else { return };
    let Some(ip) = private_ipv4(host) else { return };
    let cur = get(state).await;
    if cur.lan_ip.as_deref() == Some(ip.as_str()) || cur.lan_ip.is_some() {
        return;
    }
    let mut s = cur;
    s.lan_ip = Some(ip.clone());
    if save(state, &s).await.is_ok() {
        tracing::info!("learned home-network address {ip} (used for voice)");
        crate::voice_server::refresh(state.clone());
    }
}

pub async fn get_settings(State(state): State<Shared>, auth: AuthUser, headers: HeaderMap) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    learn_lan_ip(&state, &headers).await;
    Ok(Json(json!({
        "settings": get(&state).await,
        "voice": crate::voice_server::status_json(&state).await,
    })))
}

pub async fn put_settings(State(state): State<Shared>, auth: AuthUser, Json(req): Json<Value>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let mut cur = serde_json::to_value(get(&state).await).unwrap();
    if let (Some(c), Some(r)) = (cur.as_object_mut(), req.as_object()) {
        for (k, v) in r {
            // (features have their own page and request: an older page's copy never undoes them)
            if c.contains_key(k) && k != "features" {
                c.insert(k.clone(), v.clone());
            }
        }
    }
    let mut s: ServerSettings = serde_json::from_value(cur).map_err(|e| AppError::bad(e.to_string()))?;
    s.max_upload_mb = s.max_upload_mb.clamp(1, 20_000);
    s.hold_days = s.hold_days.clamp(1, 3650);
    s.walkie_keep_hours = s.walkie_keep_hours.clamp(1, 24 * 365);
    if !["admin", "all"].contains(&s.guild_create.as_str()) {
        return Err(AppError::bad("guild_create must be admin or all"));
    }
    if !["720p30", "1080p30", "1080p60", "1440p30", "1440p60", "2160p30", "2160p60", "native"].contains(&s.max_share.as_str()) {
        return Err(AppError::bad("max_share must be one of 720p30, 1080p30, 1080p60, 1440p30, 1440p60, 2160p30, 2160p60, native"));
    }
    if !["360p", "720p", "1080p", "2160p"].contains(&s.max_camera.as_str()) {
        return Err(AppError::bad("max_camera must be 360p, 720p, 1080p or 2160p"));
    }
    if !MIC_KBPS.contains(&s.mic_default_kbps) || !MIC_KBPS.contains(&s.mic_max_kbps) {
        return Err(AppError::bad("mic bitrates must be one of 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 510"));
    }
    if s.mic_default_kbps > s.mic_max_kbps {
        return Err(AppError::bad("the default mic bitrate can't be above the highest allowed"));
    }
    s.llamble_news_url = s.llamble_news_url.trim().to_string();
    let local_test = (std::env::var("LLAMBLE_NEWS_TEST_KEY").is_ok() || std::env::var("LLAMBLE_NEWS_TEST").is_ok()) && s.llamble_news_url.starts_with("http://127.0.0.1");
    // the default (the store's file) is always fine, even when LLAMBLE_STORE_URL points at a local store
    if !s.llamble_news_url.starts_with("https://") && !local_test && s.llamble_news_url != crate::api::news::default_url() {
        return Err(AppError::bad("the Llamble news address must start with https://"));
    }
    s.jellyfin_url = s.jellyfin_url.trim().trim_end_matches('/').to_string();
    if !s.jellyfin_url.is_empty() && !(s.jellyfin_url.starts_with("http://") || s.jellyfin_url.starts_with("https://")) {
        return Err(AppError::bad("the Jellyfin address must start with http:// or https://"));
    }
    if s.games_enabled && !before_games_linked(&state).await {
        return Err(AppError::bad("Link this Llamble to your Llamble account first"));
    }
    if s.games_updates != "auto" && s.games_updates != "ask" {
        return Err(AppError::bad("games_updates must be auto or ask"));
    }
    if !crate::games::RATINGS.contains(&s.games_max_rating.as_str()) {
        return Err(AppError::bad("games_max_rating must be e, e10, t, m or ao"));
    }
    if !["connections", "everyone"].contains(&s.invite_search.as_str()) {
        return Err(AppError::bad("invite_search must be connections or everyone"));
    }
    s.people_name = s.people_name.trim().chars().take(20).collect();
    if s.people_name.is_empty() {
        s.people_name = default_people_name();
    }
    s.bot_name = s.bot_name.trim().chars().take(32).collect();
    if s.bot_name.is_empty() {
        s.bot_name = "Llamble".into();
    }
    if let Some(ip) = &s.lan_ip {
        if !ip.is_empty() && ip.parse::<std::net::Ipv4Addr>().is_err() {
            return Err(AppError::bad("home-network address must be an IPv4 address like 192.168.1.20"));
        }
    }
    if s.lan_ip.as_deref() == Some("") {
        s.lan_ip = None;
    }
    let before = get(&state).await;
    if s.require_https && !before.require_https && https_url(&state).await.is_none() {
        return Err(AppError::bad("Set up remote access (a domain with HTTPS) first: HTTPS isn't working yet"));
    }
    save(&state, &s).await?;
    crate::stafflog::settings_changed(&state, &auth.id, &json!(before), &json!(s)).await;
    if before.bot_name != s.bot_name {
        let _ = sqlx::query("UPDATE users SET display_name = ? WHERE id = ?").bind(&s.bot_name).bind(&state.bot_id).execute(&state.db).await;
        if let Ok(u) = crate::models::get_user(&state.db, &state.bot_id).await {
            let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM users WHERE is_bot = 0").fetch_all(&state.db).await.unwrap_or_default();
            state.hub.send_users(&ids, "USER_UPDATE", &u);
        }
    }
    if before.lan_ip != s.lan_ip {
        crate::voice_server::refresh(state.clone());
    }
    if s.llamble_news_enabled && (before.llamble_news_url != s.llamble_news_url || !before.llamble_news_enabled) {
        let st = state.clone();
        tokio::spawn(async move { crate::api::news::refresh(&st).await });
    }
    // everyone connected picks up the new limits right away (no reconnect needed)
    // (demo accounts get their own view of these at sign-in: no movies, no AI)
    let online = crate::demo::without(state.hub.online_users());
    state.hub.send_users(
        &online,
        "CONFIG_UPDATE",
        &json!({
            "max_upload_bytes": s.max_upload_bytes(),
            "guild_create": s.guild_create,
            "people_name": s.people_name,
            "member_invites": s.member_invites,
            "walkie": { "on": crate::walkie::on(), "keep_hours": s.walkie_keep_hours },
            "games": { "on": s.games_enabled },
            "watch": watch_json(&s, false),
            "media": { "max_share": s.max_share, "max_camera": s.max_camera, "mic_default_kbps": s.mic_default_kbps, "mic_max_kbps": s.mic_max_kbps, "server_recording": s.allow_server_recording },
        }),
    );
    Ok(Json(json!({ "settings": s })))
}

async fn before_games_linked(state: &Shared) -> bool {
    crate::games::store::linked(state).await.is_some()
}

// ---------------------------------------------------------------- HTTPS only

/// The instance's HTTPS address, if HTTPS is set up and working.
pub async fn https_url(state: &Shared) -> Option<String> {
    let domain = crate::remote::public_domain(state).await?;
    let ready = state.remote.status.read().await.tls_state == "ready";
    ready.then(|| format!("https://{domain}"))
}

/// Public: is plain HTTP still allowed, and where's the HTTPS address? (The apps ask this.)
pub async fn https_info(State(state): State<Shared>) -> Json<Value> {
    Json(json!({ "require_https": get(&state).await.require_https, "https_url": https_url(&state).await }))
}

/// On the plain-HTTP listener: when "Require HTTPS" is on (and HTTPS really works), send
/// everyone to the HTTPS address. Requests from the NAS itself, health checks and the
/// LLAMBLE_ALLOW_HTTP=1 escape hatch always get through, so nobody gets locked out.
pub async fn plain_http_guard(
    State(state): State<Shared>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let path = req.uri().path().to_string();
    let open = peer.ip().is_loopback()
        || path == "/api/health"
        || path == "/api/https-info"
        // a move between two instances is locked with its own code
        || path.starts_with("/api/move/")
        || path.starts_with("/.well-known/")
        || std::env::var("LLAMBLE_ALLOW_HTTP").map(|v| v == "1").unwrap_or(false)
        || !get(&state).await.require_https;
    if open {
        return next.run(req).await;
    }
    let Some(url) = https_url(&state).await else { return next.run(req).await };
    if path.starts_with("/api/") || path.starts_with("/livekit") {
        return (
            axum::http::StatusCode::UPGRADE_REQUIRED,
            Json(json!({ "error": format!("This server only accepts secure connections. Use {url}"), "https_url": url })),
        )
            .into_response();
    }
    let q = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    axum::response::Redirect::permanent(&format!("{url}{path}{q}")).into_response()
}
