pub mod alarms;
pub mod auth;
pub mod embeds;
pub mod files;
pub mod gifs;
pub mod highlights;
pub mod invite_cards;
pub mod discover;
pub mod greeting;
pub mod jellyfin;
pub mod watch;
pub mod notifications;
pub mod safety;
pub mod forum;
pub mod stage;
pub mod notes;
pub mod schedule;
pub mod social;
pub mod news;
pub mod guilds;
pub mod messages;
pub mod voice;

use crate::error::{random_token, ApiResult, AppError};
use crate::models::{UserPublic, USER_COLS};
use crate::stafflog::Line;
use crate::state::{AuthUser, Shared};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

/// When this server started. Setup (making the master admin) is only open for a few minutes
/// after a start, so a fresh install nobody set up can't be taken over later by a stranger.
/// Restarting the server opens it again.
static STARTED: once_cell::sync::Lazy<std::time::Instant> = once_cell::sync::Lazy::new(std::time::Instant::now);

/// How long setup stays open after a start (LLAMBLE_SETUP_MINUTES, default 10).
fn setup_window() -> std::time::Duration {
    let m: u64 = std::env::var("LLAMBLE_SETUP_MINUTES").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
    std::time::Duration::from_secs(m * 60)
}

/// Seconds left before setup closes (0 once it has).
pub fn setup_left_s() -> u64 {
    setup_window().saturating_sub(STARTED.elapsed()).as_secs()
}

