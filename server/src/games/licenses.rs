//! What members lend to this Llamble, per purchase (the store contract "licenses, lends, seat
//! packs, revokes and add-ons", v2).
//!
//! - A Llamble never owns a license: everything belongs to a person and is lent. The kind
//!   (personal copy, seat pack, unlimited seats) is the store's word and never changes here.
//! - A seat pack has a number of Llambles it can be lent to at once (`instances`) and a number
//!   of seats in TOTAL across them. The owner lends part of it here; this Llamble's approvers
//!   approve or decline each lend (the store keeps one lend per purchase and Llamble:
//!   GET /api/instance/lends). The owner moves seats any time (here or on the store's site),
//!   but never seats in use: seats asked back (`want`), taken back or revoked stop counting for
//!   new matches at once, the people using them finish their current match, then this Llamble
//!   releases them to the store.
//! - Reserved seats: on this Llamble only the pack's owner (not admins) names people (themselves
//!   included). Each named person has a seat that's always theirs; the rest of the lend is
//!   shared, first come. With "let others use my reserved seats when idle", someone else may
//!   borrow an idle reserved seat; its person gets it back when that match ends, never mid-game.
//!   Reserved seats are never in the shared line. The store keeps no reservations: they're
//!   kept here per lend, and trimmed first when the lend's seats go down. A personal copy always
//!   wins over a reserved seat: reserving for someone with a copy here is refused, and the owner
//!   is told (with a one-click give-back) when someone they reserved for gets a copy later.
//! - Add-ons: their own purchases (`addon_of`: the base game) of the same three kinds, lent the
//!   same way; the approved seats of every add-on lend here add up into one pool per add-on.
//!   Add-ons that come with the base game (`includes`) cover anyone covered for the base.

use crate::error::now_ms;
use crate::state::Shared;
use serde_json::Value;

/// Seats an "unlimited seats" license counts as (no real limit).
pub const UNLIMITED_SEATS: i64 = 1_000_000;

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS game_lends (
    purchase TEXT PRIMARY KEY,     -- the lent purchase (the same id as its license)
    package TEXT NOT NULL,
    slug TEXT NOT NULL DEFAULT '',
    addon_of TEXT,                 -- add-ons: the base game's package id
    kind TEXT NOT NULL,            -- seats | unlimited
    instances TEXT NOT NULL DEFAULT '1',
    seats_total INTEGER,
    member TEXT,                   -- the owner's member id here
    owner_id TEXT,                 -- the owner here (worked out from the member id)
    status TEXT NOT NULL,          -- pending | approved | declined
    seats INTEGER,                 -- seats usable here (NULL: unlimited)
    requested INTEGER,
    want INTEGER,                  -- a change waiting (lower: seats going back; 0: the lend ends)
    state TEXT NOT NULL,           -- pending | declined | lent | returning | growing | revoking
    share_idle INTEGER NOT NULL DEFAULT 0,  -- the owner lets others use idle reserved seats
    taking_back INTEGER NOT NULL DEFAULT 0, -- the owner took it back here while seats were in use
    seen_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS game_reserved (
    license_id TEXT NOT NULL,      -- the lend's purchase
    user_id TEXT NOT NULL,
    added_at INTEGER NOT NULL,
    PRIMARY KEY (license_id, user_id)
);
"#,
    )
    .execute(&state.db)
    .await;
    for sql in [
        // the store's word on a member's purchase
        "ALTER TABLE game_licenses ADD COLUMN instances TEXT NOT NULL DEFAULT '1'",
        "ALTER TABLE game_licenses ADD COLUMN addon_of TEXT",
        // base games: add-ons that come with it (JSON list of package ids)
        "ALTER TABLE game_licenses ADD COLUMN includes TEXT NOT NULL DEFAULT '[]'",
        "ALTER TABLE game_licenses ADD COLUMN bundle TEXT",
    ] {
        let _ = sqlx::query(sql).execute(&state.db).await;
    }
}

