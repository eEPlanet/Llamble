//! Player-hosted matches: the host's app, the connection details, and the relay.
//!
//! The Llamble Windows app tells this Llamble it can host (`game_host_ready` on the gateway,
//! with the addresses its direct-link listener has). When a match is player-hosted, Llamble
//! sends that app `GAME_HOST {op: "start", proc, kind, package, version, base, ...}`: it
//! downloads the game's server build for its platform (checked against the store's signed
//! manifest, like a native client), starts it, and passes its JSON lines both ways over the
//! same gateway connection (`GAME_HOST {op: "line"}` in, `game_host_line` out). For this
//! Llamble a player-hosted server is a game server like any other (rt.rs, referee.rs): the
//! lobby, seats, voice, results and every limit work the same. It runs no game logic.
//!
//! The relay: players who aren't connected straight to the host reach the match exactly as
//! they reach a Llamble-run one: the gateway (`game_rt` and binary frames in, `GAME_RT` and
//! binary frames out). This Llamble forwards between them and the host's server: the relay is
//! the existing llamble-rt/1 transport, so browsers, phones and every existing game work
//! unchanged. (WebSocket over TCP, like everything else here; a UDP relay for native builds
//! would need its own port on the Llamble and is left for later.)
//!
//! Direct links: for a player the rules allow (hosting::relay_reason), Llamble sends the host
//! `{op: "expect", match, conn, key}` and the player's app `GAME_LINK {op: "offer", match,
//! session, conn, key, candidates}`. The player's app connects to the host's listener (TCP,
//! JSON lines, "llamble-direct/1"), proves the key, and the host's app reports
//! `game_host_direct {match, conn, on: true}`. From then on the host's app sends that player
//! their snaps and messages itself, and the relay skips them (rt::set_direct). If the link
//! drops (either side reports it), the player moves back to the relay without leaving: the
//! server sees them join again with the same conn and sends a full snap.
//!
//! Launch tickets (protection layer 5) aren't built yet: `launch_ticket` is where Llamble will
//! issue them (to the host's server and every player), and the host's app checks them where
//! it checks a direct link's key (client/electron/gamehost.cjs `checkTicket`). Today the
//! ticket is null and the check passes.

use super::hosting;
use crate::state::Shared;
use dashmap::DashMap;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;

/// An app that said it can host (or connect direct).
#[derive(Clone)]
pub struct Reg {
    pub user: String,
    pub tx: UnboundedSender<String>,
    pub platform: String,
    /// may host (a Windows app); other desktop apps can still connect direct
    pub host: bool,
    /// can open direct links (desktop apps; browsers and phones can't)
    pub direct: bool,
    /// its direct-link listener's addresses ("ip:port"), plus the address this Llamble sees
    pub candidates: Vec<String>,
}

/// gateway connection -> its app
static REGS: Lazy<DashMap<u64, Reg>> = Lazy::new(Default::default);
/// player-hosted referees: proc -> the gateway connection that runs it
static REFS: Lazy<DashMap<u64, u64>> = Lazy::new(Default::default);
/// direct-link offers made: (match, conn) -> (key, the player's user)
static OFFERS: Lazy<DashMap<(String, String), (String, String)>> = Lazy::new(Default::default);
/// relay decisions told to players: (match, conn) -> the reason
static RELAYED: Lazy<DashMap<(String, String), String>> = Lazy::new(Default::default);

/// The platforms that may host. Only the Windows app today (later Mac and Linux); tests and the
/// demo add linux-x64 with LLAMBLE_GAME_HOST_PLATFORMS.
pub fn host_platforms() -> Vec<String> {
    let mut v = vec!["windows-x64".to_string()];
    if let Ok(x) = std::env::var("LLAMBLE_GAME_HOST_PLATFORMS") {
        for p in x.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            if !v.iter().any(|q| q == p) {
                v.push(p.to_string());
            }
        }
    }
    v
}

