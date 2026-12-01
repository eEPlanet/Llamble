# Real-time games (protocol llamble-rt/1) with tests/fake_rt_server.py: the dedicated server
# warming up when a lobby opens or at Start, matches and conns (join, leave, away and back with
# the same conn and a full snap first), input coalescing and the caps (rate_limited, then a
# kick), slot checks, spectators (delayed snaps, can't send), hidden information, results into
# leaderboards, status and highlights, a crash ending the game, three crashes stopping the
# package's server (and an admin turning it back on), idle shutdown, a second process when the
# first is full, the pre-game world (begin, rematch) and joining a match in progress.
# Then (docs section 10): a package with a referee and a dedicated server (server.dedicated),
# teams in a real-time game (create, join, start), binary frames and streams on the gateway
# socket (latest wins per stream, the member's limits, rt_rate, too_big, binary snaps and
# messages, a team target, a full snap), standings, log lines for staff, the server flagging a
# player (warn the host, then remove), no network for the process, the host's stop (ended, or
# closed after 10 s), max_minutes, blobs the server shares, and the spectator delay for binary.
# Needs LLAMBLE_GAME_GRACE_MS=4000, LLAMBLE_GAME_IDLE_S=2, LLAMBLE_GAME_MINUTE_MS=4000 and LLAMBLE_STORE_URL=http://127.0.0.1:8188
# (run_all.sh sets them).
import base64, json, os, struct, sys, threading, time, requests
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

def manifest(pid, warm="on_lobby", world=False, jip=False, per_process=8, min_slots=1, max_slots=2):
    return {
        "id": pid, "name": "Dot Race " + pid, "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
        "games": [{
            "id": "race", "name": "Dot race", "slots": {"min": min_slots, "max": max_slots}, "kids_ok": True,
            "bots": {"fill": True, "levels": [1]}, "spectate": {"allowed": True, "modes": ["feed", "follow", "free"]},
            "competitive": True, "join_in_progress": jip, "lobby_world": world, "server": "dedicated",
            "options": [{"key": "goal", "label": "Goal", "type": "choice", "default": 0, "choices": [{"label": "5", "value": 5}, {"label": "3", "value": 3}]}],
            "stats": [{"id": "steps", "name": "Steps", "kind": "sum"}],
            "achievements": [{"id": "speedy", "name": "Speedy", "goal": "game"}, {"id": "first_win", "name": "First win", "goal": {"stat": "wins", "value": 99}}],
        }],
        "client": {"web": "client/web/index.html"},
        "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"},
                   "needs": {"ram_mb": 64}, "rt": {"input_hz": 10, "snap_hz": 15, "max_conns_per_match": 12},
                   "matches_per_process": per_process, "warm": warm, "idle_shutdown_s": 10},
    }
FILES = {"server/linux/dot-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(),
         "client/web/index.html": b"<!doctype html><title>dots</title>"}

# ---- accounts, the store link, the packages
s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X, Y, Z = reg("wren"), reg("xena"), reg("yuri"), reg("zane")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
WID, XID, YID, ZID = me(W), me(X), me(Y), me(Z)
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text
assert ok(requests.get(B + "/api/games/admin", headers=H(A)))["enabled"]
RACE, COLD, WORLD = "rt.race", "rt.cold", "rt.world"
for pid, m in ((RACE, manifest(RACE, per_process=1)), (COLD, manifest(COLD, warm="on_start")), (WORLD, manifest(WORLD, world=True, jip=True, max_slots=3))):
    ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, FILES)))

def servers(pkg=None):
    r = ok(requests.get(B + "/api/games/servers", headers=H(A)))
    return r if pkg is None else [x for x in r["servers"] if x["kind"] == "dedicated" and x["package"] == pkg and not x["stopping"]]
def until(pred, what, timeout=8):
    end = time.time() + timeout
    while time.time() < end:
        v = pred()
        if v: return v
        time.sleep(0.1)
    raise AssertionError("timed out waiting for " + what)
assert requests.get(B + "/api/games/servers", headers=H(W)).status_code == 403, "only people who manage games"