/// A lend that counts here: approved (or an older Llamble's own lend), with the seats new
/// matches may use.
#[derive(Clone, Debug)]
pub struct Lend {
    pub id: String,
    pub owner: String,
    /// seats new matches may use here (a lend giving seats back or being revoked: fewer, or 0)
    pub seats: i64,
    pub unlimited: bool,
    pub reserved: Vec<String>,
    pub share_idle: bool,
    /// the store asked for seats back (returning, revoking, or taken back here)
    pub giving_back: bool,
}

impl Lend {
    /// Reserved seats that really exist (never more than the seats usable here).
    pub fn reserved_seats(&self) -> Vec<String> {
        if self.unlimited {
            return vec![];
        }
        self.reserved.iter().take(self.seats.max(0) as usize).cloned().collect()
    }
    pub fn shared(&self) -> i64 {
        if self.unlimited {
            return if self.seats > 0 { UNLIMITED_SEATS } else { 0 };
        }
        (self.seats - self.reserved_seats().len() as i64).max(0)
    }
}

pub fn payload(data: &str) -> Value {
    serde_json::from_str::<Value>(data).ok().and_then(|l| l["payload"].as_str().and_then(|p| serde_json::from_str::<Value>(p).ok())).unwrap_or(Value::Null)
}

/// "personal" | "seats" | "unlimited" (older licenses: worked out from their seats).
pub fn kind_of(payload: &Value, seats: i64) -> String {
    payload["license_kind"].as_str().map(str::to_string).unwrap_or_else(|| if seats > 1 { "seats".into() } else { "personal".into() })
}

/// Lends of a package (a game or an add-on) that count here: the store's approved lends, and
/// older license files an approver accepted.
pub async fn lends(state: &Shared, package: &str) -> Vec<Lend> {
    let rows: Vec<(String, Option<String>, String, Option<i64>, Option<i64>, String, i64, i64)> = sqlx::query_as(
        "SELECT purchase, owner_id, kind, seats, want, state, share_idle, taking_back FROM game_lends WHERE package = ? AND status = 'approved' ORDER BY purchase",
    )
    .bind(package)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut out = vec![];
    for (id, owner, kind, seats, want, st, share, taking) in rows {
        let unlimited = kind == "unlimited" || seats.is_none();
        let held = seats.unwrap_or(UNLIMITED_SEATS);
        // new matches only use what stays: nothing while it's revoked or taken back
        let usable = if st == "revoking" || taking != 0 {
            0
        } else {
            match want {
                Some(w) if w < held => w.max(0),
                _ => held,
            }
        };
        let reserved = reserved_of(state, &id).await;
        let giving_back = usable < held || st == "returning" || st == "revoking" || taking != 0;
        out.push(Lend { id, owner: owner.unwrap_or_default(), seats: usable, unlimited, reserved, share_idle: share != 0, giving_back });
    }
    // license files added by hand before accounts (lent and accepted here): all their seats
    let files: Vec<(String, Option<String>, i64)> =
        sqlx::query_as("SELECT id, owner_id, seats FROM game_licenses WHERE package_id = ? AND lent_to = 'instance' AND owner_kind = 'user' AND source = 'file'").bind(package).fetch_all(&state.db).await.unwrap_or_default();
    for (id, owner, seats) in files {
        let reserved = reserved_of(state, &id).await;
        out.push(Lend { id, owner: owner.unwrap_or_default(), seats, unlimited: seats >= UNLIMITED_SEATS, reserved, share_idle: false, giving_back: false });
    }
    out
}

/// Packages with a lend that owes the store a release.
pub async fn packages_giving_back(state: &Shared) -> Vec<String> {
    sqlx::query_scalar("SELECT DISTINCT package FROM game_lends WHERE status = 'approved' AND (state IN ('returning', 'revoking') OR taking_back = 1 OR (want IS NOT NULL AND seats IS NOT NULL AND want < seats))")
        .fetch_all(&state.db)
        .await
        .unwrap_or_default()
}

pub async fn reserved_of(state: &Shared, lid: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT user_id FROM game_reserved WHERE license_id = ? ORDER BY added_at").bind(lid).fetch_all(&state.db).await.unwrap_or_default()
}

