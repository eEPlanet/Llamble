mod ai;
mod api;
mod apps;
mod backup;
mod bot;
mod bugs;
mod checkin;
mod config;
mod db;
mod demo;
mod duties;
mod email;
mod error;
mod features;
mod firstsetup;
mod gateway;
mod games;
mod identity;
mod images;
mod kids;
mod models;
mod perms;
mod play;
mod pushes;
mod relay;
mod sandbox;
mod remote;
mod restrict;
mod settings;
mod shows;
mod spaces;
mod talk;
mod town;
mod soundboard;
mod state;
mod stafflog;
mod support;
mod voice_server;
mod tools;
mod tts;
mod voicebot;
mod silence;
mod whatsnew;
mod walkie;

use crate::error::{invite_code, now_ms};
use crate::state::{AppState, Hub, Shared};
use std::sync::Arc;
use std::time::Duration;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let r = rt.block_on(run());
    rt.shutdown_timeout(Duration::from_secs(10));
    r?;
    if *backup::restore::RESTART.borrow() {
        start_again()?;
    }
    Ok(())
}

/// After a restore or a move: begin again from the top, as the same process (a container stops
/// when its first process does). On Windows the tray app starts the server again.
fn start_again() -> anyhow::Result<()> {
    tracing::info!("starting again");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        kill_children();
        return Err(std::process::Command::new(std::env::current_exe()?).args(std::env::args_os().skip(1)).exec().into());
    }
    #[cfg(not(unix))]
    Ok(())
}

/// Voice and model servers we started would outlive the restart and keep their ports.
#[cfg(unix)]
fn kill_children() {
    let me = std::process::id().to_string();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let stat = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
        // "pid (name) state ppid …": the name can hold anything, so read from its end
        if stat.rsplit(')').next().and_then(|r| r.split_whitespace().nth(1)) == Some(&me) {
            // SAFETY: signals and reaps our own direct children.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, std::ptr::null_mut(), 0);
            }
        }
    }
}