pub fn router(state: Shared) -> Router<Shared> {
    once_cell::sync::Lazy::force(&STARTED);
    let _ = &state;
    // per-file size is enforced in files.rs from Server Settings; this is only a hard ceiling
    let upload_limit: usize = crate::api::files::ADMIN_MAX_UPLOAD as usize;
    Router::new()
        .route("/api/info", get(info))
        .route("/api/instance", get(crate::identity::info))
        // shared invite links open the web app's sign-up page
        .route("/invite/{code}", get(invite_redirect))
        .route("/api/setup", post(setup))
        .merge(crate::backup::api::routes())
        .route("/api/admin/ai", get(crate::ai::get_status).post(crate::ai::set_model).delete(crate::ai::disable))
        .route("/api/admin/ai/quants", get(crate::ai::get_quants))
        .route("/api/admin/ai/models", get(crate::ai::list_models).delete(crate::ai::delete_model))
        .route("/api/admin/settings", get(crate::settings::get_settings).put(crate::settings::put_settings))
        .route("/api/admin/remote", get(crate::remote::get_remote).put(crate::remote::set_remote))
        .route("/api/admin/remote/other", put(crate::remote::set_other))
        .route("/livekit/{*rest}", axum::routing::any(crate::remote::livekit_proxy))
        .route("/api/admin/gpu", get(crate::bot::get_gpu_pool).patch(crate::bot::set_gpu_policy))
        .route("/api/auth/register", post(auth::register))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/users/@me", get(auth::me).patch(auth::update_me).delete(delete_me))
        .route("/api/users/@me/tutorial", post(tutorial_seen))
        .route("/api/users/@me/profile", patch(social::edit_profile))
        .route("/api/users/{uid}/profile", get(social::get_profile))
        .route("/api/users/@me/sessions", get(auth::sessions))
        .route("/api/users/@me/channels", post(messages::open_dm))
        .route("/api/guilds", post(guilds::create_guild))
        .route("/api/guilds/{gid}", patch(guilds::update_guild).delete(guilds::delete_guild))
        .route("/api/guilds/{gid}/channels", post(guilds::create_channel))
        .route("/api/guilds/{gid}/roles", post(guilds::create_role))
        .route("/api/guilds/{gid}/roles/{rid}", patch(guilds::update_role).delete(guilds::delete_role))
        .route("/api/guilds/{gid}/members/{uid}", patch(guilds::update_member).delete(guilds::kick_member))
        .route("/api/guilds/{gid}/members/{uid}/roles/{rid}", put(guilds::add_member_role).delete(guilds::remove_member_role))
        .route("/api/guilds/{gid}/bans", get(guilds::list_bans))
        .route("/api/guilds/{gid}/bans/{uid}", put(guilds::ban_member).delete(guilds::unban_member))
        .route("/api/guilds/{gid}/invites", post(guilds::create_invite).get(guilds::list_invites))
        .route("/api/invites/{code}", get(guilds::preview_invite).post(guilds::accept_invite).delete(guilds::delete_invite))
        .route("/api/guilds/{gid}/invite-search", get(invite_cards::search))
        .route("/api/guilds/{gid}/invite-people", post(invite_cards::invite_people))
        .route("/api/guilds/{gid}/invite-party", post(invite_cards::invite_party))
        .route("/api/invite-cards/{id}", get(invite_cards::get))
        .route("/api/invite-cards/{id}/join", post(invite_cards::join))
        .route("/api/invite-cards/{id}/decline", post(invite_cards::decline))
        .route("/api/invite-cards/{id}/remind/{uid}", post(invite_cards::remind))
        .route("/api/notifications", get(notifications::list))
        .route("/api/games", get(crate::games::list))
        .route("/api/games/packages", post(crate::games::install).layer(DefaultBodyLimit::max(1536 * 1024 * 1024)))
        .route("/api/games/packages/{id}", delete(crate::games::uninstall))
        .route("/api/games/play/{id}", post(crate::games::play_url))
        .route("/api/games/store-key", get(crate::games::store_key))
        // (a blob_put carries up to 2 MB, base64)
        .route("/api/games/call", post(crate::games::call).layer(DefaultBodyLimit::max(4 * 1024 * 1024)))
        .route("/api/games/voice", post(crate::games::voice_token))
        .route("/api/games/voice/join", post(crate::games::voice_join))
        .route("/api/games/voice/leave", post(crate::games::voice_leave))
        .route("/api/games/invite", post(crate::games::invite))
        .route("/api/games/lobbies", get(crate::games::lobbies))
        .route("/api/games/lobbies/{id}", get(crate::games::get_lobby))
        .route("/api/games/places/{id}", get(crate::games::places))
        .route("/api/games/stats/{package}/leaderboard", get(crate::games::stats::leaderboard))
        .route("/api/games/stats/{package}/user/{uid}", get(crate::games::stats::user_stats))
        .route("/api/games/stats/{package}/achievements/{uid}", get(crate::games::stats::achievements))
        .route("/api/games/media/{package}/{*path}", get(crate::games::media))
        .route("/api/games/licenses", get(crate::games::licenses))
        .route("/api/games/account", get(crate::games::account::status))
        .route("/api/games/account/link", post(crate::games::account::link_start))
        .route("/api/games/account/linked", get(crate::games::account::link_done))
        .route("/api/games/account/refresh", post(crate::games::account::refresh))
        .route("/api/games/account/unlink", post(crate::games::account::unlink))
        .route("/api/games/own", get(crate::games::account::own))
        .route("/api/games/own/play", post(crate::games::account::own_play))
        .route("/api/own/apps", get(crate::games::account::own_apps))
        .route("/api/own/apps/open", post(crate::games::account::own_app_open))
        .route("/api/games/licenses/{id}", post(crate::games::lend))
        .route("/api/games/admin", get(crate::games::store::admin_get).put(crate::games::store::admin_put))
        .route("/api/games/hosting", get(crate::games::hosting::get))
        .route("/api/games/hosting/me", put(crate::games::hosting::put_me))
        .route("/api/games/hosting/guild/{gid}", get(crate::games::hosting::get_guild).put(crate::games::hosting::put_guild))
        .route("/api/games/hosting/test-network", post(crate::games::hosting::test_network))
        .route("/api/games/servers", get(crate::games::servers))
        .route("/api/games/servers/readout", get(crate::games::server_readout))
        .route("/api/games/servers/{id}", post(crate::games::server_switch))
        .route("/api/games/servers/{id}/rates", post(crate::games::server_rates))
        .route("/api/games/servers/{id}/logs", get(crate::games::server_logs))
        .route("/api/games/admin/link", post(crate::games::store::link_start))
        .route("/api/games/admin/unlink", post(crate::games::store::unlink))
        .route("/api/games/store/linked", get(crate::games::store::link_done))
        .route("/api/games/store", get(crate::games::store::browse))
        .route("/api/games/store/install", post(crate::games::store::install))
        .route("/api/games/store/mine", post(crate::games::store::mine))
        .route("/api/games/admin/space", get(crate::games::store::space))
        .route("/api/games/admin/space/free", post(crate::games::store::space_free))
        .route("/api/games/updates", get(crate::games::updates::list))
        .route("/api/games/updates/check", post(crate::games::updates::check_now))
        .route("/api/games/updates/{package}/apply", post(crate::games::updates::apply))
        .route("/api/games/updates/{package}/rating-ok", post(crate::games::updates::rating_ok))
        .route("/api/games/suggest", post(crate::games::store::suggest))
        .route("/api/games/suggestions/{id}", delete(crate::games::store::dismiss_suggestion))
        .route("/games/play/{token}/{*path}", get(crate::games::serve))
        .route("/api/channels/{cid}/watch", get(watch::get))
        .route("/api/channels/{cid}/watch/queue", post(watch::add))
        .route("/api/channels/{cid}/watch/queue/{iid}", delete(watch::remove))
        .route("/api/channels/{cid}/watch/control", post(watch::control))
        .route("/api/channels/{cid}/watch/skip", post(watch::vote_skip))
        .route("/api/channels/{cid}/watch/ask-to-talk", post(watch::ask_to_talk))
        .route("/api/channels/{cid}/watch/let-talk/{uid}", post(watch::let_talk))
        .route("/api/channels/{cid}/lock", post(voice::lock))
        .route("/api/watch/library", get(watch::library).post(watch::library_add))
        .route("/api/watch/library/{fid}", delete(watch::library_remove).patch(watch::library_edit))
        .route("/api/watch/jellyfin/libraries", get(jellyfin::libraries))
        .route("/api/watch/jellyfin/items", get(jellyfin::items))
        .route("/api/watch/jellyfin/session", delete(jellyfin::stop))
        .route("/api/watch/jellyfin/{id}/session", post(jellyfin::session))
        .route("/api/watch/jellyfin/{id}/stream", get(jellyfin::stream))
        .route("/api/watch/jellyfin/{id}/subs/{index}", get(jellyfin::subs))
        .route("/api/watch/jellyfin/{id}/poster", get(jellyfin::poster))
        .route("/api/watch/jf/{tok}/{id}/hls/{*rest}", get(jellyfin::hls))
        .route("/api/notifications/read", post(notifications::mark_read))
        .route("/api/notifications/{id}", delete(notifications::remove))
        .route("/api/channels/{cid}", patch(guilds::update_channel).delete(guilds::delete_channel))
        .route("/api/channels/{cid}/access", get(guilds::get_space_access).put(guilds::put_space_access))
        .route("/api/channels/{cid}/messages", get(messages::list_messages).post(messages::create_message))
        .route("/api/channels/{cid}/search", get(messages::search))
        .route("/api/channels/{cid}/typing", post(messages::typing))
        .route("/api/channels/{cid}/ack", post(messages::ack))
        .route("/api/channels/{cid}/voice", post(voice::join))
        .route("/api/channels/{cid}/ring", post(voice::ring))
        .route("/api/channels/{cid}/ring/end", post(voice::ring_end))
        .route("/api/channels/{cid}/ring/answer", post(voice::ring_answer))
        .route("/api/channels/{cid}/call/add", post(voice::add_to_call))
        .route("/api/https-info", get(crate::settings::https_info))
        .route("/api/voicemail", get(messages::voicemail))
        .route("/api/whats-new", patch(crate::whatsnew::patch))
        .route("/api/silence", get(crate::silence::get).patch(crate::silence::put))
        .route("/api/walkie", get(crate::walkie::get).patch(crate::walkie::put))
        .route("/api/walkie/{mid}/claim", post(crate::walkie::claim))
        .route("/api/walkie/{mid}/state", post(crate::walkie::set_state))
        .route("/api/walkie/{mid}/keep", post(crate::walkie::keep))
        .route("/api/voicemail/{mid}", delete(messages::remove_voicemail))
        .route("/api/channels/{cid}/messages/{mid}/ack", post(messages::ack_voice))
        .route("/api/voice/leave", post(voice::leave))
        .route("/api/voice/state", patch(voice::update))
        .route("/api/messages/{mid}", patch(messages::edit_message).delete(messages::delete_message))
        .route("/api/messages/{mid}/share", post(messages::share_message))
        .route("/api/home", get(notes::home))
        .route("/api/news", get(news::list_instance).post(news::create_instance))
        .route("/api/news/llamble", get(news::llamble))
        .route("/api/news/llamble/image/{id}", get(news::llamble_image))
        .route("/api/news/{id}", patch(news::edit).delete(news::delete))
        .route("/api/guilds/{gid}/news", get(news::list_guild).post(news::create_guild))
        .route("/api/board-prefs", get(news::get_prefs))
        .route("/api/board-prefs/{gid}", put(news::put_prefs))
        .route("/api/admin/users/{uid}/news-writer", put(news::set_news_writer))
        .route("/api/admin/llamble-news/refresh", post(news::refresh_now))
        .route("/api/guilds/{gid}/notes", get(notes::list).post(notes::create))
        .route("/api/notes/{id}", patch(notes::edit).delete(notes::delete))
        .route("/api/notes/{id}/read", post(notes::read))
        .route("/api/notes/{id}/dismiss", post(notes::dismiss))
        .route("/api/notes/{id}/undismiss", post(notes::undismiss))
        .route("/api/notes/{id}/reads", get(notes::reads))
        .route("/api/guilds/{gid}/highlights", get(highlights::list).post(highlights::create))
        .route("/api/highlights/{id}", delete(highlights::delete))
        .route("/api/messages/{mid}/reactions/{emoji}", put(messages::add_reaction).delete(messages::remove_reaction))
        .route("/api/files", post(files::upload).layer(DefaultBodyLimit::max(upload_limit)))
        .route("/api/files/{id}", get(files::get_file_handler))
        .route("/api/files/{id}/mp3", get(files::get_mp3))
        .route("/api/files/{id}/{name}", get(files::get_file_handler))
        .route("/api/thumbs/{id}", get(files::get_thumb))
        .route("/api/proxy", get(embeds::proxy))
        .route("/api/gifs", get(gifs::list).post(gifs::add))
        .route("/api/gifs/{id}", patch(gifs::edit).delete(gifs::remove))
        .route("/api/gifs/{id}/favorite", put(gifs::favorite).delete(gifs::unfavorite))
        .route("/api/admin/users", get(admin_users))
        .route("/api/admin/demo", get(crate::demo::get).put(crate::demo::set))
        .route("/api/admin/demo/reset", post(crate::demo::reset))
        .route("/api/admin/users/{uid}", delete(admin_delete_user))
        // what the whole instance offers (features.rs)
        .route("/api/admin/features", get(crate::features::get).put(crate::features::put))
        .route("/api/admin/setup", get(crate::firstsetup::get).put(crate::firstsetup::put))
        // restricted members (restrict.rs)
        .route("/api/admin/restrict", get(crate::restrict::options))
        .route("/api/admin/restrict/sets", post(crate::restrict::save_set))
        .route("/api/admin/restrict/sets/{id}", delete(crate::restrict::delete_set))
        .route("/api/admin/restrict/invites", post(crate::restrict::create_invite))
        .route("/api/admin/restrict/groups/{id}", put(crate::restrict::put_group))
        .route("/api/admin/users/{uid}/restrict", put(crate::restrict::put).delete(crate::restrict::lift))
        .route("/api/admin/users/{uid}/pause", post(crate::restrict::pause))
        .route("/api/admin/users/{uid}/reset-password", post(admin_reset_password))
        .route("/api/admin/held", get(admin_held))
        .route("/api/admin/users/{uid}/role", post(admin_set_role))
        .route("/api/admin/users/{uid}/kid", post(crate::kids::admin_set_kid))
        .route("/api/admin/transfer-master", post(admin_transfer_master))
        // password recovery
        .route("/api/auth/recover", post(auth::recover_with_code))
        .route("/api/auth/reset-email", post(crate::email::reset_by_email))
        .route("/api/admin/smtp", get(crate::email::get_smtp).put(crate::email::put_smtp))
        .route("/api/admin/smtp/test", post(crate::email::test_smtp))
        .route("/api/auth/reset-request", post(auth::request_reset))
        .route("/api/auth/reset-request/{id}", post(auth::poll_reset))
        .route("/api/me/recovery-code", post(auth::regen_recovery_code))
        .route("/api/me/email", get(auth::my_email))
        .route("/api/reset-requests", get(auth::list_reset_requests))
        .route("/api/reset-requests/{id}", post(auth::decide_reset))
        // kids & parents
        .route("/api/kids", get(crate::kids::list_kids).post(crate::kids::create_kid))
        .route("/api/alarms", get(alarms::list).post(alarms::create))
        .route("/api/alarms/{id}", patch(alarms::update).delete(alarms::delete))
        .route("/api/alarms/{id}/snooze", post(alarms::snooze))
        .route("/api/alarms/{id}/dismiss", post(alarms::dismiss))
        .route("/api/kids/{kid}/alarms", get(alarms::kid_list).post(alarms::kid_create))
        .route("/api/schedule", get(schedule::get).put(schedule::put))
        .route("/api/schedule/upcoming", get(schedule::upcoming))
        .route("/api/schedule/suggestion", get(schedule::suggestion))
        .route("/api/schedule/suggestion/decline", post(schedule::decline))
        .route("/api/kids/{kid}/settings", post(crate::kids::update_kid_settings))
        .route("/api/kids/{kid}/guardians", post(crate::kids::add_guardian))
        .route("/api/kids/{kid}/guardians/{g}", delete(crate::kids::remove_guardian))
        .route("/api/kids/{kid}/contacts", post(crate::kids::add_contact))
        .route("/api/kids/{kid}/contacts/{u}", delete(crate::kids::remove_contact))
        .route("/api/kids/{kid}/password", post(crate::kids::set_kid_password))
        .route("/api/kids/{kid}/guilds", post(crate::kids::add_to_guild))
        .route("/api/kids/{kid}/guilds/{gid}", delete(crate::kids::remove_from_guild))
        .route("/api/kids/{kid}/channels", get(crate::kids::kid_channels))
        .route("/api/kid-requests/{rid}", post(crate::kids::decide_request))
        // roles & clearing
        .route("/api/guilds/{gid}/roles/presets", post(guilds::add_presets))
        // shows (recording)
        .route("/api/channels/{cid}/shows", get(crate::shows::list).post(crate::shows::create))
        .route("/api/shows", get(crate::shows::mine))
        .route("/api/guilds/{gid}/sounds", get(crate::soundboard::list).post(crate::soundboard::add))
        .route("/api/guilds/{gid}/sounds/{sid}", delete(crate::soundboard::remove))
        .route("/api/channels/{cid}/soundboard", post(crate::soundboard::play))
        .route("/api/channels/{cid}/listen", post(crate::voicebot::utterance))
        .route("/api/voice-ai/audio/{id}", get(crate::voicebot::audio))
        .route("/api/admin/voice-ai", get(crate::voicebot::get_admin).put(crate::voicebot::put_admin))
        .route("/api/admin/voice-ai/preview", post(crate::voicebot::preview))
        .route("/api/voice-ai/test", post(crate::voicebot::test_hearing))
        .route("/api/admin/voices", get(crate::tts::get_admin).put(crate::tts::put_admin))
        .route("/api/admin/voices/live-test", post(crate::tts::live_test))
        .route("/api/admin/voices/saved", get(crate::tts::saved).delete(crate::tts::clear_all_saved))
        .route("/api/admin/voices/saved/{package}", delete(crate::tts::clear_saved))
        .route("/api/voices/presets", get(crate::tts::list_presets).post(crate::tts::create_preset))
        .route("/api/voices/presets/{id}", delete(crate::tts::delete_preset))
        .route("/api/voices/hear", post(crate::tts::hear))
        .route("/api/guilds/{gid}/game-voices", get(crate::tts::get_guild).put(crate::tts::set_guild))
        .route("/api/users/@me/game-voices", get(crate::tts::get_mine).put(crate::tts::set_mine))
        .route("/api/admin/bot-tools", get(crate::tools::get_admin).put(crate::tools::put_admin))
        .route("/api/channels/{cid}/imagine", post(crate::images::imagine))
        .route("/api/image-jobs/{job}", post(crate::images::job_result).layer(DefaultBodyLimit::max(32 * 1024 * 1024)))
        .route("/api/admin/images", get(crate::images::get_admin).put(crate::images::put_admin))
        .route("/api/guilds/{gid}/voice-listen", put(crate::voicebot::set_guild_listen))
        .route("/api/kids/{kid}/calls", get(crate::voicebot::kid_calls))
        .route("/api/shows/{id}", delete(crate::shows::delete))
        .route("/api/shows/{id}/consent", post(crate::shows::consent))
        .route("/api/shows/{id}/role", post(crate::shows::answer_role))
        .route("/api/shows/{id}/director", post(crate::shows::hand_off))
        .route("/api/shows/{id}/start", post(crate::shows::start))
        .route("/api/shows/{id}/state", post(crate::shows::set_state))
        .route("/api/shows/{id}/chunk", post(crate::shows::upload_chunk).layer(DefaultBodyLimit::max(64 * 1024 * 1024)))
        .route("/api/lists", get(crate::talk::lists))
        .route("/api/lists/{list}", put(crate::talk::arrange))
        .route("/api/talk", get(crate::talk::get))
        .route("/api/talk/inbox", get(crate::talk::inbox))
        .route("/api/talk/pins", put(crate::talk::order))
        .route("/api/talk/dial/{target}", put(crate::talk::set))
        .route("/api/talk/dial/{target}/used", post(crate::talk::used))
        .route("/api/talk/walkie/{cid}", get(crate::talk::screen))
        .route("/api/notify/stream", get(crate::pushes::stream))
        .route("/api/friends", get(social::list_friends).post(social::add_friend))
        .route("/api/friends/{uid}", get(social::get_friend).put(social::accept_friend).patch(social::note_friend).delete(social::remove_friend))
        .route("/api/friends/{uid}/favorite", put(social::favorite_friend))
        .route("/api/parties", post(social::create_party))
        .route("/api/parties/{id}", patch(social::rename_party).delete(social::delete_party))
        .route("/api/parties/{id}/invites", get(social::party_invites))
        .route("/api/parties/{id}/keep", post(social::keep_party))
        .route("/api/parties/{id}/members/{uid}", put(social::add_to_party).delete(social::remove_from_party))
        .route("/api/shows/{id}/stop", post(crate::shows::stop))
        .route("/api/shows/{id}/upload/begin", post(crate::shows::upload_begin))
        .route("/api/shows/{id}/upload/done", post(crate::shows::upload_done))
        .route("/api/shows/{id}/local-size", post(crate::shows::local_size))
        .route("/api/shows/{id}/publish", post(crate::shows::publish))
        .route("/api/shows/{id}/video", get(crate::shows::video))
        .route("/api/channels/{cid}/messages/bulk-delete", post(messages::bulk_delete))
        .route("/api/channels/{cid}/messages/all", delete(messages::clear_channel))
        .route("/api/guilds/{gid}/members/{uid}/messages", delete(messages::delete_user_messages))
        .route("/api/admin/invites", post(guilds::create_instance_invite))
        .route("/api/invites/llamble", post(discover::create_llamble_invite).get(discover::my_links))
        .route("/api/users/@me/greeting", get(greeting::my_greeting).put(greeting::set_greeting))
        .route("/api/users/@me/greeting/preview", post(greeting::preview))
        .route("/api/users/{uid}/greeting", get(greeting::get_greeting))
        .route("/api/discover", get(discover::list))
        .route("/api/discover/{gid}", get(discover::preview))
        .route("/api/discover/{gid}/channels/{cid}/messages", get(discover::preview_messages))
        .route("/api/discover/{gid}/join", post(discover::join))
        .route("/api/discover/{gid}/request", post(discover::request).delete(discover::cancel_request))
        .route("/api/guilds/{gid}/join-requests", get(discover::list_requests))
        .route("/api/guilds/{gid}/join-requests/{uid}/{what}", post(discover::decide))
        .route("/api/gateway", get(crate::gateway::upgrade))
        .route("/api/channels/{cid}/stage", get(stage::get))
        .route("/api/channels/{cid}/stage/live", post(stage::go_live))
        .route("/api/channels/{cid}/stage/end", post(stage::end))
        .route("/api/channels/{cid}/stage/hand", post(stage::hand))
        .route("/api/channels/{cid}/stage/hands", post(stage::hands))
        .route("/api/channels/{cid}/stage/bring", post(stage::bring))
        .route("/api/channels/{cid}/stage/back", post(stage::send_back))
        .route("/api/channels/{cid}/stage/mute", post(stage::mute))
        .route("/api/channels/{cid}/stage/role", post(stage::set_role))
        .route("/api/channels/{cid}/stage/director", post(stage::director))
        .route("/api/channels/{cid}/stage/events", post(stage::schedule))
        .route("/api/channels/{cid}/follow", put(stage::follow).delete(stage::unfollow))
        .route("/api/stage-events/{id}", delete(stage::cancel))
        .route("/api/stage-events/{id}/interested", put(stage::interested).delete(stage::not_interested))
        .route("/api/channels/{cid}/forum", get(forum::list))
        .route("/api/channels/{cid}/forum/{pid}", get(forum::thread))
        .route("/api/forum/{pid}/follow", put(forum::follow).delete(forum::unfollow))
        .route("/api/forum/{pid}/best", put(forum::best))
        .route("/api/forum/{pid}", patch(forum::edit))
        .route("/api/channels/{cid}/forum/read", post(forum::read_all))
        .route("/api/channels/{cid}/forum/categories", put(forum::set_categories))
        .route("/api/blocks", get(safety::list_blocks))
        .route("/api/blocks/{uid}", put(safety::block).delete(safety::unblock))
        .route("/api/reports", get(safety::list_reports).post(safety::report))
        .route("/api/play/bans", get(crate::play::bans))
        .route("/api/play/signin/start", post(crate::play::signin_start))
        .route("/api/play/signin/done", get(crate::play::signin_done))
        .route("/api/play/signin/poll", post(crate::play::signin_poll))
        .route("/api/play/signin/confirm", post(crate::play::signin_confirm))
        .route("/api/play/settings", get(crate::play::get_settings).put(crate::play::put_settings))
        .route("/api/play/bans/{uid}", post(crate::play::ban).delete(crate::play::unban))
        .route("/api/reports/{id}/resolve", post(safety::resolve))
        .route("/api/bot", get(crate::bot::status))
        .merge(crate::apps::routes())
        .merge(crate::spaces::routes())
        .merge(crate::town::routes())
        .merge(crate::bugs::routes())
        .merge(crate::support::routes())
        .merge(crate::stafflog::routes())
        .merge(crate::duties::routes())
        .route("/api/bot/dm", post(bot_dm))
        .route("/api/guilds/{gid}/bot", get(crate::bot::get_settings).patch(crate::bot::update_settings))
}

