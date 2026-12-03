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
        let every = std::env::var("LLAMBLE_GAME_ACCOUNT_SYNC_S").ok().and_then(|v| v.parse::<u64>().ok()).filter(|s| *s > 0).unwrap_or(6 * 3600);
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(every)).await;
            if store::linked(&st).await.is_none() {
                continue;
            }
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

async fn member_token(state: &Shared, uid: &str) -> Option<String> {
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
        let lid = p["license"].as_str().unwrap_or("").to_string();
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
        // or unlimited seats (everyone here while it's lent). Older stores only sent seats.
        let kind = p["license_kind"].as_str().unwrap_or(if p["seats"].as_i64().unwrap_or(1) > 1 { "seats" } else { "personal" }).to_string();
        let seats = match kind.as_str() {
            "unlimited" => UNLIMITED_SEATS,
            "seats" => p["seats"].as_i64().unwrap_or(min_seats).clamp(1, 100_000),
            _ => min_seats,
        };
        // the store's word on lending: lent here keeps the offer (or the approval); not lent
        // here means it was taken back (or never lent). Personal copies are never lent.
        let lent_here = it["lent"].as_str() == Some("here") && kind != "personal";
        let lent: Option<String> = if lent_here { Some(held.and_then(|(_, l)| l).unwrap_or_else(|| "offered".into())) } else { None };
        let elsewhere = it["lent"].as_str() == Some("elsewhere");
        let _ = sqlx::query("INSERT OR REPLACE INTO game_licenses (id, package_id, owner_kind, owner_id, seats, min_seats, lent_to, data, added_at, source, elsewhere) VALUES (?, ?, 'user', ?, ?, ?, ?, ?, ?, 'account', ?)")
            .bind(&lid)
            .bind(&package)
            .bind(uid)
            .bind(seats)
            .bind(min_seats)
            .bind(&lent)
            .bind(lic.to_string())
            .bind(now_ms())
            .bind(elsewhere as i64)
            .execute(&state.db)
            .await;
        keep.push(lid);
        packages.insert(package);
    }
    let before: Vec<(String, String)> = sqlx::query_as("SELECT id, package_id FROM game_licenses WHERE owner_id = ? AND source = 'account'").bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    for (id, package) in before {
        if !keep.contains(&id) {
            let _ = sqlx::query("DELETE FROM game_licenses WHERE id = ?").bind(&id).execute(&state.db).await;
        }
        packages.insert(package);
    }
    let _ = sqlx::query("UPDATE game_member_links SET synced_at = ?, sync_error = NULL, account = COALESCE(?, account) WHERE user_id = ?").bind(now_ms()).bind(v["account"].as_str()).bind(uid).execute(&state.db).await;
    for p in packages {
        lobby::seats_changed(state, &p).await;
    }
    state.hub.send_users(&[uid.to_string()], "GAMES_UPDATE", &json!({}));
    Ok(())
}

/// Tell the store about a seat pack: "lend" (offered here) or "take-back" (taken back or declined).
/// `purchase`: the store's purchase id (the license id); someone can own several packs of one
/// game, so the store needs to know which one. (`slug` is for older stores.)
/// Seats an "unlimited seats" license counts as (no real limit).
pub const UNLIMITED_SEATS: i64 = 1_000_000;

pub async fn store_lend(state: &Shared, owner: &str, purchase: &str, slug: &str, what: &str) -> ApiResult<()> {
    let t = member_token(state, owner).await.ok_or_else(|| AppError::bad("That person's Llamble account isn't linked here any more"))?;
    let r = store::http().post(format!("{}/api/member/{what}", store::store_url())).bearer_auth(t).json(&json!({ "purchase": purchase, "slug": slug })).send().await.map_err(|_| AppError::bad("Couldn't reach the Llamble Store"))?;
    if r.status().is_success() {
        return Ok(());
    }
    let code = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if code == reqwest::StatusCode::UNAUTHORIZED {
        drop_link(state, owner).await;
    }
    Err(AppError::bad(v["error"].as_str().unwrap_or("The store didn't take that").to_string()))
}