class Ear:
    def __init__(self, t):
        self.t = t; self.ev = []; self.bins = []; self.open()
    def open(self):
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + self.t)
        self.ws.recv()
        self.alive = True
        threading.Thread(target=self.loop, args=(self.ws,), daemon=True).start()
    def loop(self, ws):
        while self.alive:
            try:
                raw = ws.recv()
                if isinstance(raw, bytes):
                    self.bins.append((time.time(), raw)); continue
                m = json.loads(raw)
            except Exception:
                return
            if m.get("t") in ("GAME", "GAME_RT"):
                m["at"] = time.time()
                self.ev.append(m)
    def close(self):
        self.alive = False; self.ws.close()
    def game(self):
        return [e["d"]["msg"] for e in list(self.ev) if e["t"] == "GAME"]
    def rt(self):
        return [dict(e["d"]["msg"], at=e["at"]) for e in list(self.ev) if e["t"] == "GAME_RT"]
    def wait(self, pred, what, timeout=8, rt=False):
        end = time.time() + timeout
        while time.time() < end:
            for m in (self.rt() if rt else self.game()):
                if pred(m): return m
            time.sleep(0.03)
        raise AssertionError(f"timed out waiting for {what}: {(self.rt() if rt else self.game())[-3:]}")
    def clear(self):
        self.ev.clear(); self.bins.clear()
    def send_bin(self, session, payload, stream=0, reliable=False, seq=0):
        self.ws.send_binary(bytes([1, 1 if reliable else 0, stream, 0]) + struct.pack("<II", fnv(session), seq) + payload)
    def frames(self):
        out = []
        for at, b in list(self.bins):
            out.append({"at": at, "ver": b[0], "flags": b[1], "stream": b[2], "from": b[3], "hash": struct.unpack("<I", b[4:8])[0],
                        "tick": struct.unpack("<I", b[8:12])[0], "p": b[12:]})
        return out
    def wait_bin(self, pred, what, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for f in self.frames():
                if pred(f): return f
            time.sleep(0.03)
        raise AssertionError(f"timed out waiting for {what}: {self.frames()[-3:]}")
    def send(self, pkg, msg):
        self.ws.send(json.dumps({"op": "game_rt", "package": pkg, "msg": msg}))

def fnv(s):
    h = 0x811c9dc5
    for b in s.encode():
        h = ((h ^ b) * 0x01000193) & 0xffffffff
    return h

ew, ex, ey, ez = Ear(W), Ear(X), Ear(Y), Ear(Z)
def call(t, msg, pkg):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": pkg, "msg": msg}))
def snap(e, pred=lambda m: True, what="snap", timeout=8):
    return e.wait(lambda m: m["op"] == "rt_snap" and pred(m), what, timeout, rt=True)
def ask(e, pkg, session, d, pred, what):
    e.send(pkg, {"op": "rt_send", "session": session, "d": d})
    return e.wait(lambda m: m["op"] == "rt_msg" and pred(m["d"]), what, rt=True)["d"]

# ---- warm on_start: nothing runs until Start; then the match, the rates, a full snap first
call(W, {"op": "host", "game": "race"}, COLD)
ew.wait(lambda m: m["op"] == "lobby", "cold lobby")
time.sleep(1.2)
assert servers(COLD) == [], "on_start: no process before Start"
assert call(W, {"op": "start"}, COLD)["ok"]
st = ew.wait(lambda m: m["op"] == "start", "start")
assert st["slot"] == 0 and st["rt"] == {"input_hz": 10, "snap_hz": 15}, st
first = snap(ew, what="first snap")
assert first["full"] is True and first["session"] == st["session"], "a full snap comes first after joining"
sv = servers(COLD)
assert len(sv) == 1 and sv[0]["engine"] == "fake" and [x["match"] for x in sv[0]["matches"]] == [st["session"]] and sv[0]["matches"][0]["conns"] == 1, sv
assert "fake rt: started" in sv[0]["stderr"]
assert ew.wait(lambda m: m["op"] == "lobby" and (m["lobby"].get("status") or {}).get("line") == "Race to 5", "status from the server")
assert not any(m["op"] == "view" for m in ew.game()), "no views for real-time games"
assert call(W, {"op": "action", "action": {}}, COLD)["code"] == "realtime"
# ---- idle shutdown: the lobby closes, the match is freed, the process stops after its idle time
call(W, {"op": "leave"}, COLD)
until(lambda: servers(COLD) == [] and not any(x["package"] == COLD for x in servers()["servers"] if x["kind"] == "dedicated"), "idle shutdown", 10)

# ---- warm on_lobby: the process starts when the lobby opens, and stays while it's open
ew.clear()
call(W, {"op": "host", "game": "race"}, RACE)
LID = ew.wait(lambda m: m["op"] == "lobby", "race lobby")["lobby"]["id"]
until(lambda: len(servers(RACE)) == 1, "warm on lobby")
assert servers(RACE)[0]["matches"] == []
time.sleep(3.2)
assert len(servers(RACE)) == 1, "an open lobby keeps its server warm past the idle time"
call(X, {"op": "join", "id": LID}, RACE)
call(X, {"op": "ready", "on": True}, RACE)
call(Y, {"op": "join", "id": LID, "spectate": True}, RACE)
ey.wait(lambda m: m["op"] == "lobby" and any(x["user"] == YID and x["spectator"] for x in m["lobby"]["members"]), "y watches")
for e in (ew, ex, ey): e.clear()
assert call(W, {"op": "start"}, RACE)["ok"]
SID = ew.wait(lambda m: m["op"] == "start", "start w")["session"]
assert ex.wait(lambda m: m["op"] == "start", "start x")["slot"] == 1
assert ey.wait(lambda m: m["op"] == "start", "start y")["slot"] is None
snap(ew, lambda m: m["full"], "w full"); snap(ex, lambda m: m["full"], "x full"); snap(ey, lambda m: m["full"], "y full")

# ---- hidden information: a snap addressed to one conn reaches only that player
snap(ew, lambda m: "secret" in m["d"], "w's secret")
time.sleep(0.5)
assert not any("secret" in m["d"] for m in ex.rt() if m["op"] == "rt_snap"), "x never sees slot 0's secret"
assert not any("secret" in m["d"] for m in ey.rt() if m["op"] == "rt_snap")
assert any(m["d"].get("spec") for m in ey.rt() if m["op"] == "rt_snap") and not any(m["d"].get("spec") for m in ex.rt() if m["op"] == "rt_snap")

# ---- conns: opaque, one per member
iw = ask(ew, RACE, SID, {"info": True}, lambda d: "conn" in d, "w info")
ix = ask(ex, RACE, SID, {"info": True}, lambda d: "conn" in d, "x info")
assert iw["slot"] == 0 and ix["slot"] == 1 and iw["conn"] != ix["conn"] and WID not in iw["conn"] and XID not in ix["conn"]

# ---- spectators can't send; a conn only sends for its own slot
ey.send(RACE, {"op": "rt_input", "session": SID, "seq": 1, "d": {"dx": 1}})
assert ey.wait(lambda m: m["op"] == "error", "watching", rt=True)["code"] == "watching"
ex.send(RACE, {"op": "rt_input", "session": SID, "slot": 0, "seq": 1, "d": {"dx": 1}})
assert ex.wait(lambda m: m["op"] == "error", "bad slot", rt=True)["code"] == "bad_slot"

# ---- inputs: latest wins (10 a second here), too big is dropped
for i in range(1, 9):
    ew.send(RACE, {"op": "rt_input", "session": SID, "seq": i, "d": {"dx": 0}})
time.sleep(0.4)
ew.send(RACE, {"op": "rt_input", "session": SID, "seq": 9, "d": {"pad": "x" * 3000}})
time.sleep(0.3)
got = ask(ew, RACE, SID, {"ask": "inputs"}, lambda d: "inputs" in d, "inputs")["inputs"]
assert got == [1, 8], got
# a server snap over 16 KB is dropped (and noted for admins); messages still flow
ew.clear()
ask(ew, RACE, SID, {"big": True}, lambda d: d.get("after_big"), "after big")
assert not any("big" in m["d"] for m in ew.rt() if m["op"] == "rt_snap")
assert any("over the 16 KB cap" in l for l in servers(RACE)[0]["stderr"])
# a server error goes to that player's game; a message to "all" reaches everyone
ew.send(RACE, {"op": "rt_send", "session": SID, "d": {"err": True}})
assert ew.wait(lambda m: m["op"] == "error", "server error", rt=True)["code"] == "nope"
ew.send(RACE, {"op": "rt_send", "session": SID, "d": {"echo": "hi"}})
for e in (ew, ex, ey):
    assert e.wait(lambda m: m["op"] == "rt_msg" and m["d"].get("echo") == "hi", "echo", rt=True)["d"]["from_slot"] == 0

# ---- status (the lobby's caps) and highlights (to spectators, as a lobby event)
ew.send(RACE, {"op": "rt_send", "session": SID, "d": {"status": "L" * 150, "fields": {f"k{i}": "v" * 60 for i in range(12)}}})
stl = ew.wait(lambda m: m["op"] == "lobby" and (m["lobby"].get("status") or {}).get("line", "").startswith("LLL"), "capped status")["lobby"]["status"]
assert len(stl["line"]) == 100 and len(stl["fields"]) == 8 and all(len(v) == 40 for v in stl["fields"].values()), stl
ew.send(RACE, {"op": "rt_send", "session": SID, "d": {"highlight": "caught"}})
hl = ey.wait(lambda m: m["op"] == "highlight", "highlight")
assert hl["kind"] == "caught" and hl["slot"] == 0 and hl["weight"] == 2 and hl["session"] == SID
time.sleep(0.3)
assert not any(m["op"] == "highlight" for m in ex.game()), "highlights go to spectators"

# ---- a second process when the first is full (one match per process here)
call(Z, {"op": "host", "game": "race"}, RACE)
ez.wait(lambda m: m["op"] == "lobby", "z lobby")
call(Z, {"op": "start"}, RACE)
ZS = ez.wait(lambda m: m["op"] == "start", "z start")["session"]
until(lambda: len(servers(RACE)) == 2, "second process")
assert sorted(len(x["matches"]) for x in servers(RACE)) == [1, 1]
call(Z, {"op": "leave"}, RACE)

# ---- away and back: same conn, nothing while away, a full snap first on return
ex.close()
time.sleep(1.0)
iw2 = ask(ew, RACE, SID, {"info": True}, lambda d: "conn" in d, "w still in")
ex.ev.clear(); ex.open()
fx = snap(ex, what="x back")
assert fx["full"] is True, "back from away: a full snap first"
ix2 = ask(ex, RACE, SID, {"info": True}, lambda d: "conn" in d, "x info again")
assert ix2["conn"] == ix["conn"] and "away" in ix2["leaves"] and len(ix2["joins"]) >= 2 and ix2["slot"] == 1, ix2

# ---- the spectator delay: players see snaps now, spectators 30 s later
call(W, {"op": "set_setting", "key": "delay_s", "value": 30}, RACE)
time.sleep(0.5)
t0 = time.time(); ey.clear(); ew.clear()
snap(ew, what="w keeps getting snaps")
time.sleep(2)
assert not [m for m in ey.rt() if m["op"] == "rt_snap"], "spectators wait for the delay"
late = snap(ey, what="delayed snap", timeout=40)
assert late["at"] - t0 >= 29, late["at"] - t0
call(W, {"op": "set_setting", "key": "delay_s", "value": 0}, RACE)

# ---- the end: outcome with stats and unlocks goes into leaderboards and achievements
ew.clear(); ex.clear()
for i in range(5):
    ew.send(RACE, {"op": "rt_input", "session": SID, "seq": 100 + i, "d": {"dx": 1}})
    time.sleep(0.15)
end = ew.wait(lambda m: m["op"] == "ended", "ended")
assert end["outcome"]["winners"] == [0] and end["session"] == SID
ex.wait(lambda m: m["op"] == "ended", "x ended")
ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["state"] == "ended", "lobby ended")
ach = ew.wait(lambda m: m["op"] == "achievement", "achievement")
assert ach["id"] == "speedy"
time.sleep(0.3)
assert not any(m["op"] == "achievement" and m["id"] == "first_win" for m in ew.game()), "only game-goal achievements from the server"
lb = ok(requests.get(f"{B}/api/games/stats/{RACE}/leaderboard", headers=H(X), params={"game": "race", "stat": "steps"}))
assert lb["rows"][0]["user"] == WID and lb["rows"][0]["value"] == 5 and lb["verified"], lb
wins = {r["user"]: r["value"] for r in ok(requests.get(f"{B}/api/games/stats/{RACE}/leaderboard", headers=H(X), params={"game": "race", "stat": "wins"}))["rows"]}
assert wins[WID] == 1 and wins[XID] == 0, wins