pub async fn setup_required(state: &Shared) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users WHERE is_bot = 0")
        .fetch_one(&state.db)
        .await
        .map(|n| n == 0)
        .unwrap_or(false)
}

#[derive(serde::Deserialize)]
struct SetupReq {
    username: String,
    password: String,
    display_name: Option<String>,
    server_name: Option<String>,
    device_name: Option<String>,
}

/// First-run setup: creates the instance admin (only while no accounts exist),
/// optionally the first server with the AI bot enabled, and signs in.
async fn setup(State(state): State<Shared>, Json(req): Json<SetupReq>) -> ApiResult<Json<Value>> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _g = LOCK.lock().await;
    if !setup_required(&state).await {
        return Err(AppError::conflict("setup is already complete — sign in instead"));
    }
    if crate::backup::transfer::setting_up() {
        return Err(AppError::conflict("This instance is being restored from a backup or moved here right now."));
    }
    if setup_left_s() == 0 {
        return Err(AppError::forbidden_msg(format!("Setup closed for safety. Restart your Llamble server, then finish setup within {} minutes.", setup_window().as_secs() / 60)));
    }
    let username = req.username.trim().to_string();
    if !auth::valid_username(&username) {
        return Err(AppError::bad("username must be 2-32 chars: letters, numbers, _ . -"));
    }
    if req.password.len() < 8 {
        return Err(AppError::bad("password must be at least 8 characters"));
    }
    let id = crate::error::new_id();
    let display: String = req.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&username).chars().take(32).collect();
    let hash = auth::hash_password(req.password.clone()).await?;
    sqlx::query("INSERT INTO users (id, username, display_name, password_hash, is_admin, instance_role, created_at) VALUES (?,?,?,?,1,'master',?)")
        .bind(&id).bind(&username).bind(&display).bind(&hash).bind(crate::error::now_ms())
        .execute(&state.db).await?;
    // the bootstrap invite is no longer needed
    sqlx::query("DELETE FROM invites WHERE grants_admin = 1 AND guild_id IS NULL").execute(&state.db).await?;
    let _ = std::fs::remove_file(state.cfg.data_dir.join("ADMIN_INVITE.txt"));
    let token = auth::create_session(&state, &id, req.device_name.as_deref().unwrap_or("")).await?;

    let mut guild_id = None;
    if let Some(name) = req.server_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let auth_user = AuthUser { id: id.clone(), is_admin: true, is_master: true, is_kid: false, token_hash: String::new() };
        let g = guilds::create_guild(State(state.clone()), auth_user, Json(guilds::CreateGuild { name: name.to_string(), spaces: None })).await?;
        let gid = g.0["guild"]["id"].as_str().unwrap_or_default().to_string();
        sqlx::query("INSERT OR REPLACE INTO bot_settings (guild_id, enabled, system_prompt, always_channels) VALUES (?,1,'','[]')")
            .bind(&gid).execute(&state.db).await?;
        guilds::add_member(&state, &gid, &state.bot_id).await?;
        guild_id = Some(gid);
    }
    crate::firstsetup::begin(&state).await?;
    let recovery_code = auth::new_recovery_code(&state, &id).await?;
    let user = crate::models::get_user(&state.db, &id).await?;
    Ok(Json(json!({ "token": token, "user": user, "guild_id": guild_id, "recovery_code": recovery_code })))
}