/// Lends that still owe the store a release (seats going back, revoked, taken back here).
pub async fn giving_back(state: &Shared, package: &str) -> Vec<Lend> {
    lends(state, package).await.into_iter().filter(|l| l.giving_back).collect()
}

/// Seats in the shared line: the instance's own (older Llambles) plus every lend's seats that
/// aren't reserved.
pub async fn shared_seats(state: &Shared, package: &str) -> i64 {
    let own: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(seats), 0) FROM game_licenses WHERE package_id = ? AND owner_kind = 'instance'").bind(package).fetch_one(&state.db).await.unwrap_or(0);
    let lent: i64 = lends(state, package).await.iter().map(|l| l.shared()).sum();
    (own + lent).min(UNLIMITED_SEATS * 4)
}

/// The lend whose reserved seat is this person's, if any.
pub async fn reserved_for(state: &Shared, package: &str, uid: &str) -> Option<String> {
    lends(state, package).await.into_iter().find(|l| l.reserved_seats().iter().any(|u| u == uid)).map(|l| l.id)
}

/// Is this seat ("reserved:<lid>:<uid>" or "borrowed:<lid>:<uid>") still backed by a lend
/// here? For borrowed seats also: may it still be lent out (idle sharing on)?
pub async fn reserved_valid(state: &Shared, package: &str, lid: &str, uid: &str, borrowed: bool) -> bool {
    lends(state, package).await.iter().any(|l| l.id == lid && l.reserved_seats().iter().any(|u| u == uid) && (!borrowed || l.share_idle))
}

/// A personal or guest seat's license still works (not revoked, still here).
pub async fn license_ok(state: &Shared, lid: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM game_licenses WHERE id = ?").bind(lid).fetch_one(&state.db).await.unwrap_or(0) > 0
}

/// The reserved people of a lend, replaced (the pack owner's choice), and the idle-sharing switch.
pub async fn set_reserved(state: &Shared, lid: &str, users: &[String], share_idle: Option<bool>) {
    let _ = sqlx::query("DELETE FROM game_reserved WHERE license_id = ?").bind(lid).execute(&state.db).await;
    let now = now_ms();
    for (i, u) in users.iter().enumerate() {
        let _ = sqlx::query("INSERT OR IGNORE INTO game_reserved (license_id, user_id, added_at) VALUES (?, ?, ?)").bind(lid).bind(u).bind(now + i as i64).execute(&state.db).await;
    }
    if let Some(s) = share_idle {
        let _ = sqlx::query("UPDATE game_lends SET share_idle = ? WHERE purchase = ?").bind(s as i64).bind(lid).execute(&state.db).await;
    }
}

// ---------------------------------------------------------------- add-ons

/// An add-on manifest (`"type": "addon"`, `"for": "<base id>"`).
pub fn is_addon(m: &Value) -> bool {
    m["type"].as_str() == Some("addon")
}