# ---- rematch: a new match; then flooding inputs gets a warning, then a kick
for e in (ew, ex, ey): e.clear()
call(X, {"op": "ready", "on": True}, RACE)
assert call(W, {"op": "rematch"}, RACE)["ok"]
SID2 = ex.wait(lambda m: m["op"] == "start", "rematch start")["session"]
assert SID2 != SID
snap(ex, lambda m: m["full"] and m["session"] == SID2, "x in the rematch")
for i in range(200):
    ex.send(RACE, {"op": "rt_input", "session": SID2, "seq": i, "d": {"dx": 0}})
assert ex.wait(lambda m: m["op"] == "error", "rate limited", rt=True)["code"] == "rate_limited"
ex.wait(lambda m: m["op"] == "kicked", "kicked")
lob = ew.wait(lambda m: m["op"] == "lobby" and not any(x["user"] == XID for x in m["lobby"]["members"]), "x out")["lobby"]
assert any("removed for sending too much" in l for l in servers(RACE)[0]["stderr"] + (servers(RACE)[1]["stderr"] if len(servers(RACE)) > 1 else []))
for t in (W, Y): call(t, {"op": "leave"}, RACE)

# ---- crash: the game ends aborted (nothing recorded); three crashes in 10 minutes stop the server
ew.clear()
call(W, {"op": "host", "game": "race"}, COLD)
ew.wait(lambda m: m["op"] == "lobby", "cold lobby")
for n in range(3):
    ew.clear()
    assert call(W, {"op": "start" if n == 0 else "rematch"}, COLD)["ok"], n
    cs = ew.wait(lambda m: m["op"] == "start", "start")["session"]
    snap(ew, what="crash game snap")
    ew.send(COLD, {"op": "rt_send", "session": cs, "d": {"crash": True}})
    en = ew.wait(lambda m: m["op"] == "ended", "aborted")
    assert en["outcome"] == {"aborted": "server_stopped"} and en["session"] == cs, en
    ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["state"] == "ended", "back to ended")