/// The tutorial was finished or skipped on one of this person's devices: don't offer it again.
async fn tutorial_seen(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    sqlx::query("UPDATE users SET tutorial_at = ? WHERE id = ?").bind(crate::error::now_ms()).bind(&auth.id).execute(&state.db).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn invite_redirect(Path(code): Path<String>) -> axum::response::Redirect {
    let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    axum::response::Redirect::to(&format!("/?invite={code}"))
}

async fn info(State(state): State<Shared>) -> Json<Value> {
    Json(json!({
        "setup_required": setup_required(&state).await,
        // seconds before setup closes (it reopens when the server restarts)
        "setup_left_s": setup_left_s(),
        // the Master Admin is moving it to another machine: closed for a moment
        "moving": crate::backup::transfer::paused(),
        "name": "Llamble",
        "version": env!("CARGO_PKG_VERSION"),
        "voice_enabled": crate::voice_server::enabled(&state),
        "version": crate::config::server_version(),
        "email_reset": crate::email::configured(&state).await,
        "max_upload_bytes": state.s().max_upload_bytes(),
        "bot_name": state.s().bot_name,
        // Llamble Play: games and voice only, sign-up with no invite (adults only)
        "play": crate::play::on(),
        "play_signups_open": crate::play::on() && state.s().play_signups_open,
    }))
}

/// Open (or reuse) a DM with the AI bot.
async fn bot_dm(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT a.channel_id FROM dm_members a JOIN dm_members b ON a.channel_id = b.channel_id
         WHERE a.user_id = ? AND b.user_id = ? LIMIT 1",
    ).bind(&auth.id).bind(&state.bot_id).fetch_optional(&state.db).await?;
    let cid = match existing {
        Some(c) => c,
        None => {
            let c = crate::error::new_id();
            sqlx::query("INSERT INTO channels (id, guild_id, kind, created_at) VALUES (?, NULL, 'dm', ?)")
                .bind(&c).bind(crate::error::now_ms()).execute(&state.db).await?;
            for u in [&auth.id, &state.bot_id] {
                sqlx::query("INSERT INTO dm_members (channel_id, user_id) VALUES (?,?)").bind(&c).bind(u).execute(&state.db).await?;
            }
            c
        }
    };
    let payload = messages::dm_payload(&state, &cid).await?;
    state.hub.send_user(&auth.id, "CHANNEL_CREATE", &payload);
    Ok(Json(payload))
}