async fn run() -> anyhow::Result<()> {
    // first, before anything writes to stdout. Windows: start a game or app server in its app container (sandbox_win.rs)
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("sandbox-run") {
        sandbox::win::run_helper(&std::env::args().nth(2).unwrap_or_default());
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("sandbox-selftest") {
        std::process::exit(sandbox::selftest().await);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "llamble_server=info,tower_http=warn".into()),
        )
        .init();

    if std::env::args().nth(1).as_deref() == Some("relay") {
        let _ = rustls::crypto::ring::default_provider().install_default();
        return relay::run_relay_server().await;
    }
    let cfg = config::Config::from_env();
    for d in [cfg.data_dir.clone(), cfg.files_dir(), cfg.thumbs_dir(), cfg.proxy_dir()] {
        std::fs::create_dir_all(&d)?;
    }
    let resetting = std::env::args().nth(1).as_deref() == Some("reset-password");
    if !resetting {
        // a backup being restored takes its place now, before anything opens the database
        backup::restore::at_start(&cfg.data_dir)?;
    }
    let pool = db::connect(&cfg.data_dir).await?;
    if let Some(v) = backup::transfer::moved(&cfg.data_dir).filter(|_| !resetting) {
        return run_moved(cfg, pool, v).await;
    }

    // recovery from the container's shell (TrueNAS: Apps → llamble → Shell):
    //   llamble-server reset-password            lists accounts
    //   llamble-server reset-password <username> sets a temporary password
    if resetting {
        return reset_password_cli(&pool, std::env::args().nth(2)).await;
    }

    let secret_path = cfg.data_dir.join("secret.key");
    let secret = match std::fs::read(&secret_path) {
        Ok(s) if s.len() >= 32 => s,
        _ => {
            use rand::RngCore;
            let mut s = vec![0u8; 32];
            rand::thread_rng().fill_bytes(&mut s);
            std::fs::write(&secret_path, &s)?;
            s
        }
    };

    let bot_id = bot::ensure_bot_user(&pool, &cfg.bot_name).await?;
    let state: Shared = Arc::new(AppState {
        db: pool,
        cfg: cfg.clone(),
        hub: Hub::default(),
        secret,
        bot_id,
        bot: bot::BotRuntime::default(),
        ai: ai::AiManager::default(),
        remote: remote::Remote::default(),
        voice: voice_server::VoiceServer::default(),
        settings: std::sync::RwLock::new(settings::ServerSettings::defaults(&cfg)),
        login_guard: Default::default(),
    });

    shows::migrate(&state.db).await?;
    api::highlights::migrate(&state.db).await?;
    api::news::migrate(&state.db).await?;
    api::alarms::migrate(&state.db).await?;
    api::social::migrate(&state.db).await?;
    api::notifications::migrate(&state.db).await?;
    api::safety::migrate(&state.db).await?;
    api::forum::migrate(&state.db).await?;
    api::stage::migrate(&state.db).await?;
    api::invite_cards::migrate(&state.db).await?;
    api::discover::migrate(&state.db).await?;
    api::greeting::migrate(&state.db).await?;
    api::watch::migrate(&state.db).await?;
    api::schedule::migrate(&state.db).await?;
    soundboard::migrate(&state.db).await?;
    voicebot::migrate(&state.db).await?;
    tts::migrate(&state.db).await?;
    walkie::migrate(&state.db).await?;
    talk::migrate(&state.db).await?;
    silence::migrate(&state.db).await?;
    whatsnew::migrate(&state.db).await?;
    settings::load_into_cache(&state).await;
    sandbox::clear_scratch(&state.cfg.data_dir);
    games::init(&state).await;
    apps::init(&state).await;
    spaces::init(&state).await;
    town::init(&state).await;
    restrict::migrate(&state.db).await?;
    restrict::start(state.clone());
    stafflog::migrate(&state.db).await?;
    duties::migrate(&state.db).await?;
    bugs::init(&state).await;
    support::init(&state).await;
    play::init(&state).await;
    // once: give servers made before role presets existed the standard roles
    let done: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'presets_v1'").fetch_optional(&state.db).await?;
    if done.is_none() {
        let gids: Vec<String> = sqlx::query_scalar("SELECT id FROM guilds").fetch_all(&state.db).await?;
        for g in gids {
            let _ = api::guilds::add_preset_roles(&state, &g).await;
        }
        sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES ('presets_v1', '1')").execute(&state.db).await?;
    }
    bootstrap(&state).await?;
    // the demo sandbox (app store reviewers): who is in it, and its nightly rebuild
    demo::load(&state).await;
    demo::spawn_nightly(state.clone());
    api::stage::spawn_reminders(state.clone());
    tokio::spawn(janitor(state.clone()));
    tokio::spawn(api::files::backfill_video_thumbs(state.clone()));
    tokio::spawn(ai::boot(state.clone()));
    tts::boot(state.clone()).await;
    tts::games::start(state.clone());
    voicebot::boot(state.clone());
    images::boot(state.clone());
    api::news::start(state.clone());
    checkin::start(state.clone());
    api::alarms::start(state.clone());
    api::schedule::start(state.clone());
    duties::start(state.clone());
    backup::start(state.clone());

    let app = with_web(api::router(state.clone()));
    let app = app
        .layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any))
        .layer(TraceLayer::new_for_http())
        .with_state(state.clone())
        // the app gateway answers its own CORS (phone apps send Authorization from their own origin)
        .merge(apps::gateway_routes().with_state(state.clone()))
        // the staff log: a line for each settings page that's saved
        .layer(axum::middleware::from_fn_with_state(state.clone(), stafflog::watch))
        // Llamble Play: games and voice only for players (both listeners)
        .layer(axum::middleware::from_fn_with_state(state.clone(), play::guard))
        // closed for a moment while the instance moves to another machine
        .layer(axum::middleware::from_fn(backup::transfer::guard));
    remote::init(state.clone(), app.clone());
    voice_server::refresh(state.clone());
    api::voice::watch_calls(state.clone());

    tracing::info!(
        "Llamble listening on {} (public url {}, voice {}, server llama {})",
        cfg.bind,
        cfg.public_url,
        if voice_server::enabled(&state) { "enabled" } else { "disabled" },
        cfg.llama_url.as_deref().unwrap_or("built-in")
    );
    // the plain-HTTP listener: HTTPS (remote.rs) serves the same app without this guard
    let app = app.layer(axum::middleware::from_fn_with_state(state.clone(), settings::plain_http_guard));
    let listener = tokio::net::TcpListener::bind(&cfg.bind).await?;
    // it answers: if this start was a restore, it worked
    backup::restore::healthy(&cfg.data_dir);
    serve(listener, app, shutdown()).await?;
    // everything written is in the database file itself before a restart
    state.db.close().await;
    Ok(())
}

