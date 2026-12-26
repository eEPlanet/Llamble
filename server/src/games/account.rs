//! Your own Llamble account, linked here (My Settings → Llamble account).
//!
//! What a person buys is theirs, not this Llamble's. Once the Master Admin has linked this
//! Llamble (store.rs, which turns games on), every member (not kids) can link their own
//! llamble.com account here too. The flow is like the Llamble's own link: this Llamble signs a
//! request with its key (crate::identity) that carries the member's ID here (opaque: a keyed
//! hash of their user ID, so it means nothing anywhere else), the browser goes to the store,
//! the member signs in and confirms, the store sends back a one-time code, and this Llamble
//! trades it for the member's token.
//!
//! With that token this Llamble gets the member's own games and seat packs as store-signed
//! licenses (personal licenses: they play here on their own copy without using a seat), on
//! link, on Refresh, and every 6 hours (LLAMBLE_GAME_ACCOUNT_SYNC_S changes it). Each sync
//! replaces that member's synced licenses entirely. License files aren't added by hand any
//! more; ones added before stay and are marked legacy.
//!
//! Lending a seat pack: the member offers it here (the store records the lend at once, so the
//! same pack can't be lent to two Llambles), and an approver accepts it (or declines: it goes
//! back). The member takes it back here or under My account on the store. Taking back (or
//! unlinking, or the store saying it was taken back) removes the seats from this Llamble for
//! new games right away; people already holding one of those seats keep it until they leave
//! their lobby (current sessions end normally).
//! Unlinking: their synced licenses go, and packs they lent here go back to them.

use super::{lobby, store};
use crate::error::{now_ms, random_token, ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Query, State};
use axum::response::Html;
use axum::Json;
use dashmap::DashMap;
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::BTreeSet;

pub use super::licenses::UNLIMITED_SEATS;

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS game_member_links (
    user_id TEXT PRIMARY KEY,
    token TEXT NOT NULL,
    account TEXT NOT NULL DEFAULT '',
    linked_at INTEGER NOT NULL,
    synced_at INTEGER,
    sync_error TEXT
);
"#,
    )
    .execute(&state.db)
    .await;
    // where a license came from: 'file' (added by hand before accounts: legacy), 'account'
    // (synced from a member's linked account), 'store' (the Llamble's own, free games)
    let _ = sqlx::query("ALTER TABLE game_licenses ADD COLUMN source TEXT NOT NULL DEFAULT 'file'").execute(&state.db).await;
    // the store says this seat pack is lent to another Llamble
    let _ = sqlx::query("ALTER TABLE game_licenses ADD COLUMN elsewhere INTEGER NOT NULL DEFAULT 0").execute(&state.db).await;
    let st = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            send_releases(&st).await;
        }
    });
    let st = state.clone();
    tokio::spawn(async move {
        let every = std::env::var("LLAMBLE_GAME_ACCOUNT_SYNC_S").ok().and_then(|v| v.parse::<u64>().ok()).filter(|s| *s > 0).unwrap_or(6 * 3600);
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(every)).await;
            if store::linked(&st).await.is_none() {
                continue;
            }
            sync_lends(&st).await;
            let ids: Vec<String> = sqlx::query_scalar("SELECT user_id FROM game_member_links").fetch_all(&st.db).await.unwrap_or_default();
            for id in ids {
                let _ = sync(&st, &id).await;
            }
        }
    });
}

/// This member's ID for the store: a keyed hash of their user ID (stable here, opaque elsewhere).
pub fn member_id(state: &Shared, uid: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(&state.secret).expect("hmac key");
    mac.update(b"llamble-member:");
    mac.update(uid.as_bytes());
    hex::encode(&mac.finalize().into_bytes()[..16])
}