async fn admin_users(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Vec<Value>>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    let users = sqlx::query_as::<_, UserPublic>(&format!("SELECT {USER_COLS} FROM users ORDER BY created_at")).fetch_all(&state.db).await?;
    let writers: Vec<String> = sqlx::query_scalar("SELECT id FROM users WHERE news_writer = 1").fetch_all(&state.db).await?;
    // who invited whom (Invite to Llamble and server links)
    let inv: std::collections::HashMap<String, String> = sqlx::query_as::<_, (String, String)>("SELECT u.id, i.username FROM users u JOIN users i ON i.id = u.invited_by")
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .collect();
    let mut limits: std::collections::HashMap<String, Value> = Default::default();
    for u in users.iter().filter(|u| crate::restrict::is(&u.id)) {
        limits.insert(u.id.clone(), crate::restrict::json_of(&state, &u.id).await);
    }
    Ok(Json(
        users
            .into_iter()
            .map(|u| {
                let mut v = serde_json::to_value(&u).unwrap_or(Value::Null);
                v["restricted"] = limits.remove(&u.id).unwrap_or(Value::Null);
                v["news_writer"] = json!(writers.contains(&u.id));
                v["invited_by"] = json!(inv.get(&u.id));
                v
            })
            .collect(),
    ))
}