pk = next(p for p in servers()["packages"] if p["id"] == COLD)
assert pk["on"] is False and pk["last_crash"] and pk["crashes_recent"] == 3 and any("boom" in l for l in pk["crash_stderr"]), pk
r = call(W, {"op": "rematch"}, COLD)
assert r["code"] == "server_off", r
assert not ok(requests.get(f"{B}/api/games/stats/{COLD}/leaderboard", headers=H(W), params={"game": "race", "stat": "wins"}))["rows"], "aborted games record nothing"
assert requests.post(f"{B}/api/games/servers/{COLD}", headers=H(W), json={"on": True}).status_code == 403
ok(requests.post(f"{B}/api/games/servers/{COLD}", headers=H(A), json={"on": True}))
ew.clear()
assert call(W, {"op": "rematch"}, COLD)["ok"]
snap(ew, what="running again")
# an admin's switch stops it (the game ends) until it's on again
ok(requests.post(f"{B}/api/games/servers/{COLD}", headers=H(A), json={"on": False}))
assert ew.wait(lambda m: m["op"] == "ended", "stopped by an admin")["outcome"] == {"aborted": "server_stopped"}
assert next(p for p in servers()["packages"] if p["id"] == COLD)["on"] is False
ok(requests.post(f"{B}/api/games/servers/{COLD}", headers=H(A), json={"on": True}))
call(W, {"op": "leave"}, COLD)

