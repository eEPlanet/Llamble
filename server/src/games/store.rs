//! The link to your Llamble account (llamble.com; the store is part of it). Turning games on
//! means linking: this Llamble registers its identity (see crate::identity), and the store
//! gives it a token and the store's public key (the only key games are checked against). Then
//! staff add games from the store with one click, and members can suggest games to them.
//! Only free games belong to this Llamble. A paid game can be added once someone here who owns
//! it has linked their own account (account.rs): their copies and the seat packs they lend are
//! what let people play it.

use crate::api::notifications::{clear_ref, notify_once};
use super::{manager, require_enabled};
use crate::error::{new_id, now_ms, random_token, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, Query, State};
use axum::response::Html;
use axum::Json;
use dashmap::DashMap;
use ed25519_dalek::VerifyingKey;
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};

/// The store's address (LLAMBLE_STORE_URL changes it, for tests and staging).
/// A player's download link for one build of a game this Llamble has, from the store (the
/// Llamble signs in as itself; no player is named). Same shape as play_url's answer, plus
/// `server`: the address the url and base are on.
pub async fn player_link(state: &Shared, package: &str, version: &str, platform: &str) -> ApiResult<Value> {
    let t = token(state).await?;
    let r = http()
        .post(format!("{}/api/instance/play", store_url()))
        .bearer_auth(&t)
        .json(&json!({ "package": package, "version": version, "platform": platform }))
        .send()
        .await
        .map_err(|_| AppError::bad("Couldn't reach the Llamble Store for the game's files"))?;
    let ok = r.status().is_success();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if !ok {
        return Err(AppError::bad(v["error"].as_str().unwrap_or("The Llamble Store didn't send the game's files")));
    }
    Ok(json!({ "url": v["url"], "base": v["base"], "server": store_url(), "entry": v["entry"], "version": v["version"], "platform": v["platform"], "size": v["size"], "from": "store" }))
}

pub fn store_url() -> String {
    std::env::var("LLAMBLE_STORE_URL").unwrap_or_else(|_| "https://store.llamble.com".into()).trim_end_matches('/').to_string()
}

async fn get_kv(state: &Shared, k: &str) -> Option<String> {
    sqlx::query_scalar("SELECT v FROM game_store WHERE k = ?").bind(k).fetch_optional(&state.db).await.ok().flatten()
}

async fn set_kv(state: &Shared, k: &str, v: Option<&str>) {
    match v {
        Some(v) => {
            let _ = sqlx::query("INSERT OR REPLACE INTO game_store (k, v) VALUES (?, ?)").bind(k).bind(v).execute(&state.db).await;
        }
        None => {
            let _ = sqlx::query("DELETE FROM game_store WHERE k = ?").bind(k).execute(&state.db).await;
        }
    }
}

/// The link, if there is one: {instance, token, account, name}.
pub async fn linked(state: &Shared) -> Option<Value> {
    get_kv(state, "link").await.and_then(|v| serde_json::from_str(&v).ok())
}

/// The store's public key (learned when linking).
pub async fn key(state: &Shared) -> Option<VerifyingKey> {
    let k = get_kv(state, "key").await?;
    VerifyingKey::from_bytes(&super::decode_key(&k)?).ok()
}

async fn staff_ids(state: &Shared, admins: bool) -> Vec<String> {
    let q = if admins { "SELECT id FROM users WHERE instance_role IN ('master','admin') AND is_bot = 0" } else { "SELECT id FROM users WHERE instance_role = 'master' AND is_bot = 0" };
    sqlx::query_scalar(q).fetch_all(&state.db).await.unwrap_or_default()
}

/// Everyone who manages games here (see super::manager).
pub async fn manager_ids(state: &Shared) -> Vec<String> {
    let s = state.s();
    let mut ids = staff_ids(state, s.games_admins_manage).await;
    ids.extend(s.game_managers);
    ids.sort();
    ids.dedup();
    ids
}

/// Everyone who approves lent seat packs here (see super::approver).
pub async fn approver_ids(state: &Shared) -> Vec<String> {
    let s = state.s();
    let mut ids = staff_ids(state, s.games_admins_manage).await;
    if s.games_managers_approve {
        ids.extend(s.game_managers);
    }
    ids.sort();
    ids.dedup();
    ids
}

pub(crate) async fn token(state: &Shared) -> ApiResult<String> {
    linked(state).await.and_then(|l| l["token"].as_str().map(str::to_string)).ok_or_else(|| AppError::bad("Link this Llamble to your Llamble account first"))
}

