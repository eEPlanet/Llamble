//! Game hosting: where a match's game server (or referee) runs, and how players reach it.
//!
//! "Game hosting on this Llamble" (Settings → Games on this Llamble):
//! - `llamble`: referees and game servers run on this Llamble (the default, as before).
//!   Games that have no Llamble-run server at all (`player_hosted` or `coordinated` only) are
//!   still player-hosted: there is nothing to run here.
//! - `players`: no referees or game servers run here. Every match is hosted on a player's PC
//!   (the Llamble Windows app), Llamble coordinates and relays. Admins may make exceptions for
//!   chosen games; other games that need a dedicated server can run on someone else's server
//!   (later), else the library says "Needs a dedicated server, not available on this Llamble yet".
//! - `both`: Llamble-run when there's room, player-hosted when it's busy or the game prefers it.
//!
//! A server (guild) may pick a narrower setting for its lobbies, never a wider one (`both` is
//! the widest; `llamble` and `players` are each narrower than `both`). The same for "relay
//! only": a server can turn it on, never off when the instance has it on.
//!
//! The manifest says how a game may be hosted: `"hosting": ["dedicated", "player_hosted"]`
//! (per game, or for the package). Without it, the server's type says it: `dedicated` and
//! referees -> `["dedicated"]`, `player_hosted` -> `["player_hosted"]`, `coordinated` ->
//! `["coordinated"]`. The first entry is the game's preference.
//!
//! `none`: nothing runs anywhere but the player's own game (a single-player game with no
//! referee and no server). `"server": "none"` per game or for the package says it, and so does
//! a package with no `server` at all. It plays in every hosting mode: Start (or "Play") just
//! opens the game for its players, no referee, no host.
//!
//! Direct or relayed (player-hosted and coordinated matches only; Llamble-run games are
//! exactly as before, everyone connects to this Llamble): each player connects straight to
//! the host when allowed and it works, else through this Llamble's relay. Relayed: anyone from
//! the stranger network (both ways), anyone with "Always use the relay" (a parent sets it for a
//! kid), everyone when an admin set relay only, spectators (their delay is kept here), and
//! browsers and phones (they can't open a direct connection). Members of this Llamble and
//! sister instances connect direct by default.

use super::{game_of, manager};
use crate::error::{ApiResult, AppError};
use crate::state::{AuthUser, Shared};
use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

pub const MODES: [&str; 3] = ["llamble", "players", "both"];
pub const KINDS: [&str; 4] = ["dedicated", "player_hosted", "coordinated", "none"];
pub const NEEDS_DEDICATED: &str = "Needs a dedicated server, not available on this Llamble yet";
pub const NO_HOST: &str = "Nobody here can host this game. Someone on the Llamble Windows app needs to be in the lobby.";

pub async fn init(state: &Shared) {
    let _ = sqlx::raw_sql(
        r#"
CREATE TABLE IF NOT EXISTS game_hosting_guilds (
    guild_id TEXT PRIMARY KEY,
    mode TEXT,
    relay_only INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS game_hosting_users (
    user_id TEXT PRIMARY KEY,
    always_relay INTEGER NOT NULL DEFAULT 0
);
-- accounts from outside this Llamble: "sister" (a sister instance, trusted like members) or
-- "stranger" (the stranger network). Filled by the network link when it exists; empty today.
CREATE TABLE IF NOT EXISTS game_network_accounts (
    user_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL
);
"#,
    )
    .execute(&state.db)
    .await;
}

// ---------------------------------------------------------------- the rules (pure)

/// The setting for a server's lobbies: the server's own choice when it's narrower than (or the
/// same as) the instance's, else the instance's.
pub fn narrow(instance: &str, server: Option<&str>) -> String {
    let i = if MODES.contains(&instance) { instance } else { "llamble" };
    match server {
        Some(s) if MODES.contains(&s) && (i == "both" || s == i) => s.to_string(),
        _ => i.to_string(),
    }
}

/// The settings a server admin may pick under the instance's.
pub fn server_choices(instance: &str) -> Vec<&'static str> {
    if instance == "both" {
        MODES.to_vec()
    } else {
        MODES.iter().copied().filter(|m| *m == instance).collect()
    }
}