pub(crate) async fn member_token(state: &Shared, uid: &str) -> Option<String> {
    sqlx::query_scalar("SELECT token FROM game_member_links WHERE user_id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten()
}

// ---------------------------------------------------------------- status

pub async fn status(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    Ok(Json(status_of(&state, &auth).await))
}

async fn status_of(state: &Shared, auth: &AuthUser) -> Value {
    let on = super::enabled(state) && store::linked(state).await.is_some();
    let row: Option<(String, i64, Option<i64>, Option<String>)> =
        sqlx::query_as("SELECT account, linked_at, synced_at, sync_error FROM game_member_links WHERE user_id = ?").bind(&auth.id).fetch_optional(&state.db).await.ok().flatten();
    json!({
        "games_on": on, "kid": auth.is_kid, "linked": row.is_some(),
        "account": row.as_ref().map(|r| r.0.clone()), "linked_at": row.as_ref().map(|r| r.1),
        "synced_at": row.as_ref().and_then(|r| r.2), "error": row.as_ref().and_then(|r| r.3.clone()),
    })
}

// ---------------------------------------------------------------- linking

/// state nonce -> (the member, when)
static PENDING: Lazy<DashMap<String, (String, i64)>> = Lazy::new(Default::default);

#[derive(Deserialize)]
pub struct LinkReq {
    /// this server's address as the person's browser reaches it
    pub server: String,
}

/// Where to send the member's browser to sign in to the store and link their account.
pub async fn link_start(State(state): State<Shared>, auth: AuthUser, Json(r): Json<LinkReq>) -> ApiResult<Json<Value>> {
    if auth.is_kid {
        return Err(AppError::forbidden_msg("Llamble accounts are for adults"));
    }
    if !super::enabled(&state) || store::linked(&state).await.is_none() {
        return Err(AppError::bad("Games aren't on here yet: the Master Admin links this Llamble first"));
    }
    let server = r.server.trim().trim_end_matches('/');
    if !(server.starts_with("https://") || server.starts_with("http://")) {
        return Err(AppError::bad("bad server address"));
    }
    let nonce = random_token(18);
    let now = now_ms();
    PENDING.retain(|_, (_, t)| now - *t < 30 * 60 * 1000);
    PENDING.insert(nonce.clone(), (auth.id.clone(), now));
    let me = crate::identity::get(&state).await;
    let member = member_id(&state, &auth.id);
    let ret = format!("{server}/api/games/account/linked");
    let sig = me.sign(&format!("llamble-member-link\n{}\n{member}\n{ret}\n{nonce}", me.id));
    let enc = store::percent_encode;
    Ok(Json(json!({
        "url": format!("{}/link/member?id={}&member={}&sig={}&return={}&state={}", store::store_url(), enc(&me.id), enc(&member), enc(&sig), enc(&ret), enc(&nonce))
    })))
}

#[derive(Deserialize)]
pub struct LinkedQ {
    pub code: String,
    pub state: String,
}

/// The store sends the member's browser back here with a one-time code.
pub async fn link_done(State(state): State<Shared>, Query(q): Query<LinkedQ>) -> Html<String> {
    let Some((_, (uid, at))) = PENDING.remove(&q.state) else {
        return store::done_page("That didn't work", "This link is old or was already used. Start again from My Settings.");
    };
    if now_ms() - at > 30 * 60 * 1000 {
        return store::done_page("That took too long", "Start again from My Settings.");
    }
    let Ok(t) = store::token(&state).await else { return store::done_page("That didn't work", "This Llamble isn't linked any more.") };
    let r = store::http().post(format!("{}/api/member/exchange", store::store_url())).bearer_auth(t).json(&json!({ "code": q.code })).send().await;
    let Ok(r) = r else { return store::done_page("Couldn't reach the store", "Check this Llamble can reach the internet, then try again.") };
    let Ok(v) = r.json::<Value>().await else { return store::done_page("That didn't work", "The store's answer wasn't readable. Try again.") };
    let Some(token) = v["token"].as_str() else {
        return store::done_page("That didn't work", v["error"].as_str().unwrap_or("The store refused the link. Try again."));
    };
    if v["member"].as_str() != Some(member_id(&state, &uid).as_str()) {
        return store::done_page("That didn't work", "The store linked someone else. Start again from My Settings.");
    }
    let _ = sqlx::query("INSERT OR REPLACE INTO game_member_links (user_id, token, account, linked_at) VALUES (?, ?, ?, ?)")
        .bind(&uid)
        .bind(token)
        .bind(v["account"].as_str().unwrap_or(""))
        .bind(now_ms())
        .execute(&state.db)
        .await;
    let _ = sync(&state, &uid).await;
    state.hub.send_users(&[uid], "GAMES_UPDATE", &json!({ "account": true }));
    store::done_page("Linked", "Your Llamble account is linked here: your games work for you on this Llamble now. You can close this and go back to Llamble.")
}

/// Refresh: get my licenses from the store now.
pub async fn refresh(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if member_token(&state, &auth.id).await.is_none() {
        return Err(AppError::bad("Link your Llamble account first"));
    }
    sync(&state, &auth.id).await.map_err(AppError::bad)?;
    Ok(Json(status_of(&state, &auth).await))
}

pub async fn unlink(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if let Some(t) = member_token(&state, &auth.id).await {
        // the store gives back the packs lent here
        let _ = store::http().post(format!("{}/api/member/unlink", store::store_url())).bearer_auth(t).send().await;
    }
    drop_link(&state, &auth.id).await;
    Ok(Json(status_of(&state, &auth).await))
}

/// Every member's link ends (this Llamble is being unlinked): lent packs go back to them.
pub async fn unlink_everyone(state: &Shared) {
    let links: Vec<(String, String)> = sqlx::query_as("SELECT user_id, token FROM game_member_links").fetch_all(&state.db).await.unwrap_or_default();
    for (uid, t) in links {
        let _ = store::http().post(format!("{}/api/member/unlink", store::store_url())).bearer_auth(t).send().await;
        drop_link(state, &uid).await;
    }
}

/// The link is gone here: so are the member's synced licenses (and with them, lent seats).
async fn drop_link(state: &Shared, uid: &str) {
    let _ = sqlx::query("DELETE FROM game_member_links WHERE user_id = ?").bind(uid).execute(&state.db).await;
    let packages: Vec<String> = sqlx::query_scalar("SELECT DISTINCT package_id FROM game_licenses WHERE owner_id = ? AND source = 'account'").bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    let _ = sqlx::query("DELETE FROM game_licenses WHERE owner_id = ? AND source = 'account'").bind(uid).execute(&state.db).await;
    // their lends here end with the link (the store ends them too)
    let _ = sqlx::query("DELETE FROM game_reserved WHERE license_id IN (SELECT purchase FROM game_lends WHERE owner_id = ?)").bind(uid).execute(&state.db).await;
    let _ = sqlx::query("DELETE FROM game_lends WHERE owner_id = ?").bind(uid).execute(&state.db).await;
    for p in packages {
        lobby::seats_changed(state, &p).await;
    }
    super::announce(state).await;
}

// ---------------------------------------------------------------- syncing

/// The member's licenses from the store, replacing the ones synced before.
pub async fn sync(state: &Shared, uid: &str) -> Result<(), String> {
    let Some(t) = member_token(state, uid).await else { return Err("Link your Llamble account first".into()) };
    let r = store::http().get(format!("{}/api/member/licenses", store::store_url())).bearer_auth(&t).send().await;
    let failed = |msg: &str| {
        let msg = msg.to_string();
        let (st, uid) = (state.clone(), uid.to_string());
        async move {
            let _ = sqlx::query("UPDATE game_member_links SET sync_error = ? WHERE user_id = ?").bind(&msg).bind(&uid).execute(&st.db).await;
            Err::<(), String>(msg)
        }
    };
    let r = match r {
        Ok(r) => r,
        Err(_) => return failed("Couldn't reach the Llamble Store").await,
    };
    if r.status() == reqwest::StatusCode::UNAUTHORIZED {
        // unlinked on the store's side (under My account there)
        drop_link(state, uid).await;
        return Err("Your Llamble account was unlinked".into());
    }
    if !r.status().is_success() {
        return failed("The Llamble Store didn't answer").await;
    }
    let Ok(v) = r.json::<Value>().await else { return failed("The store's answer wasn't readable").await };
    let me = crate::identity::get(state).await.id.clone();
    let member = member_id(state, uid);
    let mut keep: Vec<String> = vec![];
    let mut packages: BTreeSet<String> = BTreeSet::new();
    for it in v["items"].as_array().cloned().unwrap_or_default() {
        let lic = &it["license"];
        let Ok(p) = super::verify_license(state, lic).await else { continue };
        // personal, issued for this member on this Llamble
        if p["for"].as_str() != Some("personal") || p["instance"].as_str().is_some_and(|i| i != me) || p["member"].as_str().is_some_and(|m| m != member) {
            continue;
        }
        // the license id is the purchase's id
        let lid = p["license"].as_str().or(it["purchase"].as_str()).unwrap_or("").to_string();
        let package = p["package"].as_str().unwrap_or("").to_string();
        if lid.is_empty() || package.is_empty() {
            continue;
        }
        // a license id someone else holds here (an older file): leave it alone
        let held: Option<(Option<String>, Option<String>)> = sqlx::query_as("SELECT owner_id, lent_to FROM game_licenses WHERE id = ?").bind(&lid).fetch_optional(&state.db).await.ok().flatten();
        if held.as_ref().is_some_and(|(o, _)| o.as_deref() != Some(uid)) {
            continue;
        }
        let min_seats = p["min_seats"].as_i64().unwrap_or(1).clamp(1, 1000);
        // what kind it is: a personal copy (never lent: its owner and their guests), a seat pack,
        // or unlimited seats (everyone here while it's lent). Older stores only sent seats. The
        // kind is the store's word: never changed (or upgraded) here.
        let kind = p["license_kind"].as_str().or(it["kind"].as_str()).unwrap_or(if p["seats"].as_i64().unwrap_or(1) > 1 { "seats" } else { "personal" }).to_string();
        let seats = match kind.as_str() {
            "unlimited" => UNLIMITED_SEATS,
            "seats" => p["seats_total"].as_i64().or(p["seats"].as_i64()).unwrap_or(min_seats).clamp(1, 100_000),
            _ => min_seats,
        };
        // how many Llambles a pack may be lent to at once (a number or "unlimited")
        let instances = match p["instances"].as_i64().or(it["instances"].as_i64()) {
            Some(n) => n.to_string(),
            None => p["instances"].as_str().or(it["instances"].as_str()).unwrap_or("1").to_string(),
        };
        // the store's word on lending here: "here" (approved), "pending" (asked, not approved
        // yet), "elsewhere" (only lent to other Llambles). Personal copies are never lent.
        let lent: Option<&str> = match (it["lent"].as_str(), kind.as_str()) {
            (_, "personal") => None,
            (Some("here"), _) => Some("instance"),
            (Some("pending"), _) => Some("offered"),
            _ => None,
        };
        let elsewhere = it["lends"].as_array().map(|a| a.iter().any(|l| l["llamble"].as_str() == Some("elsewhere"))).unwrap_or(false) || it["lent"].as_str() == Some("elsewhere");
        let _ = held;
        let addon_of = p["addon_of"].as_str().or(it["addon_of"].as_str()).map(str::to_string);
        let includes = if p["includes"].is_array() { p["includes"].clone() } else if it["includes"].is_array() { it["includes"].clone() } else { json!([]) };
        let _ = sqlx::query(
            "INSERT OR REPLACE INTO game_licenses (id, package_id, owner_kind, owner_id, seats, min_seats, lent_to, data, added_at, source, elsewhere, instances, addon_of, includes, bundle) \
             VALUES (?, ?, 'user', ?, ?, ?, ?, ?, COALESCE((SELECT added_at FROM game_licenses WHERE id = ?), ?), 'account', ?, ?, ?, ?, ?)",
        )
        .bind(&lid)
        .bind(&package)
        .bind(uid)
        .bind(seats)
        .bind(min_seats)
        .bind(lent)
        .bind(lic.to_string())
        .bind(&lid)
        .bind(now_ms())
        .bind(elsewhere as i64)
        .bind(&instances)
        .bind(&addon_of)
        .bind(includes.to_string())
        .bind(it["bundle"].as_str())
        .execute(&state.db)
        .await;
        keep.push(lid);
        packages.insert(package);
    }
    let before: Vec<(String, String)> = sqlx::query_as("SELECT id, package_id FROM game_licenses WHERE owner_id = ? AND source = 'account'").bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    for (id, package) in before {
        if !keep.contains(&id) {
            // gone from the store's list (revoked, or no longer theirs): its lend here, if any,
            // ends at the end of the current match (the instance's lends say "revoking")
            let _ = sqlx::query("DELETE FROM game_licenses WHERE id = ?").bind(&id).execute(&state.db).await;
        }
        packages.insert(package);
    }
    let _ = sqlx::query("UPDATE game_member_links SET synced_at = ?, sync_error = NULL, account = COALESCE(?, account) WHERE user_id = ?").bind(now_ms()).bind(v["account"].as_str()).bind(uid).execute(&state.db).await;
    // the member's lends here may have changed too (on the store's site)
    sync_lends(state).await;
    for p in packages {
        lobby::seats_changed(state, &p).await;
    }
    state.hub.send_users(&[uid.to_string()], "GAMES_UPDATE", &json!({}));
    Ok(())
}

// ---------------------------------------------------------------- lends (the store's word)

/// Every lend to this Llamble, from the store (instance token): kept in game_lends, owners
/// worked out from their member ids, reservations trimmed to the seats when seats went down.
pub async fn sync_lends(state: &Shared) {
    let Ok(t) = store::token(state).await else { return };
    let Ok(r) = store::http().get(format!("{}/api/instance/lends", store::store_url())).bearer_auth(t).send().await else { return };
    if !r.status().is_success() {
        return;
    }
    let Ok(v) = r.json::<Value>().await else { return };
    // member id -> user, for everyone linked here
    let links: Vec<String> = sqlx::query_scalar("SELECT user_id FROM game_member_links").fetch_all(&state.db).await.unwrap_or_default();
    let owner_of = |m: &str| links.iter().find(|u| member_id(state, u) == m).cloned();
    let mut seen: Vec<String> = vec![];
    let mut packages: BTreeSet<String> = BTreeSet::new();
    for it in v["items"].as_array().cloned().unwrap_or_default() {
        let Some(purchase) = it["purchase"].as_str() else { continue };
        let package = it["package"].as_str().unwrap_or("").to_string();
        if package.is_empty() {
            continue;
        }
        let owner = it["member"].as_str().and_then(owner_of);
        let instances = it["instances"].as_i64().map(|n| n.to_string()).or(it["instances"].as_str().map(str::to_string)).unwrap_or_else(|| "1".into());
        let _ = sqlx::query(
            "INSERT INTO game_lends (purchase, package, slug, addon_of, kind, instances, seats_total, member, owner_id, status, seats, requested, want, state, seen_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(purchase) DO UPDATE SET package = excluded.package, slug = excluded.slug, addon_of = excluded.addon_of, kind = excluded.kind, instances = excluded.instances, seats_total = excluded.seats_total, \
             member = excluded.member, owner_id = excluded.owner_id, status = excluded.status, seats = excluded.seats, requested = excluded.requested, want = excluded.want, state = excluded.state, seen_at = excluded.seen_at",
        )
        .bind(purchase)
        .bind(&package)
        .bind(it["slug"].as_str().unwrap_or(""))
        .bind(it["addon_of"].as_str())
        .bind(it["kind"].as_str().unwrap_or("seats"))
        .bind(&instances)
        .bind(it["seats_total"].as_i64())
        .bind(it["member"].as_str())
        .bind(&owner)
        .bind(it["status"].as_str().unwrap_or("pending"))
        .bind(it["seats"].as_i64())
        .bind(it["requested"].as_i64())
        .bind(it["want"].as_i64())
        .bind(it["state"].as_str().unwrap_or("pending"))
        .bind(now_ms())
        .execute(&state.db)
        .await;
        // the store keeps no reservations: trim them first when the seats went down
        if let Some(n) = it["seats"].as_i64() {
            let keep: Vec<String> = super::licenses::reserved_of(state, purchase).await;
            if keep.len() as i64 > n {
                let trimmed: Vec<String> = keep.into_iter().take(n.max(0) as usize).collect();
                super::licenses::set_reserved(state, purchase, &trimmed, None).await;
            }
        }
        seen.push(purchase.to_string());
        packages.insert(package);
    }
    let before: Vec<(String, String)> = sqlx::query_as("SELECT purchase, package FROM game_lends").fetch_all(&state.db).await.unwrap_or_default();
    for (p, pkg) in before {
        if !seen.contains(&p) {
            let _ = sqlx::query("DELETE FROM game_lends WHERE purchase = ?").bind(&p).execute(&state.db).await;
            let _ = sqlx::query("DELETE FROM game_reserved WHERE license_id = ?").bind(&p).execute(&state.db).await;
            packages.insert(pkg);
        }
    }
    for p in packages {
        lobby::seats_changed(state, &p).await;
    }
}

/// This Llamble's approver approves or declines a pending lend.
pub async fn decide(state: &Shared, purchase: &str, approve: bool) -> ApiResult<()> {
    let t = store::token(state).await?;
    let r = store::http().post(format!("{}/api/instance/lends/decide", store::store_url())).bearer_auth(t).json(&json!({ "purchase": purchase, "approve": approve })).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    if !r.status().is_success() {
        let v: Value = r.json().await.unwrap_or(Value::Null);
        return Err(AppError::bad(v["error"].as_str().unwrap_or("The store didn't take that").to_string()));
    }
    sync_lends(state).await;
    Ok(())
}

/// Seats asked back (or a revoked or taken-back lend) and no match uses them any more: tell
/// the store. A lend the owner took back here ends with their take-back instead.
pub async fn release(state: &Shared, purchase: &str) {
    let taking: Option<(i64, Option<String>)> = sqlx::query_as("SELECT taking_back, owner_id FROM game_lends WHERE purchase = ?").bind(purchase).fetch_optional(&state.db).await.ok().flatten();
    let Some((taking, owner)) = taking else { return };
    if taking != 0 {
        if let Some(o) = owner {
            if store_lend(state, &o, purchase, "take-back").await.is_ok() {
                let _ = sqlx::query("DELETE FROM game_lends WHERE purchase = ?").bind(purchase).execute(&state.db).await;
                let _ = sqlx::query("UPDATE game_licenses SET lent_to = NULL WHERE id = ?").bind(purchase).execute(&state.db).await;
                super::licenses::set_reserved(state, purchase, &[], None).await;
            }
        }
    } else if let Ok(t) = store::token(state).await {
        let _ = store::http().post(format!("{}/api/instance/lends/release", store::store_url())).bearer_auth(t).json(&json!({ "purchase": purchase })).send().await;
    }
    sync_lends(state).await;
}

/// Lends to release (settled by the lobby, sent from here, so the lobby never waits on the store).
static RELEASES: Lazy<DashMap<String, i64>> = Lazy::new(Default::default);

pub fn queue_release(purchase: &str) {
    RELEASES.entry(purchase.to_string()).or_insert(0);
}

async fn send_releases(state: &Shared) {
    let now = now_ms();
    let due: Vec<String> = RELEASES.iter().filter(|e| now - *e.value() > 3000).map(|e| e.key().clone()).collect();
    for p in due {
        RELEASES.insert(p.clone(), now);
        release(state, &p).await;
        RELEASES.remove(&p);
    }
}

/// Tell the store about a seat pack: "lend" (asked here) or "take-back" (the owner takes it
/// back here: only when no match uses its seats). `purchase`: the purchase (license) id;
/// someone may own several packs of one game.
pub async fn store_lend(state: &Shared, owner: &str, purchase: &str, what: &str) -> ApiResult<Value> {
    store_call(state, owner, what, json!({ "purchase": purchase })).await
}

/// Lend a number of a pack's seats here (absolute; left out: what it has now plus every seat
/// not lent anywhere). The store checks the pack's Llambles-at-once and its total.
pub async fn store_lend_seats(state: &Shared, owner: &str, purchase: &str, seats: Option<i64>) -> ApiResult<Value> {
    let mut body = json!({ "purchase": purchase });
    if let Some(n) = seats {
        body["seats"] = json!(n);
    }
    store_call(state, owner, "lend", body).await
}

async fn store_call(state: &Shared, owner: &str, what: &str, body: Value) -> ApiResult<Value> {
    let t = member_token(state, owner).await.ok_or_else(|| AppError::bad("That person's Llamble account isn't linked here any more"))?;
    let r = store::http().post(format!("{}/api/member/{what}", store::store_url())).bearer_auth(t).json(&body).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    if r.status().is_success() {
        return Ok(r.json().await.unwrap_or(Value::Null));
    }
    let code = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if code == reqwest::StatusCode::UNAUTHORIZED {
        drop_link(state, owner).await;
    }
    Err(AppError::bad(v["error"].as_str().unwrap_or("The store didn't take that").to_string()))
}

// ---------------------------------------------------------------- your own copies

/// Your own single-player games (nothing to run on a Llamble, a web build): they play from the
/// Llamble Store straight into your game frame, never installed on this Llamble (Bran, Dec 21).
/// Games this Llamble has installed show with the others instead. Kids and the highest rating
/// here still apply.
pub async fn own(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    if !super::enabled(&state) {
        return Ok(Json(json!({ "items": [], "linked": false })));
    }
    let Some(t) = member_token(&state, &auth.id).await else { return Ok(Json(json!({ "items": [], "linked": false }))) };
    let r = store::http().get(format!("{}/api/member/own", store::store_url())).bearer_auth(&t).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    if !r.status().is_success() {
        // an older store (no own copies yet), or the link is gone: nothing to show
        return Ok(Json(json!({ "items": [], "linked": true })));
    }
    let v: Value = r.json().await.unwrap_or(Value::Null);
    let installed: Vec<String> = sqlx::query_scalar("SELECT DISTINCT id FROM game_packages WHERE active = 1").fetch_all(&state.db).await.unwrap_or_default();
    let max_rank = super::rating_rank(&crate::settings::get(&state).await.games_max_rating);
    let kid_rank = if auth.is_kid { super::rating_rank(&crate::kids::settings(&state, &auth.id).await.games_max_rating) } else { usize::MAX };
    let items: Vec<Value> = v["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i["package"].as_str().is_some_and(|p| installed.iter().any(|x| x == p)))
        .filter(|i| {
            i["games"].as_array().map(|gs| gs.iter().all(|g| { let r = super::rating_rank(super::rating_of(g)); r <= max_rank && r <= kid_rank })).unwrap_or(false)
        })
        .collect();
    // (the store's steady tag for you: this device keeps your saves under it, saves.ts)
    Ok(Json(json!({ "items": items, "linked": true, "account": v["account"] })))
}

#[derive(Deserialize)]
pub struct OwnPlay {
    pub slug: String,
    /// which of its games (default: the first)
    #[serde(default)]
    pub game: String,
    /// "play" (default): your private lobby (made if needed) starts now; "host": your lobby,
    /// not started (invite people, then Start); "open": just the link (your lobby already runs)
    #[serde(default)]
    pub mode: String,
    /// the desktop app's build (`windows-x64`, `macos`, `linux-x64`), or the web build (default):
    /// either way the files go from the store to the device, never to this Llamble
    #[serde(default)]
    pub platform: String,
}

/// The signed manifest in the store's play answer, checked with the store's key: (manifest,
/// package, version).
async fn signed_answer(state: &Shared, v: &Value) -> ApiResult<(Value, String, String)> {
    use base64::Engine;
    use ed25519_dalek::{Signature, Verifier};
    let mb = base64::engine::general_purpose::STANDARD.decode(v["manifest"].as_str().unwrap_or("")).map_err(|_| AppError::bad("The store's answer wasn't readable"))?;
    let sig = hex::decode(v["sig"].as_str().unwrap_or("")).ok().and_then(|b| Signature::from_slice(&b).ok()).ok_or_else(|| AppError::bad("This isn't signed by the Llamble Store"))?;
    let key = store::key(state).await.ok_or_else(|| AppError::bad("This instance isn't linked to the Llamble Store"))?;
    key.verify(&mb, &sig).map_err(|_| AppError::bad("This isn't signed by the Llamble Store"))?;
    let m: Value = serde_json::from_slice(&mb).map_err(|_| AppError::bad("The store's answer wasn't readable"))?;
    let package = m["id"].as_str().unwrap_or("").to_string();
    let version = m["version"].as_str().unwrap_or("").to_string();
    if package.is_empty() || version.is_empty() || v["package"].as_str() != Some(package.as_str()) {
        return Err(AppError::bad("The store's answer wasn't readable"));
    }
    Ok((m, package, version))
}

// ---- apps that run on the person's device (APP_PROTOCOL, "Apps that run on the device")

/// Your own apps with no server part: they run in the Llamble app on your device and keep their
/// data there. Nothing of them is stored here (Llamble Play included): this only asks the store
/// what you own and passes on its link. `account` is the store's steady tag for you, which your
/// device keeps your saves under.
///   GET /api/own/apps -> {apps: [{slug, title, package, ...}], linked, account}
pub async fn own_apps(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let Some(t) = member_token(&state, &auth.id).await else { return Ok(Json(json!({ "apps": [], "linked": false, "account": null }))) };
    let r = store::http().get(format!("{}/api/member/own", store::store_url())).bearer_auth(&t).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    if !r.status().is_success() {
        return Ok(Json(json!({ "apps": [], "linked": false, "account": null })));
    }
    let v: Value = r.json().await.unwrap_or(Value::Null);
    let mut apps = vec![];
    for a in v["apps"].as_array().cloned().unwrap_or_default() {
        if (auth.is_kid && a["kids"].as_bool() != Some(true)) || !super::rating_allowed(&state, &auth.id, &a).await {
            continue;
        }
        apps.push(a);
    }
    Ok(Json(json!({ "apps": apps, "linked": true, "account": v["account"] })))
}

#[derive(Deserialize)]
pub struct OwnApp {
    pub slug: String,
}

/// Open one: a link for you only (12 hours) that loads its screens from the store.
///   POST /api/own/apps/open {slug} -> {url, package, version, name, permissions}
pub async fn own_app_open(State(state): State<Shared>, auth: AuthUser, Json(r): Json<OwnApp>) -> ApiResult<Json<Value>> {
    let Some(t) = member_token(&state, &auth.id).await else { return Err(AppError::bad("Link your Llamble account first (My Settings → Llamble account)")) };
    let res = store::http().post(format!("{}/api/member/play", store::store_url())).bearer_auth(&t).json(&json!({ "slug": r.slug, "platform": "web" })).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    let ok = res.status().is_success();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if !ok {
        return Err(AppError::bad(v["error"].as_str().unwrap_or("The store didn't open the app").to_string()));
    }
    let (m, package, version) = signed_answer(&state, &v).await?;
    if m["kind"].as_str() != Some("app") || m["server"].as_str() != Some("none") {
        return Err(AppError::bad("This app runs on an instance: an admin adds it there"));
    }
    let perms = m["permissions"].as_array().cloned().unwrap_or_default();
    if auth.is_kid && !perms.iter().any(|p| p == "kids") {
        return Err(AppError::bad("This app isn't available for kids."));
    }
    if !super::rating_allowed(&state, &auth.id, &m).await {
        return Err(AppError::bad("This app is above your rating limit."));
    }
    let Some(rel) = v["url"].as_str().filter(|u| u.starts_with("/own/")) else { return Err(AppError::bad("The store's answer wasn't readable")) };
    let url = format!("{}{rel}", store::store_url().trim_end_matches('/'));
    Ok(Json(json!({ "url": url, "package": package, "version": version, "name": m["name"], "permissions": perms })))
}

/// Your own copy: the store makes a link for you only (12 hours) and the game's files go from the
/// store to your device. This Llamble keeps only the game's store-signed manifest (checked with
/// the store's key), so your lobby here works like any game's: its page, the game icon, Back to
/// Llamble, inviting people to watch. Nothing of the game is installed here.
pub async fn own_play(State(state): State<Shared>, auth: AuthUser, Json(r): Json<OwnPlay>) -> ApiResult<Json<Value>> {
    super::require_enabled(&state)?;
    let Some(t) = member_token(&state, &auth.id).await else { return Err(AppError::bad("Link your Llamble account first (My Settings → Llamble account)")) };
    let res = store::http().post(format!("{}/api/member/play", store::store_url())).bearer_auth(&t).json(&json!({ "slug": r.slug, "platform": if r.platform.is_empty() { "web" } else { r.platform.as_str() } })).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    let ok = res.status().is_success();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if !ok {
        return Err(AppError::bad(v["error"].as_str().unwrap_or("The store didn't open the game").to_string()));
    }
    let base = store::store_url();
    let base = base.trim_end_matches('/');
    let rel = |k: &str| v[k].as_str().filter(|u| u.starts_with("/own/")).map(|u| format!("{base}{u}"));
    let (Some(url), Some(root)) = (rel("url"), rel("base")) else { return Err(AppError::bad("The store's answer wasn't readable")) };
    // the signed manifest: checked with the store's key, kept for your lobby
    let (m, package, version) = signed_answer(&state, &v).await?;
    sqlx::query("INSERT OR REPLACE INTO game_own (user_id, package, version, slug, manifest, seen_at) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(&auth.id).bind(&package).bind(&version).bind(&r.slug).bind(m.to_string()).bind(now_ms())
        .execute(&state.db).await?;
    let game = if r.game.is_empty() { m["games"][0]["id"].as_str().unwrap_or("").to_string() } else { r.game.clone() };
    // your lobby for it: made (private, just you) unless you're in one; Play starts it
    let mode = if r.mode.is_empty() { "play" } else { r.mode.as_str() };
    if mode != "open" {
        let mine = lobby::lobby_of(&auth.id).await;
        if mine["package"].as_str() != Some(package.as_str()) {
            lobby::call(&state, &auth, &package, json!({ "op": "host", "game": game, "access": "invited" })).await.map_err(|e| AppError::bad(e.1))?;
        }
        if mode == "play" {
            let st = lobby::lobby_of(&auth.id).await["state"].as_str().unwrap_or("").to_string();
            if st != "playing" {
                let op = if st == "ended" { "rematch" } else { "start" };
                lobby::call(&state, &auth, &package, json!({ "op": op })).await.map_err(|e| AppError::bad(e.1))?;
            }
        }
    }
    super::announce(&state).await;
    let l = lobby::lobby_of(&auth.id).await;
    // the desktop app checks a desktop build's files itself (llamble-game.json / .sig under
    // `base_path` on `server`, the store), with the store key built into the app
    let base_path = v["base"].as_str().unwrap_or("").to_string();
    let platform = v["platform"].as_str().unwrap_or("web").to_string();
    Ok(Json(json!({ "url": url, "base": root, "server": base, "base_path": base_path, "platform": platform, "version": version, "package": package, "game": game, "title": v["title"], "lobby": l["id"] })))
}