pub(crate) fn http() -> reqwest::Client {
    reqwest::Client::builder().timeout(std::time::Duration::from_secs(120)).build().unwrap_or_default()
}

// ---------------------------------------------------------------- staff settings

pub async fn admin_get(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let l = linked(&state).await;
    let s = state.s();
    let mut managers = vec![];
    for id in &s.game_managers {
        if let Ok(u) = crate::models::get_user(&state.db, id).await {
            managers.push(json!({ "id": id, "name": u.display_name, "username": u.username }));
        }
    }
    let suggestions: Vec<(String, String, String, String, String, i64, i64)> =
        sqlx::query_as("SELECT g.id, g.slug, g.title, COALESCE(NULLIF(u.display_name, ''), u.username), g.note, g.created_at, (SELECT COUNT(DISTINCT owner_id) FROM game_licenses l WHERE l.package_id = g.package AND l.owner_kind = 'user') FROM game_suggestions g JOIN users u ON u.id = g.user_id WHERE g.declined = 0 ORDER BY g.created_at DESC LIMIT 50")
            .fetch_all(&state.db)
            .await?;
    Ok(Json(json!({
        "enabled": s.games_enabled, "admin": auth.is_admin, "master": auth.is_master, "store_url": store_url(),
        "admins_manage": s.games_admins_manage, "managers_approve": s.games_managers_approve,
        "linked": l.map(|l| json!({ "account": l["account"], "name": l["name"] })),
        "instance_id": crate::identity::get(&state).await.id,
        "autojoin": s.game_waitlist_autojoin, "managers": managers, "max_rating": s.games_max_rating,
        "hosting": s.games_hosting, "relay_only": s.games_relay_only, "hosting_exceptions": s.games_hosting_exceptions,
        "updates": s.games_updates, "lobby_reach": s.games_lobby_reach, "warm_minutes": s.games_warm_minutes, "lobby_idle_minutes": s.games_lobby_idle_minutes,
        "suggestions": suggestions.into_iter().map(|(id, slug, title, by, note, at, owners)| json!({ "id": id, "slug": slug, "title": title, "by": by, "note": note, "at": at, "owners": owners })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct AdminPut {
    pub enabled: Option<bool>,
    pub autojoin: Option<bool>,
    /// usernames (Master Admin only)
    pub managers: Option<Vec<String>>,
    /// Master Admin only
    pub admins_manage: Option<bool>,
    /// Master Admin only
    pub managers_approve: Option<bool>,
    /// the highest game rating allowed here (Master Admin only)
    pub max_rating: Option<String>,
    /// Game hosting on this Llamble: llamble | players | both (who may turn games on or off)
    pub hosting: Option<String>,
    /// player-hosted matches always relayed here
    pub relay_only: Option<bool>,
    /// with "players": games that may still run here ("package" or "package/game")
    pub hosting_exceptions: Option<Vec<String>>,
    /// new versions of installed games: "auto" (between matches) or "ask" (managers press Update)
    pub updates: Option<String>,
    /// where open lobbies may show: any of "here", "sisters", "network"
    pub lobby_reach: Option<Vec<String>>,
    /// a warm lobby stops keeping the game running after this many minutes without a Start
    pub warm_minutes: Option<u32>,
    /// a quiet lobby asks "Still here?" after this many minutes (0: never closes by itself)
    pub lobby_idle_minutes: Option<u32>,
}

pub async fn admin_put(State(state): State<Shared>, auth: AuthUser, Json(r): Json<AdminPut>) -> ApiResult<Json<Value>> {
    if !super::manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    if r.max_rating.is_some() && !auth.is_master {
        return Err(AppError::forbidden_msg("Only the Master Admin sets the highest rating"));
    }
    if (r.managers.is_some() || r.admins_manage.is_some() || r.managers_approve.is_some()) && !auth.is_master {
        return Err(AppError::forbidden_msg("Only the Master Admin decides who manages games"));
    }
    super::hosting::check_instance(r.hosting.as_deref(), r.hosting_exceptions.as_deref())?;
    if (r.enabled.is_some() || r.hosting.is_some() || r.relay_only.is_some() || r.hosting_exceptions.is_some() || r.updates.is_some() || r.lobby_reach.is_some() || r.warm_minutes.is_some() || r.lobby_idle_minutes.is_some()) && !(auth.is_master || (auth.is_admin && state.s().games_admins_manage)) {
        return Err(AppError::forbidden_msg("Only the Master Admin (or admins they allow) turns games on or off"));
    }
    let mut s = state.s();
    let before = json!(s);
    if let Some(on) = r.enabled {
        if on && linked(&state).await.is_none() {
            return Err(AppError::bad("Link this Llamble to your Llamble account first"));
        }
        s.games_enabled = on;
    }
    if let Some(a) = r.autojoin {
        s.game_waitlist_autojoin = a;
    }
    if let Some(h) = r.hosting {
        s.games_hosting = h;
    }
    if let Some(u) = r.updates {
        if u != "auto" && u != "ask" {
            return Err(AppError::bad("Game updates are auto or ask"));
        }
        s.games_updates = u;
    }
    if let Some(x) = r.relay_only {
        s.games_relay_only = x;
    }
    if let Some(reach) = r.lobby_reach {
        if reach.iter().any(|x| !super::lobby::REACHES.contains(&x.as_str())) {
            return Err(AppError::bad("Open lobbies reach this Llamble, sister Llambles or the network"));
        }
        s.games_lobby_reach = super::lobby::REACHES.iter().filter(|x| reach.iter().any(|y| y == *x)).map(|x| x.to_string()).collect();
    }
    if let Some(w) = r.warm_minutes {
        if !(1..=240).contains(&w) {
            return Err(AppError::bad("Pick 1 to 240 minutes"));
        }
        s.games_warm_minutes = w;
    }
    if let Some(m) = r.lobby_idle_minutes {
        if m != 0 && !(5..=240).contains(&m) {
            return Err(AppError::bad("Pick 5 to 240 minutes, or never"));
        }
        s.games_lobby_idle_minutes = m;
    }
    if let Some(e) = r.hosting_exceptions {
        s.games_hosting_exceptions = e.into_iter().map(|x| x.trim().to_string()).collect();
    }
    if let Some(names) = r.managers {
        let mut ids = vec![];
        for n in names.iter().take(50) {
            let id: Option<String> = sqlx::query_scalar("SELECT id FROM users WHERE lower(username) = lower(?) AND is_bot = 0 AND is_kid = 0").bind(n.trim()).fetch_optional(&state.db).await?;
            ids.push(id.ok_or_else(|| AppError::bad(format!("Nobody here is called {n}")))?);
        }
        s.game_managers = ids;
    }
    if let Some(a) = r.admins_manage {
        s.games_admins_manage = a;
    }
    if let Some(a) = r.managers_approve {
        s.games_managers_approve = a;
    }
    if let Some(m) = r.max_rating {
        if !super::RATINGS.contains(&m.as_str()) {
            return Err(AppError::bad("Pick one of the ratings"));
        }
        s.games_max_rating = m;
    }
    crate::settings::save(&state, &s).await?;
    crate::stafflog::settings_changed(&state, &auth.id, &before, &json!(s)).await;
    super::announce(&state).await;
    let online = state.hub.online_users();
    state.hub.send_users(&online, "CONFIG_UPDATE", &json!({ "games": { "on": s.games_enabled } }));
    admin_get(State(state), auth).await
}

// ---------------------------------------------------------------- linking

/// state nonce -> (from the first-time setup, when)
static PENDING: Lazy<DashMap<String, (bool, i64)>> = Lazy::new(Default::default);

#[derive(Deserialize)]
pub struct LinkReq {
    /// this server's address as the person's browser reaches it
    pub server: String,
    /// from the first-time setup or its reminder: games come on only if they said they want them
    #[serde(default)]
    pub setup: bool,
}

/// Where to send the admin's browser to sign in to the store and link this Llamble.
pub async fn link_start(State(state): State<Shared>, auth: AuthUser, Json(r): Json<LinkReq>) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden_msg("Only the Master Admin links this Llamble to a Llamble account"));
    }
    let server = r.server.trim().trim_end_matches('/');
    if !(server.starts_with("https://") || server.starts_with("http://")) {
        return Err(AppError::bad("bad server address"));
    }
    let nonce = random_token(18);
    let now = now_ms();
    PENDING.retain(|_, (_, t)| now - *t < 30 * 60 * 1000);
    PENDING.insert(nonce.clone(), (r.setup, now));
    // who we are: the ID (a hash of our public key), the key, and a signature that proves we
    // hold its secret half. The name is a label; it starts as our address.
    let me = crate::identity::get(&state).await;
    let ret = format!("{server}/api/games/store/linked");
    let sig = me.sign(&format!("llamble-link\n{}\n{server}\n{ret}\n{nonce}", me.id));
    let enc = |s: &str| percent_encode(s);
    Ok(Json(json!({
        "url": format!(
            "{}/link?name={}&address={}&id={}&key={}&sig={}&return={}&state={}",
            store_url(),
            enc(&crate::identity::default_name(server)),
            enc(server),
            enc(&me.id),
            enc(&me.public),
            enc(&sig),
            enc(&ret),
            enc(&nonce)
        )
    })))
}

pub(crate) fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[derive(Deserialize)]
pub struct LinkedQ {
    pub code: String,
    pub state: String,
}

pub(crate) fn done_page(title: &str, text: &str) -> Html<String> {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    Html(format!(
        r#"<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width"><title>{t}</title><body style="font:17px system-ui;background:#192233;color:#eef1f7;display:grid;place-items:center;min-height:90vh"><div style="max-width:440px;text-align:center"><h1>{t}</h1><p>{x}</p></div>"#,
        t = esc(title),
        x = esc(text)
    ))
}

/// The store sends the admin's browser back here with a one-time code.
pub async fn link_done(State(state): State<Shared>, Query(q): Query<LinkedQ>) -> Html<String> {
    let Some((_, (setup, at))) = PENDING.remove(&q.state) else {
        return done_page("That didn't work", "This link is old or was already used. Start again from Llamble's settings.");
    };
    if now_ms() - at > 30 * 60 * 1000 {
        return done_page("That took too long", "Start again from Llamble's settings.");
    }
    let r = http().post(format!("{}/api/link/exchange", store_url())).json(&json!({ "code": q.code })).send().await;
    let Ok(r) = r else { return done_page("Couldn't reach the store", "Check this Llamble can reach the internet, then try again.") };
    let Ok(v) = r.json::<Value>().await else { return done_page("That didn't work", "The store's answer wasn't readable. Try again.") };
    let (Some(token), Some(key)) = (v["token"].as_str(), v["key"].as_str()) else {
        return done_page("That didn't work", v["error"].as_str().unwrap_or("The store refused the link. Try again."));
    };
    if super::decode_key(key).is_none() {
        return done_page("That didn't work", "The store's key wasn't valid.");
    }
    set_kv(&state, "key", Some(key)).await;
    set_kv(&state, "link", Some(&json!({ "instance": v["instance"], "token": token, "account": v["account"], "name": v["name"] }).to_string())).await;
    crate::features::set_linked(true);
    // from the first-time setup: games come on only if they said they want them
    let games = !setup || crate::firstsetup::load(&state).await.games;
    let mut s = state.s();
    s.games_enabled = games;
    // (tells every app what's on now: games, and any apps)
    let _ = crate::settings::save(&state, &s).await;
    super::announce(&state).await;
    crate::apps::announce(&state).await;
    super::account::sync_lends(&state).await;
    done_page("Linked", if games { "This instance is linked to your Llamble account, and games are on. You can close this and go back to Llamble." } else { "This instance is linked to your Llamble account. You can close this and go back to Llamble." })
}

pub async fn unlink(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !auth.is_master {
        return Err(AppError::forbidden_msg("Only the Master Admin unlinks this Llamble"));
    }
    // members' own links end too (seat packs they lent here go back to them)
    super::account::unlink_everyone(&state).await;
    if let Ok(t) = token(&state).await {
        let _ = http().post(format!("{}/api/instance/unlink", store_url())).bearer_auth(t).send().await;
    }
    set_kv(&state, "link", None).await;
    crate::features::set_linked(false); // (apps go too, with their data kept)
    let mut s = state.s();
    s.games_enabled = false;
    crate::settings::save(&state, &s).await?;
    super::announce(&state).await;
    let online = state.hub.online_users();
    state.hub.send_users(&online, "CONFIG_UPDATE", &json!({ "games": { "on": false } }));
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- getting games

/// The store's games: which are here, which this Llamble has, what's free.
pub async fn browse(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let cat: Value = http().get(format!("{}/api/catalog", store_url())).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?.json().await.map_err(|_| AppError::bad("The store's answer wasn't readable"))?;
    let mut installed: Vec<String> = sqlx::query_scalar("SELECT DISTINCT id FROM game_packages").fetch_all(&state.db).await?;
    installed.extend(crate::apps::installed_ids(&state).await);
    let hosted: Vec<String> = sqlx::query_scalar("SELECT id FROM game_packages WHERE active = 1 AND json_extract(manifest, '$.hosted_only') = 1").fetch_all(&state.db).await?;
    // what people here own (from their linked Llamble accounts): an owner's game may be added,
    // so they can host it together (Bran, Jan 2)
    let held: Vec<(String, Option<String>)> = sqlx::query_as("SELECT DISTINCT package_id, owner_id FROM game_licenses WHERE owner_kind != 'instance' AND source != 'file'").fetch_all(&state.db).await?;
    let items: Vec<Value> = cat["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        // games, and add-ons for them (installed beside their base game)
        .filter(|i| i["kind"] == "game" || i["kind"] == "addon")
        .map(|mut i| {
            let here = i["package"].as_str().map(|p| installed.iter().any(|x| x == p)).unwrap_or(false);
            i["installed"] = json!(here);
            let pkg = i["package"].as_str().unwrap_or_default().to_string();
            i["hosted_only"] = json!(hosted.contains(&pkg));
            i["mine"] = json!(held.iter().any(|(p, o)| *p == pkg && o.as_deref() == Some(auth.id.as_str())));
            i["owned_here"] = json!(held.iter().any(|(p, _)| *p == pkg));
            i
        })
        .collect();
    let linked = super::account::member_token(&state, &auth.id).await.is_some();
    Ok(Json(json!({ "items": items, "manager": manager(&state, &auth), "kid": auth.is_kid, "linked": linked, "store_url": store_url() })))
}

#[derive(Deserialize)]
pub struct InstallReq {
    pub slug: String,
    /// add it only to host it on players' PCs (someone who owns it; no server is kept here)
    #[serde(default)]
    pub host: bool,
}

/// One click: the store adds the game to this Llamble (free games), sends its signed package,
/// and it's installed.
pub async fn install(State(state): State<Shared>, auth: AuthUser, Json(r): Json<InstallReq>) -> ApiResult<Json<Value>> {
    // apps and space types don't need games to be on; which one this is shows in the package
    if crate::features::kind_off("app").is_some() {
        require_enabled(&state)?;
    }
    // Bran, Dec 24: an admin's OK is needed only when a server or referee goes on this Llamble.
    // Anyone (not a kid account) may add a free game with nothing to run here for everyone:
    // checked below on what the store sends (no files for this Llamble at all).
    let is_manager = manager(&state, &auth);
    if !is_manager && auth.is_kid {
        return Err(AppError::forbidden_msg("Ask a parent or an admin to add this game"));
    }
    let t = token(&state).await?;
    let c = http();
    let got = c.post(format!("{}/api/instance/get", store_url())).bearer_auth(&t).json(&json!({ "slug": r.slug })).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    let status = got.status();
    let got: Value = got.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(AppError::bad(got["error"].as_str().unwrap_or("The store didn't add the game").to_string()));
    }
    // only what this Llamble runs (Bran, Dec 24): the signed manifest and any server or referee;
    // players get their own build from the store (play_url)
    let pkg = c.get(format!("{}/api/instance/package/{}?parts=server", store_url(), r.slug)).bearer_auth(&t).send().await.map_err(|_| AppError::bad("Couldn't download the game"))?;
    if !pkg.status().is_success() {
        return Err(AppError::bad("The store didn't send the game"));
    }
    let bytes = pkg.bytes().await.map_err(|_| AppError::bad("The download didn't finish"))?;
    match kind_of(&bytes).as_str() {
        k @ ("app" | "space") => {
            if let Some(why) = crate::features::kind_off(if k == "app" { "app" } else { "space_type" }) {
                return Err(AppError::forbidden_msg(why));
            }
        }
        _ => require_enabled(&state)?,
    }
    if r.host {
        return add_to_host(&state, &auth, &r.slug, &bytes).await;
    }
    if !is_manager && !nothing_to_run(&bytes) {
        return Err(AppError::forbidden_msg("This game runs a server or referee on this Llamble, so an admin adds it. Suggest it to them."));
    }
    let info = super::install_bytes(&state, &auth.id, &bytes).await?;
    // an instance license only comes with a beta it's in without anyone here owning the game;
    // free games need none, and paid ones are licensed to the people here who own them
    if got["license"].is_object() {
        if let Ok(p) = super::verify_license(&state, &got["license"]).await {
            if !p["free"].as_bool().unwrap_or(false) && p["for"].as_str() == Some("instance") {
                let _ = super::save_license(&state, &got["license"], &p, None).await;
            }
        }
    }
    // the request is dealt with: clear the admins' notice and tell whoever asked
    let asked: Vec<(String, String)> = sqlx::query_as("SELECT user_id, title FROM game_suggestions WHERE slug = ?").bind(&r.slug).fetch_all(&state.db).await.unwrap_or_default();
    let _ = sqlx::query("DELETE FROM game_suggestions WHERE slug = ?").bind(&r.slug).execute(&state.db).await;
    clear_request(&state, &r.slug).await;
    for (user, title) in asked {
        if user != auth.id {
            notify_once(&state, &user, "game_added", &format!("game:{}", r.slug), json!({ "title": title })).await;
        }
    }
    Ok(Json(info))
}

/// "Host on my PC": someone who owns a game adds it so friends can play while no admin has
/// added its server. Nothing of it runs or is kept here but the signed manifest, so it needs
/// no admin. Requests to add the server stay open.
async fn add_to_host(state: &Shared, auth: &AuthUser, slug: &str, bytes: &[u8]) -> ApiResult<Json<Value>> {
    if auth.is_kid {
        return Err(AppError::forbidden_msg("Ask a parent or an admin to add this game"));
    }
    let package = manifest_id(bytes).ok_or_else(|| AppError::bad("The store didn't send the game"))?;
    let owns: Option<i64> = sqlx::query_scalar("SELECT 1 FROM game_licenses WHERE package_id = ? AND owner_kind = 'user' AND owner_id = ?").bind(&package).bind(&auth.id).fetch_optional(&state.db).await?;
    if owns.is_none() {
        return Err(AppError::forbidden_msg("Only someone who owns this game can host it before an admin adds it"));
    }
    if let Some((_, m)) = super::active(state, &package).await {
        if m["hosted_only"].as_bool() != Some(true) {
            return Err(AppError::bad("It's already added here"));
        }
    }
    let info = super::install_bytes_as(state, &auth.id, bytes, Some(slug)).await?;
    if let Some((_, m)) = super::active(state, &package).await {
        flag_hosted_use(state, &auth.id, &package, &m).await;
    }
    Ok(Json(info))
}

fn manifest_id(bytes: &[u8]) -> Option<String> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let mut buf = vec![];
    z.by_name("llamble-game.json").ok()?.read_to_end(&mut buf).ok()?;
    serde_json::from_slice::<Value>(&buf).ok()?["id"].as_str().map(str::to_string)
}

/// How many people here own a copy of a game.
async fn owners(state: &Shared, package: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(DISTINCT owner_id) FROM game_licenses WHERE package_id = ? AND owner_kind = 'user'").bind(package).fetch_one(&state.db).await.unwrap_or(0)
}

/// The part of a game the store sent this Llamble has no files at all: no server, no referee,
/// no data (only the signed manifest). The manifest must agree: no game server named.
/// What a package is, from its manifest: "game" (or nothing), "app", "space"…
fn kind_of(bytes: &[u8]) -> String {
    use std::io::Read;
    let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else { return String::new() };
    for name in ["llamble-game.json", "llamble-app.json"] {
        let mut buf = vec![];
        if z.by_name(name).is_ok_and(|mut f| f.read_to_end(&mut buf).is_ok()) {
            let m: Value = serde_json::from_slice(&buf).unwrap_or_default();
            return if crate::spaces::is_space(&m) { "space".into() } else { m["kind"].as_str().unwrap_or_default().to_string() };
        }
    }
    String::new()
}

fn nothing_to_run(bytes: &[u8]) -> bool {
    use std::io::Read;
    let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else { return false };
    if (0..z.len()).any(|i| z.by_index(i).map(|e| e.name().starts_with("files/") && !e.is_dir()).unwrap_or(true)) {
        return false;
    }
    let mut buf = vec![];
    let Ok(mut f) = z.by_name("llamble-game.json") else { return false };
    if f.read_to_end(&mut buf).is_err() {
        return false;
    }
    let Ok(m) = serde_json::from_slice::<Value>(&buf) else { return false };
    let none = |v: &Value| v.is_null() || v.as_str() == Some("none") || v["type"].as_str() == Some("none");
    m["kind"].as_str().is_none_or(|k| k == "game") && m.get("for").is_none() && none(&m["server"]) && m["games"].as_array().is_some_and(|g| g.iter().all(|g| g["server"].is_null() || g["server"].as_str() == Some("none")))
}

/// Player files older installs left on this Llamble (Bran, Dec 24: a Llamble keeps only what it
/// runs). Only games the store knows (they play from the store now), never add-ons, apps, space
/// types or a game with add-ons here (their files load beside the game's from this Llamble).
async fn leftovers(state: &Shared) -> Vec<(String, String, String, std::path::PathBuf, u64)> {
    let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT id, version, manifest FROM game_packages").fetch_all(&state.db).await.unwrap_or_default();
    let known: Vec<String> = sqlx::query_scalar("SELECT package FROM game_store_info").fetch_all(&state.db).await.unwrap_or_default();
    let manifests: Vec<Value> = rows.iter().filter_map(|(_, _, m)| serde_json::from_str(m).ok()).collect();
    let mut out = vec![];
    for (id, version, m) in &rows {
        let Ok(m) = serde_json::from_str::<Value>(m) else { continue };
        if m["kind"].as_str().is_some_and(|k| k != "game") || m.get("for").is_some() || crate::spaces::is_space(&m) || !known.contains(id) {
            continue;
        }
        if manifests.iter().any(|x| x["for"].as_str() == Some(id.as_str())) {
            continue;
        }
        let dir = super::package_dir(state, id, version).join("files").join("client");
        let bytes = dir_size(&dir);
        if bytes > 0 {
            out.push((id.clone(), version.clone(), m["name"].as_str().unwrap_or(id).to_string(), dir, bytes));
        }
    }
    out
}

fn dir_size(d: &std::path::Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(d) else { return 0 };
    rd.flatten().map(|e| match e.file_type() {
        Ok(t) if t.is_dir() => dir_size(&e.path()),
        Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
        _ => 0,
    }).sum()
}

/// (managers) How much space player files from older installs take here.
pub async fn space(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let l = leftovers(&state).await;
    let total: u64 = l.iter().map(|x| x.4).sum();
    Ok(Json(json!({ "bytes": total, "games": l.iter().map(|(id, v, name, _, b)| json!({ "id": id, "version": v, "name": name, "bytes": b })).collect::<Vec<_>>() })))
}

/// (managers) Free up space: removes those player files. The games keep working: players get
/// their build from the store, like any game added since Dec 24.
pub async fn space_free(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    let mut freed = 0u64;
    let mut games = vec![];
    for (id, _, _, dir, bytes) in leftovers(&state).await {
        if tokio::fs::remove_dir_all(&dir).await.is_ok() {
            freed += bytes;
            games.push(id);
        }
    }
    tracing::info!("{} freed {} bytes of player files ({})", auth.id, freed, games.join(", "));
    Ok(Json(json!({ "freed": freed, "games": games })))
}

#[derive(Deserialize)]
pub struct MineReq {
    pub slug: String,
}

/// "Just for me" in Get games (Bran, Dec 24): the game goes into your own Llamble account as your
/// copy (free one-player games; a paid one opens its store page), and it plays from the store on
/// your device. Nothing is added to this Llamble.
pub async fn mine(State(state): State<Shared>, auth: AuthUser, Json(r): Json<MineReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    let Some(t) = super::account::member_token(&state, &auth.id).await else { return Err(AppError::bad("Link your Llamble account first (My Settings → Llamble account)")) };
    let res = http().post(format!("{}/api/member/get", store_url())).bearer_auth(&t).json(&json!({ "slug": r.slug })).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if status.as_u16() == 402 {
        return Ok(Json(json!({ "buy": v["url"] })));
    }
    if !status.is_success() {
        return Err(AppError::bad(v["error"].as_str().unwrap_or("The store didn't add it to your account").to_string()));
    }
    Ok(Json(json!({ "slug": r.slug, "owned": true })))
}

#[derive(Deserialize)]
pub struct SuggestReq {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub package: String,
}

/// A member suggests a game to the people who can add it.
pub async fn suggest(State(state): State<Shared>, auth: AuthUser, Json(r): Json<SuggestReq>) -> ApiResult<Json<Value>> {
    require_enabled(&state)?;
    if auth.is_kid {
        return Err(AppError::forbidden());
    }
    // asking again about one still waiting reminds the admins, at most once a day
    let last: Option<i64> = sqlx::query_scalar("SELECT created_at FROM game_suggestions WHERE slug = ? AND user_id = ? AND declined = 0").bind(&r.slug).bind(&auth.id).fetch_optional(&state.db).await?;
    if last.is_some_and(|t| now_ms() - t < 24 * 3600 * 1000) {
        return Ok(Json(json!({ "ok": true, "already": true })));
    }
    let package: String = r.package.chars().take(120).collect();
    flag(&state, &auth.id, &r.slug, &r.title, &package, &r.note).await?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn dismiss_suggestion(State(state): State<Shared>, auth: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    if !manager(&state, &auth) {
        return Err(AppError::forbidden());
    }
    // `id` is one request, or a game's address (every request for it, from the notice)
    let slug: Option<String> = sqlx::query_scalar("SELECT slug FROM game_suggestions WHERE id = ? OR slug = ?").bind(&id).bind(&id).fetch_optional(&state.db).await?;
    let asked: Vec<(String, String, String)> = sqlx::query_as("SELECT user_id, slug, title FROM game_suggestions WHERE (id = ? OR slug = ?) AND declined = 0").bind(&id).bind(&id).fetch_all(&state.db).await?;
    sqlx::query("UPDATE game_suggestions SET declined = 1 WHERE id = ? OR slug = ?").bind(&id).bind(&id).execute(&state.db).await?;
    for (user, slug, title) in asked {
        notify_once(&state, &user, "game_declined", &format!("game:{slug}"), json!({ "title": title })).await;
    }
    if let Some(slug) = slug {
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM game_suggestions WHERE slug = ? AND declined = 0").bind(&slug).fetch_one(&state.db).await?;
        if left == 0 {
            clear_request(&state, &slug).await;
        }
    }
    Ok(Json(json!({ "ok": true })))
}

/// Take a game's add request off every admin's Notifications.
async fn clear_request(state: &Shared, slug: &str) {
    for id in manager_ids(state).await {
        clear_ref(state, &id, "game_request", &format!("game:{slug}")).await;
    }
}

/// Record that someone wants a game (or its server) added, and tell the people who can. The
/// request stays until it's added; turned down, it stays counted but waits to be asked again.
async fn flag(state: &Shared, user: &str, slug: &str, title: &str, package: &str, note: &str) -> ApiResult<()> {
    let slug: String = slug.chars().take(80).collect();
    let title: String = title.chars().take(80).collect();
    sqlx::query("DELETE FROM game_suggestions WHERE slug = ? AND user_id = ?").bind(&slug).bind(user).execute(&state.db).await?;
    sqlx::query("INSERT INTO game_suggestions (id, slug, title, user_id, note, created_at, package) VALUES (?, ?, ?, ?, ?, ?, ?)")
        .bind(new_id())
        .bind(&slug)
        .bind(&title)
        .bind(user)
        .bind(note.chars().take(300).collect::<String>())
        .bind(now_ms())
        .bind(package)
        .execute(&state.db)
        .await?;
    let ids = manager_ids(state).await;
    let name = crate::models::get_user(&state.db, user).await.map(|u| u.display_name).unwrap_or_default();
    let n = owners(state, package).await;
    let asking: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM game_suggestions WHERE slug = ?").bind(&slug).fetch_one(&state.db).await.unwrap_or(1);
    // a notice that stays until an admin adds it or turns it down (a pop-up alone is missed)
    for id in &ids {
        notify_once(state, id, "game_request", &format!("game:{slug}"), json!({ "slug": slug, "title": title, "by": name, "owners": n, "asking": asking })).await;
    }
    state.hub.send_users(&ids, "GAME_SUGGESTION", &json!({ "slug": slug, "title": title, "by": name }));
    Ok(())
}

/// Someone is using a game that's only hosted on players' PCs: flag it once for them.
pub async fn flag_hosted_use(state: &Shared, user: &str, package: &str, m: &Value) {
    let Some(slug) = m["hosted_slug"].as_str() else { return };
    if manager_ids(state).await.iter().any(|x| x == user) {
        return;
    }
    let seen: Option<i64> = sqlx::query_scalar("SELECT 1 FROM game_suggestions WHERE slug = ? AND user_id = ?").bind(slug).bind(user).fetch_optional(&state.db).await.ok().flatten();
    if seen.is_none() {
        let _ = flag(state, user, slug, m["name"].as_str().unwrap_or(slug), package, "").await;
    }
}