/// How long the host's app has to get the server going (download included).
pub fn host_start_s() -> u64 {
    std::env::var("LLAMBLE_GAME_HOST_START_S").ok().and_then(|v| v.parse().ok()).unwrap_or(120)
}

/// Something for the host's app (over its own gateway connection). False: it's gone.
pub fn to_host(conn: u64, d: Value) -> bool {
    match REGS.get(&conn) {
        Some(r) => r.tx.send(json!({ "t": "GAME_HOST", "d": d }).to_string()).is_ok(),
        None => false,
    }
}

fn to_user(state: &Shared, uid: &str, d: Value) {
    state.hub.send_user(uid, "GAME_LINK", &d);
}

/// The launch ticket for someone in this match (protection layer 5). Not built yet: None.
/// When it is, Llamble signs a short-lived ticket here (game, person, expiry) for the host's
/// server and for every player, and nothing starts without one.
pub fn launch_ticket(_lobby: &str, _user: &str) -> Option<String> {
    None
}

// ---------------------------------------------------------------- the gateway

/// `game_host_ready {platform, host, direct, candidates}` from an app (again whenever its
/// listener changes). `peer`: the address this Llamble sees it at (a candidate too).
pub fn ready(user: &str, conn: u64, tx: UnboundedSender<String>, v: &Value, peer: Option<std::net::IpAddr>) {
    let platform: String = v["platform"].as_str().unwrap_or("").chars().take(20).collect();
    let host = v["host"].as_bool().unwrap_or(true) && host_platforms().contains(&platform);
    let direct = v["direct"].as_bool().unwrap_or(true);
    let mut candidates: Vec<String> = v["candidates"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str()).filter(|x| x.parse::<std::net::SocketAddr>().is_ok()).take(8).map(String::from).collect())
        .unwrap_or_default();
    // the address seen from here, with the listener's port
    if let (Some(ip), Some(port)) = (peer, candidates.first().and_then(|c| c.parse::<std::net::SocketAddr>().ok()).map(|a| a.port())) {
        let c = std::net::SocketAddr::new(ip, port).to_string();
        if !ip.is_loopback() && !candidates.contains(&c) {
            candidates.push(c);
        }
    }
    REGS.insert(conn, Reg { user: user.to_string(), tx, platform, host, direct, candidates });
}

/// The app on this connection can't host any more (or the connection closed): its servers here
/// are gone (their lobbies hand the matches to a new host, or end them cleanly).
pub fn gone(conn: u64) {
    let Some((_, reg)) = REGS.remove(&conn) else { return };
    coord_host_gone(&reg.user);
    for n in super::rt::hosted_on(conn) {
        super::rt::host_gone(n);
    }
    let refs: Vec<u64> = REFS.iter().filter(|e| *e.value() == conn).map(|e| *e.key()).collect();
    for n in refs {
        REFS.remove(&n);
        super::referee::host_gone(n);
    }
}

/// A connection of this person's that can host (their Windows app), if any.
pub fn host_conn(user: &str) -> Option<u64> {
    REGS.iter().find(|r| r.user == user && r.host).map(|r| *r.key())
}

/// Can this person's app open direct links.
pub fn can_direct(user: &str) -> bool {
    REGS.iter().any(|r| r.user == user && r.direct)
}

fn candidates(conn: u64) -> Vec<String> {
    REGS.get(&conn).map(|r| r.candidates.clone()).unwrap_or_default()
}

/// `game_host_line {proc, line}`: a line from a server the host's app runs.
pub fn line(user: &str, conn: u64, v: &Value) {
    let Some(n) = v["proc"].as_u64() else { return };
    let line = match &v["line"] {
        Value::String(s) => s.clone(),
        x if x.is_object() => x.to_string(),
        _ => return,
    };
    if REFS.get(&n).map(|c| *c == conn).unwrap_or(false) {
        if REGS.get(&conn).map(|r| r.user == user).unwrap_or(false) && line.len() <= 64 * 1024 {
            super::referee::host_line(n, line);
        }
        return;
    }
    super::rt::host_line(n, user, conn, line);
}