# ---- the pre-game world: a match as the lobby opens, Start sends begin, Rematch begins again
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "host", "game": "race"}, WORLD)
WL = ew.wait(lambda m: m["op"] == "lobby", "world lobby")["lobby"]["id"]
pre = snap(ew, lambda m: m["d"]["phase"] == "lobby", "world snap")
WS = pre["session"]
call(Z, {"op": "join", "id": WL}, WORLD)
snap(ez, lambda m: m["d"]["phase"] == "lobby" and m["full"], "z in the world")
assert ask(ez, WORLD, WS, {"info": True}, lambda d: "conn" in d, "z info")["slot"] == 1
call(Z, {"op": "ready", "on": True}, WORLD)
assert call(W, {"op": "start"}, WORLD)["ok"]
sw = ew.wait(lambda m: m["op"] == "start", "world start")
assert sw["session"] == WS, "Start begins the world's match"
snap(ew, lambda m: m["d"]["phase"] == "play", "playing")
# ---- join in progress: a free slot is taken mid-match (join with that slot)
call(Y, {"op": "join", "id": WL}, WORLD)
sy = ey.wait(lambda m: m["op"] == "start", "late start")
assert sy["slot"] == 2 and sy["session"] == WS, sy
snap(ey, lambda m: m["full"], "late joiner's full snap")
assert ask(ey, WORLD, WS, {"info": True}, lambda d: "conn" in d, "y info")["slot"] == 2
assert len([m for m in ey.game() if m["op"] == "start"]) == 1, "one start"
for i in range(5):
    ey.send(WORLD, {"op": "rt_input", "session": WS, "seq": i, "d": {"dx": 1}})
    time.sleep(0.15)
assert ew.wait(lambda m: m["op"] == "ended", "world ended")["outcome"]["winners"] == [2]
ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["state"] == "ended", "world lobby ended")
wins = {r["user"]: r["value"] for r in ok(requests.get(f"{B}/api/games/stats/{WORLD}/leaderboard", headers=H(W), params={"game": "race", "stat": "wins"}))["rows"]}
assert wins.get(YID) == 1, "the late joiner's win counts"
snap(ew, lambda m: m["d"]["phase"] == "lobby", "back to the world")
call(Y, {"op": "ready", "on": True}, WORLD); call(Z, {"op": "ready", "on": True}, WORLD)
ew.clear()
assert call(W, {"op": "rematch"}, WORLD)["ok"]
assert ew.wait(lambda m: m["op"] == "start", "world rematch")["session"] == WS, "Rematch begins the same world again"
snap(ew, lambda m: m["d"]["phase"] == "play", "playing again")
for t in (W, Y, Z): call(t, {"op": "leave"}, WORLD)
until(lambda: not any(x["matches"] for x in servers(WORLD)), "world closed with the lobby")