async fn role_of(state: &Shared, uid: &str) -> ApiResult<String> {
    Ok(sqlx::query_scalar("SELECT instance_role FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await?.ok_or_else(AppError::not_found)?)
}

#[derive(Deserialize)]
struct SetRole {
    /// admin | user
    role: String,
}

/// Master Admin only: make someone an Instance Admin, or a regular user again.
async fn admin_set_role(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>, Json(req): Json<SetRole>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden_msg("only the Master Admin can change admin levels"));
    }
    if role_of(&state, &uid).await? == "master" {
        return Err(AppError::bad("use 'make Master Admin' to hand over the Master role"));
    }
    if !["admin", "user"].contains(&req.role.as_str()) {
        return Err(AppError::bad("role must be admin or user"));
    }
    if req.role == "admin" && crate::kids::is_kid(&state, &uid).await {
        return Err(AppError::bad("kid accounts can't be admins"));
    }
    if req.role == "admin" && crate::restrict::is(&uid) {
        return Err(AppError::bad("Make them a full member first."));
    }
    let was = role_of(&state, &uid).await?;
    sqlx::query("UPDATE users SET instance_role = ?, is_admin = ? WHERE id = ? AND is_bot = 0")
        .bind(&req.role)
        .bind(req.role == "admin")
        .bind(&uid)
        .execute(&state.db)
        .await?;
    if was != req.role {
        Line::by(&auth.id, "accounts", if req.role == "admin" { "Made {target} an Admin" } else { "Made {target} a regular member" }).target(&uid).save(&state).await;
    }
    state.hub.kick_user(&uid);
    Ok(Json(json!({ "user": crate::models::get_user(&state.db, &uid).await? })))
}