/// How a game may be hosted (see the module comment). The first is its preference.
pub fn hosting_of(m: &Value, game: &str) -> Vec<String> {
    // added without its server (an owner hosting it until an admin adds it): players' PCs only
    if m["hosted_only"].as_bool() == Some(true) {
        return vec!["player_hosted".into()];
    }
    let g = game_of(m, game).cloned().unwrap_or(Value::Null);
    let explicit = g["hosting"].as_array().or(m["hosting"].as_array());
    if let Some(a) = explicit {
        let mut out: Vec<String> = vec![];
        for x in a.iter().filter_map(|x| x.as_str()) {
            if KINDS.contains(&x) && !out.iter().any(|o| o == x) {
                out.push(x.to_string());
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    // nothing to run on a Llamble: the package says "none", or has no server at all
    let pkg_none = m["server"].is_null() || m["server"].as_str() == Some("none") || m["server"]["type"].as_str() == Some("none");
    let ty = match g["server"].as_str() {
        Some("none") => "none",
        None if pkg_none => "none",
        Some("player_hosted") => "player_hosted",
        Some("coordinated") => "coordinated",
        Some(_) => "dedicated",
        None => match m["server"]["type"].as_str() {
            Some("player_hosted") => "player_hosted",
            Some("coordinated") => "coordinated",
            _ => "dedicated",
        },
    };
    vec![ty.to_string()]
}

/// Where a match runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    /// on this Llamble (as before)
    Llamble,
    /// the game's server (or referee) on the host's PC, started by the Windows app
    Player,
    /// the game's own netcode: the host's game client is the server
    Coordinated,
    /// someone else's server (a sister instance's shared capacity, the studio's official
    /// servers, hosted servers): not built yet, see `external_server`
    External(Value),
    /// nothing to run: the player's own game is the whole game (`none`)
    Local,
}

impl Plan {
    pub fn player(&self) -> bool {
        matches!(self, Plan::Player | Plan::Coordinated)
    }
}

pub struct Inputs<'a> {
    /// the setting for this lobby (instance narrowed by its server)
    pub mode: &'a str,
    /// with "players": an admin allowed this game to run here anyway
    pub exception: bool,
    pub hosting: &'a [String],
    /// this Llamble has room for another match (for "both")
    pub room: bool,
    /// someone in the lobby can host
    pub can_host: bool,
    /// someone else's server, if one is available
    pub external: Option<Value>,
}

/// Where a match runs, or why it can't start.
pub fn plan(i: &Inputs) -> Result<Plan, (String, String)> {
    let has = |k: &str| i.hosting.iter().any(|h| h == k);
    let ded = has("dedicated");
    let kind = if has("player_hosted") {
        Some(Plan::Player)
    } else if has("coordinated") {
        Some(Plan::Coordinated)
    } else {
        None
    };
    let prefer_player = i.hosting.first().map(|h| h != "dedicated").unwrap_or(false);
    let no_host = || Err(("no_host".to_string(), NO_HOST.to_string()));
    // a game with nothing to run plays everywhere, whatever the setting
    if i.hosting.first().map(|h| h == "none").unwrap_or(false) || (!ded && kind.is_none() && has("none")) {
        return Ok(Plan::Local);
    }
    match i.mode {
        "players" => {
            if ded && i.exception {
                return Ok(Plan::Llamble);
            }
            if let Some(k) = kind {
                return if i.can_host { Ok(k) } else { no_host() };
            }
            if let Some(x) = &i.external {
                return Ok(Plan::External(x.clone()));
            }
            Err(("needs_dedicated".into(), NEEDS_DEDICATED.into()))
        }
        "both" => match (ded, kind) {
            (true, Some(k)) => {
                if i.can_host && (prefer_player || !i.room) {
                    Ok(k)
                } else {
                    Ok(Plan::Llamble)
                }
            }
            (true, None) => Ok(Plan::Llamble),
            (false, Some(k)) => {
                if i.can_host {
                    Ok(k)
                } else {
                    no_host()
                }
            }
            (false, None) => Ok(Plan::Llamble),
        },
        // "llamble": here whenever the game can run here
        _ => match (ded, kind) {
            (false, Some(k)) => {
                if i.can_host {
                    Ok(k)
                } else {
                    no_host()
                }
            }
            _ => Ok(Plan::Llamble),
        },
    }
}

/// A game in the library on this Llamble: how it will be hosted, without a lobby.
/// `how`: "llamble" | "player" | "either" | "external" | "unavailable" | "local" (nothing to
/// run: the game just opens).
pub fn library_state(mode: &str, exception: bool, hosting: &[String], external: bool) -> Value {
    let has = |k: &str| hosting.iter().any(|h| h == k);
    let ded = has("dedicated");
    let player = has("player_hosted") || has("coordinated");
    let how = match mode {
        // nothing to run: it just opens, in every mode
        _ if hosting.first().map(|h| h == "none").unwrap_or(false) || (!ded && !player && has("none")) => "local",
        "players" if ded && exception => "llamble",
        "players" if player => "player",
        "players" if external => "external",
        "players" => "unavailable",
        "both" if ded && player => "either",
        _ if !ded && player => "player",
        _ => "llamble",
    };
    let mut v = json!({ "how": how, "hosting": hosting, "exception": exception });
    if how == "unavailable" {
        v["text"] = json!(NEEDS_DEDICATED);
        // what would make it playable here: an admin's exception now; the rest come later
        v["options"] = json!([
            { "id": "exception", "text": "An admin can allow this game's server on this Llamble", "available": true },
            { "id": "sister", "text": "A sister instance that shares its game servers", "available": false },
            { "id": "studio", "text": "The studio's official servers", "available": false },
            { "id": "hosted", "text": "Hosted game servers", "available": false },
        ]);
    }
    if how == "player" || how == "either" {
        v["needs_host"] = json!("Someone on the Llamble Windows app hosts the match");
    }
    v
}

/// One side of a player-hosted connection.
#[derive(Clone, Debug, Default)]
pub struct Party {
    /// from the stranger network (not this Llamble, not a sister instance)
    pub stranger: bool,
    /// "Always use the relay" (their own, or a parent's for a kid)
    pub always_relay: bool,
    /// on a desktop app that can open a direct connection (browsers and phones can't)
    pub can_direct: bool,
}

/// Why a player goes through the relay instead of straight to the host (None: try direct).
/// Only for player-hosted and coordinated matches.
pub fn relay_reason(player: &Party, host: &Party, relay_only: bool, spectator: bool) -> Option<&'static str> {
    if relay_only {
        return Some("relay_only");
    }
    if player.stranger || host.stranger {
        return Some("stranger");
    }
    if player.always_relay {
        return Some("your_setting");
    }
    if host.always_relay {
        return Some("host_setting");
    }
    if spectator {
        // their delay is applied here
        return Some("spectator");
    }
    if !player.can_direct {
        return Some("app");
    }
    None
}