# ==== section 10: one package with a referee (server) and a dedicated server (server.dedicated)
MUD, TIMED = "rt.mud", "rt.timed"
mm = manifest(MUD)
race = mm["games"][0]
race.update({"slots": {"min": 1, "max": 8}, "competitive": False, "voice": {"in_game": "team"},
             "teams": {"size": {"min": 1, "max": 2}, "count": {"min": 2, "max": 4},
                       "roles": [{"id": "driver", "name": "Driver", "required": True, "bot": True}, {"id": "codriver", "name": "Co-driver"}]}})
mm["games"].append({"id": "rally", "name": "Rally", "slots": {"min": 1, "max": 2}, "kids_ok": True, "options": [], "server": "referee"})
ded = mm["server"]; ded.pop("type")
ded.update({"rt": {"input_hz": 60, "snap_hz": 60}, "warm": "on_start", "want_data": True})
mm["server"] = {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}, "dedicated": ded}
F2 = dict(FILES, **{"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read()})
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(mm, F2)))
tm = manifest(TIMED, warm="on_start"); tm["server"]["max_minutes"] = 1
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(tm, FILES)))
pk = next(p for p in servers()["packages"] if p["id"] == MUD)
assert pk["referee"] and pk["dedicated"], pk
# the referee game still runs on the referee
call(W, {"op": "host", "game": "rally"}, MUD)
ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["game"] == "rally", "rally lobby")
assert call(W, {"op": "start"}, MUD)["ok"]
assert ew.wait(lambda m: m["op"] == "view", "a referee view")["view"]["game"] == "ttt"
call(W, {"op": "leave"}, MUD)

# ---- teams in a real-time game: create, join and start carry them
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "host", "game": "race"}, MUD)
ML = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["game"] == "race", "race lobby")["lobby"]
assert ML["settings"]["team_voice"] is True and ML["voice"]["in_game"] == "team"
ML = ML["id"]
call(X, {"op": "join", "id": ML}, MUD); call(X, {"op": "ready", "on": True}, MUD)
ex.wait(lambda m: m["op"] == "lobby" and len(m["lobby"]["members"]) == 2, "x in the race lobby")
r = call(W, {"op": "start"}, MUD)
assert r["code"] == "not_enough", "two teams at least"
call(Y, {"op": "join", "id": ML}, MUD)
assert call(Y, {"op": "pick_team", "team": 1, "role": "driver"}, MUD)["ok"]
call(Y, {"op": "ready", "on": True}, MUD)
call(Z, {"op": "join", "id": ML, "spectate": True}, MUD)
ez.wait(lambda m: m["op"] == "lobby" and any(x["user"] == ZID and x["spectator"] for x in m["lobby"]["members"]), "z watches the race")
for e in (ew, ex, ey, ez): e.clear()
assert call(W, {"op": "start"}, MUD)["ok"]
st = ex.wait(lambda m: m["op"] == "start", "x race start")
MS = st["session"]
assert st["team"] == 0 and st["role"] == "codriver" and [(t["user"], t["role"]) for t in st["teammates"]] == [(WID, "driver")], st
assert st["rt"] == {"input_hz": 60, "snap_hz": 60}
assert ey.wait(lambda m: m["op"] == "start", "y")["teammates"] == []
snap(ew, lambda m: m["full"], "w race snap"); snap(ex, lambda m: m["full"], "x"); snap(ey, lambda m: m["full"], "y")
info = ask(ex, MUD, MS, {"info": True}, lambda d: "create" in d, "x race info")
assert info["create"]["teams"] == [{"index": 0, "slots": [0, 1]}, {"index": 1, "slots": [2]}], info["create"]
assert [(x["slot"], x["team"], x["role"]) for x in info["create"]["slots"]] == [(0, 0, "driver"), (1, 0, "codriver"), (2, 1, "driver")]
assert info["teams"][-1] == [0, "codriver"], info["teams"]

# ---- binary frames: latest wins per stream, at most 60 a second (plus a short burst) in all
t0 = time.time(); n = 0
while time.time() - t0 < 1.0:
    for stream in (0, 1):
        ex.send_bin(MS, b"s%d:%d" % (stream, n), stream=stream, seq=n)
    n += 1
    time.sleep(0.008)
time.sleep(0.3)
ex.send_bin(MS, b"ask", reliable=True)
f = ex.wait_bin(lambda f: f["flags"] & 1 and f["p"].startswith(b"{"), "binary answer")
got = json.loads(f["p"])
total = sum(len(v) for v in got["bin"].values())
assert 2 * n > 150 and total <= 75, (n, total)
for stream in ("0", "1"):
    assert got["last"][stream] == "s%s:%d" % (stream, n - 1), ("latest wins", got["last"])
    assert got["bin"][stream] == sorted(got["bin"][stream]), "in order"