/// `game_host_exit {proc}`: the server on the host's PC stopped.
pub fn exit(user: &str, conn: u64, v: &Value) {
    let Some(n) = v["proc"].as_u64() else { return };
    if REFS.get(&n).map(|c| *c == conn).unwrap_or(false) {
        REFS.remove(&n);
        super::referee::host_gone(n);
        return;
    }
    if super::rt::proc_of(n).and_then(|p| p.link.clone()).map(|l| l.user == user && l.conn == conn).unwrap_or(false) {
        super::rt::host_gone(n);
    }
}

pub fn referee_started(n: u64, conn: u64) {
    REFS.insert(n, conn);
}

/// `game_host_direct {match, conn, on}`: the host's app says a player's direct link is up
/// (they proved the key) or down.
pub fn direct(state: &Shared, user: &str, conn: u64, v: &Value) {
    let (Some(mid), Some(c)) = (v["match"].as_str(), v["conn"].as_str()) else { return };
    let on = v["on"].as_bool().unwrap_or(false);
    // only the match's own host
    let Some(n) = super::rt::proc_of_match(mid) else { return };
    let Some(link) = super::rt::proc_of(n).and_then(|p| p.link.clone()) else { return };
    if link.user != user || link.conn != conn {
        return;
    }
    let key = (mid.to_string(), c.to_string());
    let Some(player) = OFFERS.get(&key).map(|o| o.1.clone()) else { return };
    if on && RELAYED.contains_key(&key) {
        // the rules changed since the offer: relayed
        to_host(conn, json!({ "op": "drop", "match": mid, "conn": c }));
        return;
    }
    if super::rt::set_direct(mid, c, on) || !on {
        if on {
            to_host(conn, json!({ "op": "direct_ok", "match": mid, "conn": c }));
        }
        to_user(state, &player, json!({ "op": "use", "match": mid, "link": if on { "direct" } else { "relay" } }));
    }
}

/// `game_link_lost {match}`: a player's app lost its direct link: back on the relay.
pub fn link_lost(state: &Shared, user: &str, v: &Value) {
    let Some(mid) = v["match"].as_str() else { return };
    let Some(ci) = super::rt::conns_of(mid).into_iter().find(|c| c.user == user) else { return };
    let host = super::rt::proc_of_match(mid).and_then(super::rt::proc_of).and_then(|p| p.link.clone());
    if super::rt::set_direct(mid, &ci.conn, false) {
        if let Some(h) = host {
            to_host(h.conn, json!({ "op": "drop", "match": mid, "conn": ci.conn }));
        }
    }
    to_user(state, user, json!({ "op": "use", "match": mid, "link": "relay" }));
}

// ---------------------------------------------------------------- connection details

/// A player-hosted match's links follow its conns: each new conn is offered a direct link
/// when the rules allow it (and told why not otherwise). Llamble-run matches never get here.
pub struct LinkCtx {
    pub package: String,
    pub lobby: String,
    pub mid: String,
    pub host: String,
    /// the server the lobby started in (its "relay only", and the Llamble's, checked each time)
    pub guild: Option<String>,
    /// spectators (their delay is kept on this Llamble)
    pub spectators: Vec<String>,
}

pub fn sync(state: &Shared, ctx: LinkCtx) {
    let st = state.clone();
    tokio::spawn(async move { sync_now(&st, &ctx).await });
}