/// Someone who could host the match.
#[derive(Clone, Debug)]
pub struct Cand {
    pub user: String,
    pub lobby_host: bool,
    pub rtt: Option<i64>,
    pub joined: i64,
}

/// The host: the lobby's host when they can, else the best connection (round trip to this
/// Llamble), then whoever joined first.
pub fn pick_host(c: &[Cand], not: &[String]) -> Option<String> {
    let c: Vec<&Cand> = c.iter().filter(|x| !not.contains(&x.user)).collect();
    if let Some(h) = c.iter().find(|x| x.lobby_host) {
        return Some(h.user.clone());
    }
    c.iter().min_by_key(|x| (x.rtt.unwrap_or(i64::MAX), x.joined)).map(|x| x.user.clone())
}

// ---------------------------------------------------------------- settings in the database

/// The setting for a lobby started in `guild` (or none): (mode, relay only).
pub async fn for_guild(state: &Shared, guild: Option<&str>) -> (String, bool) {
    let s = state.s();
    let row: Option<(Option<String>, bool)> = match guild {
        Some(g) => sqlx::query_as("SELECT mode, relay_only FROM game_hosting_guilds WHERE guild_id = ?").bind(g).fetch_optional(&state.db).await.ok().flatten(),
        None => None,
    };
    let (gm, gr) = row.unwrap_or((None, false));
    (narrow(&s.games_hosting, gm.as_deref()), s.games_relay_only || gr)
}