assert f["hash"] == fnv(MS) and f["from"] == 255 and f["ver"] == 1
assert not any(m["op"] == "error" and m["code"] == "rate_limited" for m in ex.rt()), "two streams at 60 a second isn't abuse"
# reliable: 10 a second, then rt_rate; a binary payload over 1200 bytes is too_big
time.sleep(1.1)
for i in range(15):
    ex.send_bin(MS, b"noop", reliable=True)
assert ex.wait(lambda m: m["op"] == "error" and m["code"] == "rt_rate", "rt_rate", rt=True)
time.sleep(1.1)
ex.send_bin(MS, b"x" * 1300, reliable=True)
assert ex.wait(lambda m: m["op"] == "error" and m["code"] == "too_big", "too_big", rt=True)
# a frame for another session is ignored
ex.send_bin("not-this-one", b"echo:stale", reliable=True, stream=5)
# binary snaps on stream 2: players and spectators get their own
ew.send_bin(MS, b"snaps", reliable=True)
fw = ew.wait_bin(lambda f: f["stream"] == 2 and f["p"].startswith(b"P"), "binary snap")
assert fw["flags"] == 0 and fw["from"] == 255 and fw["hash"] == fnv(MS) and fw["tick"] > 0
assert ez.wait_bin(lambda f: f["stream"] == 2, "spectator binary snap")["p"].startswith(b"S")
time.sleep(0.3)
assert not any(f["p"].startswith(b"S") for f in ew.frames()) and not any(f["p"].startswith(b"P") for f in ez.frames())
# messages: reliable, from the sender's slot, on the sender's stream; to a team
ex.send_bin(MS, b"echo:hi", reliable=True, stream=5)
for e in (ew, ex, ey, ez):
    fe = e.wait_bin(lambda f: f["p"] == b"echo:hi", "echo")
    assert fe["flags"] == 1 and fe["from"] == 1 and fe["stream"] == 5, fe
assert not any(f["p"] == b"echo:stale" for f in ew.frames())
ex.send_bin(MS, b"team", reliable=True)
ew.wait_bin(lambda f: f["p"] == b"team-hello", "teammate hears the team")
time.sleep(0.3)
assert not any(f["p"] == b"team-hello" for f in ey.frames()), "the other team doesn't"
ew.send_bin(MS, b"full", reliable=True)
ff = ew.wait_bin(lambda f: f["p"] == b"FULL", "full binary snap")
assert ff["flags"] == 2 and ff["stream"] == 1 and ff["tick"] == 77
ew.send_bin(MS, b"big", reliable=True)
ew.wait_bin(lambda f: f["p"] == b"after_big", "after big")
assert not any(len(f["p"]) >= 20000 for f in ew.frames())
assert any("over the 16 KB cap" in l for x in servers(MUD) for l in x["stderr"])

# ---- standings (at most one a second), log lines for staff
ew.send_bin(MS, b"standings", reliable=True)
sd = ez.wait(lambda m: m["op"] == "standings", "standings")
assert sd["session"] == MS and sd["rows"][0] == {"team": 0, "pos": 1, "time_ms": 312004, "name": "x" * 40}, sd
time.sleep(0.5)
assert len([m for m in ew.game() if m["op"] == "standings"]) == 1, "one a second"
ew.send_bin(MS, b"log:the race is on", reliable=True)
until(lambda: any(l["text"] == "the race is on" and l["level"] == "warn" and l["match"] == MS for l in ok(requests.get(f"{B}/api/games/servers/{MUD}/logs", headers=H(A)))["lines"]), "a log line")
assert requests.get(f"{B}/api/games/servers/{MUD}/logs", headers=H(W)).status_code == 403

# ---- blobs the game's server shares (by kind here), with their bytes (want_data)
def put(t, kind, data):
    return call(t, {"op": "blob_put", "session": MS, "kind": kind, "data": base64.b64encode(data).decode()}, MUD)
for e in (ew, ex, ey, ez): e.ev.clear()
assert put(W, "team", b"pace notes")["ok"]
bt = ex.wait(lambda m: m["op"] == "blob" and m["share"] == "team", "teammate's blob")
time.sleep(0.3)
assert not any(m["op"] == "blob" for m in ey.game()), "not the other team"
assert call(Y, {"op": "blob_get", "id": bt["id"]}, MUD)["code"] == "not_allowed"
call(X, {"op": "blob_get", "id": bt["id"]}, MUD)
assert base64.b64decode(ex.wait(lambda m: m["op"] == "blob_data", "read")["data"]) == b"pace notes"
assert put(Y, "all", b"ghost")["ok"]
ez.wait(lambda m: m["op"] == "blob" and m["kind"] == "all", "spectators too")
info = ask(ew, MUD, MS, {"info": True}, lambda d: d.get("blobs") and len(d["blobs"]) == 2, "server heard")
assert [(b["kind"], b["slot"], b["data"]) for b in info["blobs"]] == [("team", 0, True), ("all", 2, True)], info["blobs"]