/// Add-ons that come with the base game (manifest `includes`): anyone covered for the base is
/// covered for these.
pub fn includes(base: &Value) -> Vec<String> {
    base["includes"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// Does the base game accept this add-on (manifest `accepts`: content kinds and/or games)?
/// A base without `accepts` takes none, except the ones it includes.
pub fn accepts(base: &Value, addon: &Value) -> bool {
    let id = addon["id"].as_str().unwrap_or("");
    if includes(base).iter().any(|x| x == id) {
        return true;
    }
    let a = &base["accepts"];
    if let Some(kind) = addon["provides"]["kind"].as_str() {
        if a["kinds"].as_array().map(|k| k.iter().any(|x| x.as_str() == Some(kind))).unwrap_or(false) {
            return true;
        }
    }
    if addon["provides"]["games"].is_array() && a["games"].as_bool().unwrap_or(false) {
        return true;
    }
    false
}

/// Does this person have a personal copy of this game or add-on here (synced from their linked
/// account)? Shown only to a pack owner reserving seats, nothing else about their purchases.
pub async fn has_copy(state: &Shared, package: &str, uid: &str) -> bool {
    owns(state, package, uid).await
}

/// Does this person own the add-on themselves (a personal copy)?
pub async fn owns(state: &Shared, addon: &str, uid: &str) -> bool {
    let rows: Vec<(String, i64)> = sqlx::query_as("SELECT data, seats FROM game_licenses WHERE package_id = ? AND owner_kind = 'user' AND owner_id = ?").bind(addon).bind(uid).fetch_all(&state.db).await.unwrap_or_default();
    rows.iter().any(|(d, n)| kind_of(&payload(d), *n) == "personal")
}

/// The add-on's pool here: the approved seats of every member's lend of it, added up
/// (unlimited: everyone).
pub async fn addon_pool(state: &Shared, addon: &str) -> i64 {
    lends(state, addon).await.iter().map(|l| if l.unlimited { if l.seats > 0 { UNLIMITED_SEATS } else { 0 } } else { l.seats }).sum::<i64>().min(UNLIMITED_SEATS * 4)
}

/// Add-ons that come with a base game: its manifest's `includes`, and what the store says its
/// licenses here include.
pub async fn included(state: &Shared, base: &str, manifest: &Value) -> Vec<String> {
    let mut v = includes(manifest);
    let rows: Vec<String> = sqlx::query_scalar("SELECT includes FROM game_licenses WHERE package_id = ?").bind(base).fetch_all(&state.db).await.unwrap_or_default();
    for r in rows {
        if let Ok(a) = serde_json::from_str::<Vec<String>>(&r) {
            v.extend(a);
        }
    }
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lend(seats: i64, reserved: &[&str], unlimited: bool) -> Lend {
        Lend { id: "p".into(), owner: "o".into(), seats, unlimited, reserved: reserved.iter().map(|s| s.to_string()).collect(), share_idle: false, giving_back: false }
    }

    #[test]
    fn reserved_seats_never_exceed_the_seats_and_leave_the_rest_shared() {
        let l = lend(3, &["a", "b"], false);
        assert_eq!(l.reserved_seats(), vec!["a", "b"]);
        assert_eq!(l.shared(), 1);
        // seats went down (released or revoked): the first named keep theirs
        let l = lend(1, &["a", "b"], false);
        assert_eq!(l.reserved_seats(), vec!["a"]);
        assert_eq!(l.shared(), 0);
        let l = lend(0, &["a"], false);
        assert!(l.reserved_seats().is_empty() && l.shared() == 0);
    }

    #[test]
    fn unlimited_has_no_reserved_seats_and_no_limit_unless_going_back() {
        let l = lend(UNLIMITED_SEATS, &["a"], true);
        assert!(l.reserved_seats().is_empty());
        assert_eq!(l.shared(), UNLIMITED_SEATS);
        assert_eq!(lend(0, &[], true).shared(), 0, "revoked or taken back: none for new matches");
    }

    #[test]
    fn kinds_are_the_stores_word() {
        assert_eq!(kind_of(&json!({"license_kind": "personal"}), 5), "personal", "never upgraded by its seats");
        assert_eq!(kind_of(&json!({"license_kind": "unlimited"}), 0), "unlimited");
        assert_eq!(kind_of(&json!({}), 4), "seats", "older stores: by the seats");
        assert_eq!(kind_of(&json!({}), 1), "personal");
    }

    #[test]
    fn a_base_takes_the_addons_it_accepts_or_includes() {
        let base = json!({"accepts": {"kinds": ["questions"], "games": true}, "includes": ["mind-marker"]});
        assert!(accepts(&base, &json!({"id": "q2", "provides": {"kind": "questions"}})));
        assert!(!accepts(&base, &json!({"id": "skins", "provides": {"kind": "skins"}})));
        assert!(accepts(&base, &json!({"id": "g", "provides": {"games": [{"id": "x"}]}})));
        assert!(accepts(&base, &json!({"id": "mind-marker", "provides": {"kind": "other"}})), "included");
        assert!(!accepts(&json!({}), &json!({"id": "q", "provides": {"kind": "questions"}})), "no accepts: none");
        assert!(is_addon(&json!({"type": "addon"})) && !is_addon(&json!({})));
        assert_eq!(includes(&base), vec!["mind-marker"]);
    }
}