/// Serve until asked to stop. For a restart, someone's long download doesn't hold it up.
async fn serve(listener: tokio::net::TcpListener, app: axum::Router, stop: impl std::future::Future<Output = ()> + Send + 'static) -> anyhow::Result<()> {
    let s = axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).with_graceful_shutdown(stop);
    tokio::select! {
        r = s => r?,
        _ = async {
            backup::restore::wait_restart().await;
            tokio::time::sleep(Duration::from_secs(20)).await;
        } => {}
    }
    Ok(())
}

fn with_web<S: Clone + Send + Sync + 'static>(app: axum::Router<S>) -> axum::Router<S> {
    if let Ok(web) = std::env::var("LLAMBLE_WEB_DIR") {
        let index = std::path::Path::new(&web).join("index.html");
        if index.exists() {
            tracing::info!("serving web client from {web}");
            return app.fallback_service(ServeDir::new(&web).fallback(ServeFile::new(index)));
        }
    }
    app
}

/// This instance has moved: only the page that says where to, until the Master Admin opens it again.
async fn run_moved(cfg: config::Config, pool: sqlx::SqlitePool, v: serde_json::Value) -> anyhow::Result<()> {
    tracing::warn!("this instance has moved to {}. Only the page saying so is served here.", v["to"]);
    let app = with_web(backup::transfer::moved_router(cfg.data_dir.clone(), pool.clone(), v)).layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any));
    serve(tokio::net::TcpListener::bind(&cfg.bind).await?, app, stop_asked()).await?;
    pool.close().await;
    Ok(())
}

/// Ctrl+C, the container stopping, or a restart of our own.
async fn stop_asked() {
    let ctrl_c = tokio::signal::ctrl_c();
    let again = backup::restore::wait_restart();
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
        tokio::select! { _ = ctrl_c => {}, _ = term.recv() => {}, _ = again => {} }
    }
    #[cfg(not(unix))]
    tokio::select! { _ = ctrl_c => {}, _ = again => {} }
}

async fn shutdown() {
    stop_asked().await;
    // close every app connection politely, spread out (see gateway::SHUTDOWN), then stop
    tracing::info!("stopping: closing app connections");
    let _ = gateway::SHUTDOWN.send(true);
    // app servers finish their writes (shutdown) and exit
    apps::runtime::stop_all().await;
    // every connection closes at its own random moment within the spread
    tokio::time::sleep(std::time::Duration::from_millis(gateway::SHUTDOWN_SPREAD_MS + 1000)).await;
}

async fn reset_password_cli(pool: &sqlx::SqlitePool, username: Option<String>) -> anyhow::Result<()> {
    let Some(name) = username else {
        let rows: Vec<(String, bool)> = sqlx::query_as("SELECT username, is_admin FROM users WHERE is_bot = 0 ORDER BY is_admin DESC, username").fetch_all(pool).await?;
        println!("Accounts on this server:");
        for (u, admin) in rows {
            println!("  {u}{}", if admin { "  (admin)" } else { "" });
        }
        println!("\nTo set a new temporary password:  llamble-server reset-password <username>");
        return Ok(());
    };
    let id: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE username = ? AND is_bot = 0").bind(&name).fetch_optional(pool).await?;
    let Some(id) = id else {
        anyhow::bail!("no account named {name:?}. Run `llamble-server reset-password` to list them.");
    };
    let temp = error::random_token(9);
    let hash = api::auth::hash_password(temp.clone()).await.map_err(|e| anyhow::anyhow!("{}", e.1))?;
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?").bind(hash).bind(&id).execute(pool).await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = ?").bind(&id).execute(pool).await?;
    println!("\nNew temporary password for {name}:  {temp}\n");
    println!("Sign in with it, then change it in Settings → My Account.");
    println!("(Every device signed in as {name} has been signed out.)");
    Ok(())
}

/// On a fresh install, create a one-time admin invite so the owner can sign up.
async fn bootstrap(state: &Shared) -> anyhow::Result<()> {
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_bot = 0").fetch_one(&state.db).await?;
    if users > 0 {
        return Ok(());
    }
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT code FROM invites WHERE grants_admin = 1 AND guild_id IS NULL AND uses = 0 LIMIT 1",
    )
    .fetch_optional(&state.db)
    .await?;
    let code = match existing {
        Some(c) => c,
        None => {
            let c = std::env::var("LLAMBLE_BOOTSTRAP_INVITE").ok().filter(|s| s.len() >= 6).unwrap_or_else(invite_code);
            sqlx::query("INSERT INTO invites (code, guild_id, creator_id, max_uses, grants_admin, created_at) VALUES (?, NULL, NULL, 1, 1, ?)")
                .bind(&c)
                .bind(now_ms())
                .execute(&state.db)
                .await?;
            c
        }
    };
    std::fs::write(state.cfg.data_dir.join("ADMIN_INVITE.txt"), format!("{code}\n"))?;
    tracing::warn!("================================================================");
    tracing::warn!(" No accounts yet. Open {} in a browser or the Llamble app to run setup,", state.cfg.public_url);
    tracing::warn!(" or register with this one-time admin invite code:");
    tracing::warn!("     {code}");
    tracing::warn!(" (also saved to {}/ADMIN_INVITE.txt)", state.cfg.data_dir.display());
    tracing::warn!("================================================================");
    Ok(())
}