async fn sync_now(state: &Shared, ctx: &LinkCtx) {
    let Some(n) = super::rt::proc_of_match(&ctx.mid) else { return };
    let Some(link) = super::rt::proc_of(n).and_then(|p| p.link.clone()) else { return };
    let host_party = hosting::party(state, &ctx.host, true).await;
    let relay_only = hosting::for_guild(state, ctx.guild.as_deref()).await.1;
    let conns = super::rt::conns_of(&ctx.mid);
    // gone: forget their offers
    OFFERS.retain(|(m, c), _| m != &ctx.mid || conns.iter().any(|x| &x.conn == c));
    RELAYED.retain(|(m, c), _| m != &ctx.mid || conns.iter().any(|x| &x.conn == c));
    for c in conns.iter().filter(|c| c.live) {
        let key = (ctx.mid.clone(), c.conn.clone());
        let spectator = c.slot.is_none() || ctx.spectators.contains(&c.user);
        let reason = if c.user == ctx.host && !spectator {
            // the host's own app: its server is on the same PC
            None
        } else {
            let me = hosting::party(state, &c.user, can_direct(&c.user)).await;
            hosting::relay_reason(&me, &host_party, relay_only, spectator)
        };
        match reason {
            Some(r) => {
                if c.direct {
                    // relayed now (a setting changed): drop the direct link
                    super::rt::set_direct(&ctx.mid, &c.conn, false);
                    to_host(link.conn, json!({ "op": "drop", "match": ctx.mid, "conn": c.conn }));
                }
                OFFERS.remove(&key);
                if RELAYED.get(&key).map(|x| x.as_str() != r).unwrap_or(true) {
                    RELAYED.insert(key, r.to_string());
                    to_user(state, &c.user, json!({ "op": "use", "package": ctx.package, "match": ctx.mid, "session": ctx.mid, "link": "relay", "reason": r }));
                }
            }
            None => {
                RELAYED.remove(&key);
                if OFFERS.contains_key(&key) {
                    continue;
                }
                let k: [u8; 16] = rand::random();
                let k = hex::encode(k);
                OFFERS.insert(key, (k.clone(), c.user.clone()));
                let cands = if c.user == ctx.host { candidates(link.conn).into_iter().filter(|a| a.starts_with("127.0.0.1:")).collect() } else { candidates(link.conn) };
                let ticket = launch_ticket(&ctx.lobby, &c.user);
                to_host(link.conn, json!({ "op": "expect", "proc": n, "match": ctx.mid, "conn": c.conn, "key": k, "slot": c.slot, "ticket_needed": ticket.is_some() }));
                to_user(state, &c.user, json!({
                    "op": "offer", "package": ctx.package, "match": ctx.mid, "session": ctx.mid, "conn": c.conn, "key": k,
                    "candidates": cands, "ticket": ticket,
                }));
            }
        }
    }
}

/// The match is over (or moved): forget its links.
pub fn forget(mid: &str) {
    OFFERS.retain(|(m, _), _| m != mid);
    RELAYED.retain(|(m, _), _| m != mid);
}

/// How each member of a match reaches it, for the lobby page and tests: conn -> "direct" |
/// "relay" (with a reason) | "offered".
pub fn links(mid: &str) -> Value {
    let mut out = serde_json::Map::new();
    for c in super::rt::conns_of(mid) {
        let key = (mid.to_string(), c.conn.clone());
        let v = if c.direct {
            json!({ "link": "direct" })
        } else if let Some(r) = RELAYED.get(&key) {
            json!({ "link": "relay", "reason": r.clone() })
        } else if OFFERS.contains_key(&key) {
            json!({ "link": "relay", "offered": true })
        } else {
            json!({ "link": "relay" })
        };
        out.insert(c.user.clone(), v);
    }
    Value::Object(out)
}

/// The platform of the app on this connection ("windows-x64").
pub fn platform_of(conn: u64) -> String {
    REGS.get(&conn).map(|r| r.platform.clone()).unwrap_or_default()
}

// ---------------------------------------------------------------- coordinated games

/// A coordinated match (the game's own netcode; the host's game client is its server): who's
/// in it and in which slot, and who hosts. Llamble relays what can't go direct.
struct Coord {
    package: String,
    host: String,
    /// user -> slot (None: watching)
    members: std::collections::HashMap<String, Option<usize>>,
    /// per sender: messages this second, and when the second started
    rate: std::collections::HashMap<String, (u32, i64)>,
}