# ---- no network for the game's server when this system allows it
sv = servers()
assert "network_blocked" in sv and all("network_blocked" in x for x in sv["servers"])
blocked = servers(MUD)[0]["network_blocked"]
ew.send_bin(MS, b"net", reliable=True)
nf = ew.wait_bin(lambda f: f["p"].startswith(b"net:"), "net answer")
assert nf["p"] == (b"net:blocked" if blocked else b"net:open"), (nf["p"], blocked)
print("network blocked here:", blocked)

# ---- the server flags a player: the host hears the first time, the second time they're out
ey.send_bin(MS, b"kick", reliable=True)
nt = ew.wait(lambda m: m["op"] == "notice" and m["code"] == "server_flag", "host warned")
assert nt["user"] == YID and "impossible_speed" in nt["text"]
time.sleep(0.3)
assert not any(m["op"] == "kicked" for m in ey.game())
ey.send_bin(MS, b"kick", reliable=True)
assert "impossible_speed" in ey.wait(lambda m: m["op"] == "kicked", "removed")["reason"]

# ---- the host's stop: the server ends it; one that doesn't is closed 10 s later
assert call(X, {"op": "stop"}, MUD)["code"] == "not_host"
assert call(W, {"op": "stop"}, MUD)["ok"]
en = ex.wait(lambda m: m["op"] == "ended", "stopped")
assert en["outcome"]["reason"] == "stopped" and en["outcome"]["by"].startswith("c") and WID not in en["outcome"]["by"], en
call(Y, {"op": "join", "id": ML}, MUD)
call(Y, {"op": "pick_team", "team": 1, "role": "driver"}, MUD)
for t in (X, Y): call(t, {"op": "ready", "on": True}, MUD)
for e in (ew, ex, ey, ez): e.clear()
assert call(W, {"op": "rematch"}, MUD)["ok"]
MS2 = ew.wait(lambda m: m["op"] == "start", "rematch")["session"]
snap(ew, lambda m: m["full"] and m["session"] == MS2, "rematch snap")
ew.send_bin(MS2, b"ignore_stop", reliable=True)
time.sleep(0.3)
t0 = time.time()
assert call(W, {"op": "stop"}, MUD)["ok"]
ew.wait(lambda m: m["op"] == "notice" and m["code"] == "stopping", "told it's stopping")
en = ew.wait(lambda m: m["op"] == "ended", "closed after 10 s", timeout=14)
assert en["outcome"] == {"aborted": "stopped"} and time.time() - t0 >= 9.5, (en, time.time() - t0)
assert call(W, {"op": "stop"}, MUD)["code"] == "not_playing"

# ---- spectators get binary frames after the delay too
call(W, {"op": "set_setting", "key": "delay_s", "value": 30}, MUD)
for t in (X, Y): call(t, {"op": "ready", "on": True}, MUD)
assert call(W, {"op": "rematch"}, MUD)["ok"]
MS3 = ew.wait(lambda m: m["op"] == "start" and m["session"] not in (MS, MS2), "third race")["session"]
snap(ew, lambda m: m["full"] and m["session"] == MS3, "third race snap")
for e in (ew, ez): e.clear()
t0 = time.time()
ew.send_bin(MS3, b"snaps", reliable=True)
ew.wait_bin(lambda f: f["stream"] == 2, "player binary snap now")
time.sleep(2)
assert not ez.frames(), "spectators wait"
late = ez.wait_bin(lambda f: f["stream"] == 2, "delayed binary snap", timeout=40)
assert late["at"] - t0 >= 29 and late["p"].startswith(b"S"), late["at"] - t0
for t in (W, X, Y, Z): call(t, {"op": "leave"}, MUD)

# ---- max_minutes: stop at the limit (LLAMBLE_GAME_MINUTE_MS shortens a minute here)
if True:
    ew.clear()
    call(W, {"op": "host", "game": "race"}, TIMED)
    ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["package"] == TIMED, "timed lobby")
    t0 = time.time()
    assert call(W, {"op": "start"}, TIMED)["ok"]
    en = ew.wait(lambda m: m["op"] == "ended", "time's up", timeout=20)
    assert en["outcome"]["reason"] == "stopped" and en["outcome"]["by"] is None and time.time() - t0 < 15, en
    call(W, {"op": "leave"}, TIMED)
print("ok")