#[derive(Deserialize)]
struct Transfer {
    user_id: String,
}

/// Master Admin hands the Master role to someone else (and becomes an Instance Admin).
async fn admin_transfer_master(State(state): State<Shared>, auth: AuthUser, Json(req): Json<Transfer>) -> ApiResult<Json<Value>> {
    if !auth.is_master || req.user_id == auth.id {
        return Err(AppError::forbidden());
    }
    let (kid, bot): (bool, bool) = sqlx::query_as("SELECT is_kid, is_bot FROM users WHERE id = ?").bind(&req.user_id).fetch_optional(&state.db).await?.ok_or_else(AppError::not_found)?;
    if kid || bot || crate::restrict::is(&req.user_id) {
        return Err(AppError::bad("that account can't be the Master Admin"));
    }
    Line::by(&auth.id, "accounts", "Made {target} the Master Admin").target(&req.user_id).save(&state).await;
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE users SET instance_role = 'admin', is_admin = 1 WHERE id = ?").bind(&auth.id).execute(&mut *tx).await?;
    sqlx::query("UPDATE users SET instance_role = 'master', is_admin = 1 WHERE id = ?").bind(&req.user_id).execute(&mut *tx).await?;
    tx.commit().await?;
    state.hub.kick_user(&auth.id);
    state.hub.kick_user(&req.user_id);
    Ok(Json(json!({ "ok": true })))
}