static COORDS: Lazy<DashMap<String, Coord>> = Lazy::new(Default::default);
/// coordinated messages per sender a second, and their size
const COORD_HZ: u32 = 256;
const COORD_MAX: usize = 16 * 1024;

pub fn coord_open(session: &str, package: &str, host: &str, members: Vec<(String, Option<usize>)>) {
    COORDS.insert(session.to_string(), Coord { package: package.to_string(), host: host.to_string(), members: members.into_iter().collect(), rate: Default::default() });
}

pub fn coord_close(session: &str) {
    COORDS.remove(session);
}

/// The coordinated sessions this person hosts (their app went away: those matches lose
/// their host).
fn coord_hosted_by(user: &str) -> Vec<String> {
    COORDS.iter().filter(|c| c.host == user).map(|c| c.key().clone()).collect()
}

/// The host's app is gone: their coordinated matches lose their host.
pub fn coord_host_gone(user: &str) {
    if host_conn(user).is_some() {
        return;
    }
    for s in coord_hosted_by(user) {
        COORDS.remove(&s);
        let _ = super::rt::EVENTS.0.send(super::rt::Ev::HostLost { m: s, checkpoint: None });
    }
}

/// `game_coord {package, msg: {op: "coord_send", session, to, d | b, reliable?}}`: the
/// relay for a coordinated game. Players send only to the host (`to: "host"`); the host sends
/// to a slot, a list of slots or "all". Recipients get `GAME_RT {package, msg: {op:
/// "coord_recv", session, from, d | b, reliable}}` (`from`: the sender's slot, or "host").
/// Llamble never reads `d` or `b`.
pub fn coord(state: &Shared, user: &str, v: &Value) {
    let msg = &v["msg"];
    if msg["op"].as_str() != Some("coord_send") {
        return;
    }
    let Some(session) = msg["session"].as_str() else { return };
    let size = msg["d"].to_string().len().max(msg["b"].as_str().map(|b| b.len()).unwrap_or(0));
    if size > COORD_MAX {
        return;
    }
    let Some(mut c) = COORDS.get_mut(session) else { return };
    if v["package"].as_str() != Some(c.package.as_str()) || !c.members.contains_key(user) {
        return;
    }
    let now = crate::error::now_ms();
    let r = c.rate.entry(user.to_string()).or_insert((0, now));
    if now - r.1 >= 1000 {
        *r = (0, now);
    }
    r.0 += 1;
    if r.0 > COORD_HZ {
        return;
    }
    let from_host = c.host == user;
    let to: Vec<String> = if !from_host {
        // players reach only the host
        if msg["to"].as_str().unwrap_or("host") != "host" {
            return;
        }
        vec![c.host.clone()]
    } else {
        match &msg["to"] {
            Value::String(s) if s == "all" => c.members.keys().filter(|u| *u != user).cloned().collect(),
            Value::Number(n) => c.members.iter().filter(|(_, s)| s.map(|s| s as u64) == n.as_u64()).map(|(u, _)| u.clone()).collect(),
            Value::Array(a) => {
                let want: Vec<u64> = a.iter().filter_map(|x| x.as_u64()).collect();
                c.members.iter().filter(|(_, s)| s.map(|s| want.contains(&(s as u64))).unwrap_or(false)).map(|(u, _)| u.clone()).collect()
            }
            _ => return,
        }
    };
    let from: Value = if from_host { json!("host") } else { json!(c.members.get(user).cloned().flatten()) };
    let mut out = json!({ "op": "coord_recv", "session": session, "from": from, "reliable": msg["reliable"].as_bool().unwrap_or(true) });
    if msg.get("b").is_some() {
        out["b"] = msg["b"].clone();
    } else {
        out["d"] = msg["d"].clone();
    }
    let package = c.package.clone();
    drop(c);
    for u in to {
        state.hub.send_user(&u, "GAME_RT", &json!({ "package": package, "msg": out }));
    }
}