/// Periodic cleanup: orphaned uploads, stale proxy cache, expired invites, old sessions.
async fn janitor(state: Shared) {
    // (LLAMBLE_JANITOR_S: tests don't wait an hour)
    let every = std::env::var("LLAMBLE_JANITOR_S").ok().and_then(|s| s.parse().ok()).unwrap_or(3600u64).max(1);
    let mut tick = tokio::time::interval(Duration::from_secs(every));
    loop {
        tick.tick().await;
        let day = 24 * 3600 * 1000;
        let cutoff = now_ms() - day;
        let orphans: Vec<String> = sqlx::query_scalar(
            "SELECT f.id FROM files f WHERE f.created_at < ?
             AND NOT EXISTS (SELECT 1 FROM message_attachments ma WHERE ma.file_id = f.id)
             AND NOT EXISTS (SELECT 1 FROM gifs g WHERE g.file_id = f.id)
             AND NOT EXISTS (SELECT 1 FROM users u WHERE u.avatar_file_id = f.id)
             AND NOT EXISTS (SELECT 1 FROM guilds g2 WHERE g2.icon_file_id = f.id)
             AND NOT EXISTS (SELECT 1 FROM channels c WHERE c.icon_file_id = f.id)
             AND NOT EXISTS (SELECT 1 FROM sounds s WHERE s.file_id = f.id)
             AND NOT EXISTS (SELECT 1 FROM news n WHERE n.image_file_id = f.id)
             AND NOT EXISTS (SELECT 1 FROM held_files h WHERE h.file_id = f.id)",
        )
        .bind(cutoff)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        for id in &orphans {
            let _ = tokio::fs::remove_file(api::files::file_path(&state, id)).await;
            let _ = tokio::fs::remove_file(api::files::thumb_path(&state, id)).await;
            let _ = sqlx::query("DELETE FROM files WHERE id = ?").bind(id).execute(&state.db).await;
        }
        if !orphans.is_empty() {
            tracing::info!("janitor: removed {} orphaned uploads", orphans.len());
        }
        let _ = sqlx::query("DELETE FROM invites WHERE expires_at IS NOT NULL AND expires_at < ?").bind(now_ms()).execute(&state.db).await;
        // legal hold: erase held posts once their time is up
        let hold_ms = settings::get(&state).await.hold_days as i64 * day;
        let _ = sqlx::query("DELETE FROM held_messages WHERE deleted_at < ?").bind(now_ms() - hold_ms).execute(&state.db).await;
        let _ = sqlx::query("DELETE FROM held_files WHERE message_id NOT IN (SELECT id FROM held_messages)").execute(&state.db).await;
        let removed = api::messages::apply_retention(&state).await;
        if removed > 0 {
            tracing::info!("auto-delete: removed {removed} old messages");
        }
        stafflog::purge(&state).await;
        duties::purge(&state).await;
        let vm = features::clean_up_voicemail(&state).await;
        if vm > 0 {
            tracing::info!("Calls are off: removed {vm} voicemails");
        }
        let walkies = walkie::clean_up(&state).await;
        if walkies > 0 {
            tracing::info!("Walkie: removed {walkies} old recordings");
        }
        let _ = sqlx::query("DELETE FROM sessions WHERE last_seen < ?").bind(now_ms() - 90 * day).execute(&state.db).await;
        let _ = sqlx::query("DELETE FROM embed_cache WHERE fetched_at < ?").bind(now_ms() - 7 * day).execute(&state.db).await;
        if let Ok(mut rd) = tokio::fs::read_dir(state.cfg.proxy_dir()).await {
            while let Ok(Some(e)) = rd.next_entry().await {
                if let Ok(m) = e.metadata().await {
                    if m.modified().ok().and_then(|t| t.elapsed().ok()).map(|d| d > Duration::from_secs(7 * 86400)).unwrap_or(false) {
                        let _ = tokio::fs::remove_file(e.path()).await;
                    }
                }
            }
        }
    }
}