async fn admin_delete_user(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>) -> ApiResult<Json<Value>> {
    if !auth.is_admin || uid == auth.id {
        return Err(AppError::forbidden());
    }
    if role_of(&state, &uid).await? == "master" {
        return Err(AppError::forbidden_msg("the Master Admin can't be deleted"));
    }
    let owns: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM guilds WHERE owner_id = ?").bind(&uid).fetch_one(&state.db).await?;
    if owns > 0 {
        return Err(AppError::bad("user owns servers; delete or transfer them first"));
    }
    // An admin delete erases the account for good: no recovery code, email, reset or admin
    // role survives, so it can't be signed back into. Messages stay, shown as "Deleted User"
    // (what to keep, and for how long, is a separate decision).
    for q in [
        "DELETE FROM sessions WHERE user_id = ?",
        "DELETE FROM members WHERE user_id = ?",
        "DELETE FROM friends WHERE user_id = ?1 OR other_id = ?1",
        "DELETE FROM dm_members WHERE user_id = ? AND channel_id IN (SELECT id FROM channels WHERE kind = 'party')",
        "DELETE FROM read_states WHERE user_id = ?",
        "DELETE FROM gif_favorites WHERE user_id = ?",
        "DELETE FROM app_devices WHERE user_id = ?",
        "DELETE FROM game_member_links WHERE user_id = ?",
        "DELETE FROM guardians WHERE kid_id = ?",
        "UPDATE reset_requests SET status = 'replaced' WHERE user_id = ? AND status IN ('pending','approved')",
    ] {
        let _ = sqlx::query(q).bind(&uid).execute(&state.db).await;
    }
    sqlx::query("UPDATE users SET username = 'deleted-' || id, display_name = 'Deleted User', password_hash = '!', recovery_hash = NULL, email = NULL, instance_role = 'user', avatar_file_id = NULL, is_admin = 0, bio = '', banner = '', erased = 1 WHERE id = ?")
        .bind(&uid).execute(&state.db).await?;
    // no name: an erased account's name goes with it
    Line::by(&auth.id, "accounts", "Deleted an account").save(&state).await;
    crate::api::voice::remove_from_voice(&state, &uid, None).await;
    state.hub.kick_user(&uid);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct DeleteMe {
    password: String,
    /// also delete everything you wrote (otherwise it stays, shown as "Deleted User")
    #[serde(default)]
    delete_messages: bool,
}

/// Delete your own account (from Settings, in every app). Your login, memberships, friends and
/// favorites go; your messages go too if you ask, otherwise they stay as "Deleted User".
async fn delete_me(State(state): State<Shared>, auth: AuthUser, Json(req): Json<DeleteMe>) -> ApiResult<Json<Value>> {
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?").bind(&auth.id).fetch_one(&state.db).await?;
    if !auth::verify_password(req.password, hash).await {
        return Err(AppError::bad("that password isn't right"));
    }
    if role_of(&state, &auth.id).await? == "master" {
        return Err(AppError::bad("you run this Llamble (Master Admin): hand that over to someone else first, or remove Llamble from the server instead"));
    }
    let owns: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM guilds WHERE owner_id = ?").bind(&auth.id).fetch_one(&state.db).await?;
    if owns > 0 {
        return Err(AppError::bad("you own servers here: give them to someone else or delete them first"));
    }
    let uid = auth.id.clone();
    if req.delete_messages {
        sqlx::query("DELETE FROM messages WHERE author_id = ?").bind(&uid).execute(&state.db).await?;
    }
    for q in [
        "DELETE FROM sessions WHERE user_id = ?",
        "DELETE FROM members WHERE user_id = ?",
        "DELETE FROM friends WHERE user_id = ?1 OR other_id = ?1",
        "DELETE FROM dm_members WHERE user_id = ? AND channel_id IN (SELECT id FROM channels WHERE kind = 'party')",
        "DELETE FROM read_states WHERE user_id = ?",
        "DELETE FROM gif_favorites WHERE user_id = ?",
    ] {
        let _ = sqlx::query(q).bind(&uid).execute(&state.db).await;
    }
    sqlx::query("UPDATE users SET username = 'deleted-' || id, display_name = 'Deleted User', password_hash = '!', avatar_file_id = NULL, is_admin = 0, instance_role = 'user', bio = '', banner = '' WHERE id = ?")
        .bind(&uid)
        .execute(&state.db)
        .await?;
    crate::api::voice::remove_from_voice(&state, &uid, None).await;
    state.hub.kick_user(&uid);
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Deserialize)]
struct HeldQ {
    user_id: Option<String>,
    before: Option<i64>,
}

/// Legal hold: deleted posts kept while the instance's hold switch was on. Master Admin only.
/// Newest first, 200 at a time (page with `before` = the last deleted_at).
async fn admin_held(State(state): State<Shared>, auth: AuthUser, axum::extract::Query(q): axum::extract::Query<HeldQ>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden());
    }
    let rows: Vec<(String, String, Option<String>, String, Option<String>, String, i64, i64)> = sqlx::query_as(
        "SELECT h.id, h.channel_id, h.guild_id, h.author_id, u.username, h.content, h.created_at, h.deleted_at
         FROM held_messages h LEFT JOIN users u ON u.id = h.author_id
         WHERE (?1 IS NULL OR h.author_id = ?1) AND (?2 IS NULL OR h.deleted_at < ?2)
         ORDER BY h.deleted_at DESC LIMIT 200",
    )
    .bind(&q.user_id)
    .bind(q.before)
    .fetch_all(&state.db)
    .await?;
    let mut out = vec![];
    for (id, cid, gid, author, username, content, created, deleted) in rows {
        let files: Vec<String> = sqlx::query_scalar("SELECT file_id FROM held_files WHERE message_id = ?").bind(&id).fetch_all(&state.db).await?;
        out.push(json!({ "id": id, "channel_id": cid, "guild_id": gid, "author_id": author, "author": username, "content": content, "created_at": created, "deleted_at": deleted, "files": files }));
    }
    let s = crate::settings::get(&state).await;
    if q.before.is_none() {
        let l = Line::by(&auth.id, "messages", if q.user_id.is_some() { "Looked at the deleted posts kept from {target}" } else { "Looked at the deleted posts being kept" });
        (match &q.user_id { Some(u) => l.target(u), None => l }).save(&state).await;
    }
    Ok(Json(json!({ "on": s.hold_deleted, "days": s.hold_days, "messages": out })))
}

async fn admin_reset_password(State(state): State<Shared>, auth: AuthUser, Path(uid): Path<String>) -> ApiResult<Json<Value>> {
    if !auth.is_admin {
        return Err(AppError::forbidden());
    }
    if role_of(&state, &uid).await? == "master" && !auth.is_master {
        return Err(AppError::forbidden_msg("only the Master Admin can reset the Master Admin's password"));
    }
    let temp = random_token(9);
    let hash = auth::hash_password(temp.clone()).await?;
    let done = sqlx::query("UPDATE users SET password_hash = ? WHERE id = ? AND erased = 0").bind(hash).bind(&uid).execute(&state.db).await?;
    if done.rows_affected() == 0 {
        return Err(AppError::forbidden_msg("this account was deleted by an admin and can't be brought back"));
    }
    sqlx::query("DELETE FROM sessions WHERE user_id = ?").bind(&uid).execute(&state.db).await?;
    state.hub.kick_user(&uid);
    Line::by(&auth.id, "accounts", "Reset {target}'s password").target(&uid).save(&state).await;
    Ok(Json(json!({ "temporary_password": temp })))
}