pub fn exception(state: &Shared, package: &str, game: &str) -> bool {
    let k = format!("{package}/{game}");
    state.s().games_hosting_exceptions.iter().any(|e| e == package || *e == k)
}

/// Someone else's server for a game that needs a dedicated server: a sister instance that
/// shares capacity, the studio's official servers, or hosted game servers. None exist yet
/// (they come with the Llamble network): always None.
pub async fn external_server(_state: &Shared, _package: &str, _game: &str) -> Option<Value> {
    None
}

/// A stranger-network account (not this Llamble's member, not a sister instance's guest).
pub async fn stranger(state: &Shared, uid: &str) -> bool {
    // Llamble Play: every player is a stranger (always relayed); staff aren't
    if crate::play::on() {
        let admin: Option<bool> = sqlx::query_scalar("SELECT is_admin FROM users WHERE id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
        if admin != Some(true) {
            return true;
        }
    }
    sqlx::query_scalar::<_, String>("SELECT kind FROM game_network_accounts WHERE user_id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten().as_deref() == Some("stranger")
}

/// "Always use the relay": their own setting, or a parent's for a kid.
pub async fn always_relay(state: &Shared, uid: &str) -> bool {
    let own: Option<bool> = sqlx::query_scalar("SELECT always_relay FROM game_hosting_users WHERE user_id = ?").bind(uid).fetch_optional(&state.db).await.ok().flatten();
    if own.unwrap_or(false) {
        return true;
    }
    crate::kids::is_kid(state, uid).await && crate::kids::settings(state, uid).await.games_always_relay
}

/// May this person host (beyond having the Windows app): kids only when a parent allows it.
pub async fn may_host(state: &Shared, uid: &str) -> bool {
    !crate::kids::is_kid(state, uid).await || crate::kids::settings(state, uid).await.games_host
}

pub async fn party(state: &Shared, uid: &str, can_direct: bool) -> Party {
    Party { stranger: stranger(state, uid).await, always_relay: always_relay(state, uid).await, can_direct }
}

// ---------------------------------------------------------------- the API

/// Your hosting settings, and this Llamble's (for everyone: the apps show where games run).
pub async fn get(State(state): State<Shared>, auth: AuthUser) -> ApiResult<Json<Value>> {
    let s = state.s();
    let own: Option<bool> = sqlx::query_scalar("SELECT always_relay FROM game_hosting_users WHERE user_id = ?").bind(&auth.id).fetch_optional(&state.db).await?;
    let ks = if auth.is_kid { Some(crate::kids::settings(&state, &auth.id).await) } else { None };
    Ok(Json(json!({
        "instance": { "mode": s.games_hosting, "relay_only": s.games_relay_only, "exceptions": s.games_hosting_exceptions },
        "me": {
            "always_relay": own.unwrap_or(false),
            // set by a parent for a kid (they can't turn it off themselves)
            "parent_relay": ks.as_ref().map(|k| k.games_always_relay).unwrap_or(false),
            "may_host": ks.as_ref().map(|k| k.games_host).unwrap_or(true),
        },
        "can_edit": manager(&state, &auth),
    })))
}

#[derive(Deserialize)]
pub struct MeReq {
    pub always_relay: bool,
}

/// "Always use the relay" for yourself (My Settings → Games).
pub async fn put_me(State(state): State<Shared>, auth: AuthUser, Json(r): Json<MeReq>) -> ApiResult<Json<Value>> {
    sqlx::query("INSERT OR REPLACE INTO game_hosting_users (user_id, always_relay) VALUES (?, ?)").bind(&auth.id).bind(r.always_relay).execute(&state.db).await?;
    Ok(Json(json!({ "ok": true, "always_relay": r.always_relay })))
}

async fn guild_admin(state: &Shared, auth: &AuthUser, gid: &str) -> ApiResult<()> {
    let p = crate::perms::guild_perms(&state.db, gid, &auth.id).await.unwrap_or(0);
    if p & crate::perms::MANAGE_GUILD == 0 {
        return Err(AppError::forbidden());
    }
    Ok(())
}

/// A server's game hosting (Server Settings → Games): narrower than the instance's, never wider.
pub async fn get_guild(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>) -> ApiResult<Json<Value>> {
    guild_admin(&state, &auth, &gid).await?;
    let s = state.s();
    let row: Option<(Option<String>, bool)> = sqlx::query_as("SELECT mode, relay_only FROM game_hosting_guilds WHERE guild_id = ?").bind(&gid).fetch_optional(&state.db).await?;
    let (mode, relay) = row.unwrap_or((None, false));
    let (eff, eff_relay) = for_guild(&state, Some(&gid)).await;
    Ok(Json(json!({
        "mode": mode, "relay_only": relay, "instance": { "mode": s.games_hosting, "relay_only": s.games_relay_only },
        "choices": server_choices(&s.games_hosting), "effective": { "mode": eff, "relay_only": eff_relay },
    })))
}

#[derive(Deserialize)]
pub struct GuildReq {
    /// null: the same as the instance
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub relay_only: bool,
}

pub async fn put_guild(State(state): State<Shared>, auth: AuthUser, Path(gid): Path<String>, Json(r): Json<GuildReq>) -> ApiResult<Json<Value>> {
    guild_admin(&state, &auth, &gid).await?;
    let inst = state.s().games_hosting;
    if let Some(m) = &r.mode {
        if !server_choices(&inst).contains(&m.as_str()) {
            return Err(AppError::bad("A server can only pick a narrower setting than this Llamble's"));
        }
    }
    sqlx::query("INSERT OR REPLACE INTO game_hosting_guilds (guild_id, mode, relay_only) VALUES (?, ?, ?)").bind(&gid).bind(&r.mode).bind(r.relay_only).execute(&state.db).await?;
    let (eff, eff_relay) = for_guild(&state, Some(&gid)).await;
    Ok(Json(json!({ "ok": true, "effective": { "mode": eff, "relay_only": eff_relay } })))
}

/// Instance settings, through Settings → Games on this Llamble (`/api/games/admin`).
pub fn check_instance(mode: Option<&str>, exceptions: Option<&[String]>) -> ApiResult<()> {
    if let Some(m) = mode {
        if !MODES.contains(&m) {
            return Err(AppError::bad("Game hosting is llamble, players or both"));
        }
    }
    if let Some(e) = exceptions {
        if e.len() > 200 || e.iter().any(|x| x.is_empty() || x.len() > 160) {
            return Err(AppError::bad("Exceptions are games (package or package/game)"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct NetReq {
    pub user: String,
    /// "sister" | "stranger" | null (a member)
    #[serde(default)]
    pub kind: Option<String>,
}

/// Tests only (LLAMBLE_GAME_TEST_NETWORK=1, Master Admin): mark an account as a sister or
/// stranger-network account, until the Llamble network fills this in for real.
pub async fn test_network(State(state): State<Shared>, auth: AuthUser, Json(r): Json<NetReq>) -> ApiResult<Json<Value>> {
    if std::env::var("LLAMBLE_GAME_TEST_NETWORK").as_deref() != Ok("1") || !auth.is_master {
        return Err(AppError::not_found());
    }
    match r.kind.as_deref() {
        Some(k @ ("sister" | "stranger")) => {
            sqlx::query("INSERT OR REPLACE INTO game_network_accounts (user_id, kind) VALUES (?, ?)").bind(&r.user).bind(k).execute(&state.db).await?;
        }
        _ => {
            sqlx::query("DELETE FROM game_network_accounts WHERE user_id = ?").bind(&r.user).execute(&state.db).await?;
        }
    }
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn servers_only_narrow() {
        assert_eq!(narrow("both", Some("players")), "players");
        assert_eq!(narrow("both", Some("llamble")), "llamble");
        assert_eq!(narrow("both", None), "both");
        assert_eq!(narrow("llamble", Some("players")), "llamble");
        assert_eq!(narrow("llamble", Some("both")), "llamble");
        assert_eq!(narrow("players", Some("both")), "players");
        assert_eq!(narrow("players", Some("llamble")), "players");
        assert_eq!(narrow("players", Some("players")), "players");
        assert_eq!(narrow("nonsense", None), "llamble");
        assert_eq!(server_choices("both"), vec!["llamble", "players", "both"]);
        assert_eq!(server_choices("players"), vec!["players"]);
    }

    #[test]
    fn hosting_from_the_manifest() {
        let m = json!({"server": {"type": "dedicated"}, "games": [{"id": "a"}, {"id": "b", "hosting": ["player_hosted", "dedicated", "bogus"]}]});
        assert_eq!(hosting_of(&m, "a"), h(&["dedicated"]));
        assert_eq!(hosting_of(&m, "b"), h(&["player_hosted", "dedicated"]));
        let m = json!({"hosting": ["dedicated", "player_hosted"], "server": {"type": "native"}, "games": [{"id": "chess", "server": "referee"}]});
        assert_eq!(hosting_of(&m, "chess"), h(&["dedicated", "player_hosted"]));
        let m = json!({"server": {"type": "coordinated"}, "games": [{"id": "x"}]});
        assert_eq!(hosting_of(&m, "x"), h(&["coordinated"]));
        let m = json!({"server": {"type": "native", "dedicated": {"protocol": "llamble-rt/1"}}, "games": [{"id": "x", "server": "player_hosted"}]});
        assert_eq!(hosting_of(&m, "x"), h(&["player_hosted"]));
        // nothing to run: said, or no server at all
        let m = json!({"games": [{"id": "solo", "slots": {"min": 1, "max": 1}}]});
        assert_eq!(hosting_of(&m, "solo"), h(&["none"]));
        let m = json!({"server": "none", "games": [{"id": "solo"}]});
        assert_eq!(hosting_of(&m, "solo"), h(&["none"]));
        let m = json!({"server": {"type": "native", "builds": {}}, "games": [{"id": "solo", "server": "none"}, {"id": "duel"}]});
        assert_eq!(hosting_of(&m, "solo"), h(&["none"]));
        assert_eq!(hosting_of(&m, "duel"), h(&["dedicated"]));
        let m = json!({"hosting": ["none"], "games": [{"id": "solo"}]});
        assert_eq!(hosting_of(&m, "solo"), h(&["none"]));
    }

    fn p(mode: &str, ex: bool, hosting: &[&str], room: bool, can: bool) -> Result<Plan, (String, String)> {
        plan(&Inputs { mode, exception: ex, hosting: &h(hosting), room, can_host: can, external: None })
    }

    #[test]
    fn where_matches_run() {
        // as before: Llamble runs games
        assert_eq!(p("llamble", false, &["dedicated"], true, true), Ok(Plan::Llamble));
        assert_eq!(p("llamble", false, &["dedicated", "player_hosted"], false, true), Ok(Plan::Llamble));
        // nothing to run here: player-hosted even so
        assert_eq!(p("llamble", false, &["coordinated"], true, true), Ok(Plan::Coordinated));
        assert_eq!(p("llamble", false, &["player_hosted"], true, false).unwrap_err().0, "no_host");
        // players host
        assert_eq!(p("players", false, &["dedicated", "player_hosted"], true, true), Ok(Plan::Player));
        assert_eq!(p("players", false, &["dedicated"], true, true).unwrap_err().0, "needs_dedicated");
        assert_eq!(p("players", true, &["dedicated"], true, true), Ok(Plan::Llamble));
        assert_eq!(p("players", false, &["player_hosted"], true, false).unwrap_err().0, "no_host");
        let ext = plan(&Inputs { mode: "players", exception: false, hosting: &h(&["dedicated"]), room: true, can_host: false, external: Some(json!({"by": "sister"})) });
        assert!(matches!(ext, Ok(Plan::External(_))));
        // both: room here, or the game's preference
        assert_eq!(p("both", false, &["dedicated", "player_hosted"], true, true), Ok(Plan::Llamble));
        assert_eq!(p("both", false, &["dedicated", "player_hosted"], false, true), Ok(Plan::Player));
        assert_eq!(p("both", false, &["dedicated", "player_hosted"], false, false), Ok(Plan::Llamble));
        assert_eq!(p("both", false, &["player_hosted", "dedicated"], true, true), Ok(Plan::Player));
        assert_eq!(p("both", false, &["dedicated"], false, true), Ok(Plan::Llamble));
        // nothing to run: it plays in every mode, with nobody able to host
        for mode in MODES {
            assert_eq!(p(mode, false, &["none"], false, false), Ok(Plan::Local));
        }
    }

    #[test]
    fn library() {
        assert_eq!(library_state("players", false, &h(&["dedicated"]), false)["how"], "unavailable");
        assert_eq!(library_state("players", false, &h(&["dedicated"]), false)["text"], NEEDS_DEDICATED);
        assert_eq!(library_state("players", true, &h(&["dedicated"]), false)["how"], "llamble");
        assert_eq!(library_state("players", false, &h(&["dedicated"]), true)["how"], "external");
        assert_eq!(library_state("players", false, &h(&["dedicated", "player_hosted"]), false)["how"], "player");
        assert_eq!(library_state("both", false, &h(&["dedicated", "player_hosted"]), false)["how"], "either");
        assert_eq!(library_state("llamble", false, &h(&["dedicated"]), false)["how"], "llamble");
        assert_eq!(library_state("llamble", false, &h(&["coordinated"]), false)["how"], "player");
        for mode in MODES {
            assert_eq!(library_state(mode, false, &h(&["none"]), false)["how"], "local");
            assert!(library_state(mode, false, &h(&["none"]), false)["text"].is_null());
        }
    }

    #[test]
    fn direct_or_relayed() {
        let member = Party { can_direct: true, ..Default::default() };
        let stranger = Party { stranger: true, can_direct: true, ..Default::default() };
        let careful = Party { always_relay: true, can_direct: true, ..Default::default() };
        let phone = Party::default();
        // members (and sister guests, and kids) connect direct
        assert_eq!(relay_reason(&member, &member, false, false), None);
        // strangers are relayed both ways
        assert_eq!(relay_reason(&stranger, &member, false, false), Some("stranger"));
        assert_eq!(relay_reason(&member, &stranger, false, false), Some("stranger"));
        assert_eq!(relay_reason(&careful, &member, false, false), Some("your_setting"));
        assert_eq!(relay_reason(&member, &careful, false, false), Some("host_setting"));
        assert_eq!(relay_reason(&member, &member, true, false), Some("relay_only"));
        assert_eq!(relay_reason(&member, &member, false, true), Some("spectator"));
        assert_eq!(relay_reason(&phone, &member, false, false), Some("app"));
    }

    #[test]
    fn picking_the_host() {
        let c = |u: &str, h: bool, rtt: Option<i64>, j: i64| Cand { user: u.into(), lobby_host: h, rtt, joined: j };
        let all = vec![c("a", false, Some(80), 1), c("b", true, Some(200), 2), c("c", false, Some(20), 3)];
        assert_eq!(pick_host(&all, &[]), Some("b".into()));
        assert_eq!(pick_host(&all, &["b".into()]), Some("c".into()));
        let none = vec![c("a", false, None, 5), c("d", false, None, 1)];
        assert_eq!(pick_host(&none, &[]), Some("d".into()));
        assert_eq!(pick_host(&[], &[]), None);
    }
}
