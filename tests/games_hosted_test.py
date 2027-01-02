# Player-hosted games (games/hosting.rs, games/hostlink.rs): the admin's hosting switch and a
# server narrowing it (never widening), the library saying where each game runs ("Needs a
# dedicated server, not available on this Llamble yet", admin exceptions), lobbies refused for
# games that can't run anywhere here, the host picked from people on an app that can host, the
# host's app running the game's server (its lines over the gateway; nothing runs here), the
# server build's address reading only the server build, players reaching the match through the
# relay (inputs in, snaps out), direct links offered by the rules (members direct; strangers,
# "Always use the relay", relay only, spectators and apps that can't link: relayed), a direct
# link skipping the relay and falling back mid-match (the server sends a full snap again),
# results marked "hosted by a player" (not ranked; achievements off when the studio says so),
# tournaments needing a Llamble-run server, a player leaving vs the hosting moving: a host who
# leaves a 2-player game forfeits it (recorded, no new host), a host who disconnects keeps their
# seat for the reconnect window (the match goes on on their PC when they're back; past it, their
# forfeit), a host leaving a 3-player game (their seat is out, the hosting moves with the state,
# the others play on), a coordinated game, and a stranger joining a Llamble-run game exactly as
# before. Then the demo (tests/hosted_demo.cjs): the real host agent from the desktop app, one
# player direct and one through the relay.
# Needs LLAMBLE_GAME_HOST_PLATFORMS=linux-x64, LLAMBLE_GAME_TEST_NETWORK=1, LLAMBLE_GAME_GRACE_MS=3000, LLAMBLE_GAME_FORFEIT_MS=1500
# and LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets them).
import json, os, subprocess, sys, threading, time, requests
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None
def until(pred, what, timeout=8):
    end = time.time() + timeout
    while time.time() < end:
        v = pred()
        if v: return v
        time.sleep(0.05)
    raise AssertionError("timed out waiting for " + what)

def rt_manifest(pid, hosting=None, handoff=False, ach_ph=True, max_slots=2):
    g = {"id": "race", "name": "Dot race", "slots": {"min": 2, "max": max_slots}, "kids_ok": True, "bots": {"fill": False},
         "spectate": {"allowed": True, "modes": ["feed", "follow", "free"]}, "competitive": True, "server": "dedicated",
         "stats": [{"id": "steps", "name": "Steps", "kind": "sum"}],
         "achievements": [{"id": "speedy", "name": "Speedy", "goal": "game"}]}
    if hosting: g["hosting"] = hosting
    if handoff: g["handoff"] = True
    if not ach_ph: g["achievements_player_hosted"] = False
    return {"id": pid, "name": "Dots " + pid, "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "games": [g],
            "client": {"web": "client/web/index.html"},
            "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"},
                       "rt": {"input_hz": 10, "snap_hz": 15}, "matches_per_process": 4, "warm": "on_start", "idle_shutdown_s": 10}}
RT_FILES = {"server/linux/dot-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
REF_MANIFEST = {"id": "ph.ttt", "name": "Hosted ttt", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
                "hosting": ["dedicated", "player_hosted"],
                "games": [{"id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2}, "kids_ok": True, "server": "referee", "options": []}],
                "client": {"web": "client/web/index.html"},
                "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}
COORD_MANIFEST = {"id": "co.duel", "name": "Duel", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
                  "games": [{"id": "duel", "name": "Duel", "slots": {"min": 2, "max": 2}, "kids_ok": True, "server": "coordinated", "options": []}],
                  "client": {"web": "client/web/index.html"},
                  "server": {"type": "coordinated", "protocol": "llamble-coord/1"}}
REF_FILES = {"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}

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
PH, PH2, PH3, DED, DEMO = "ph.race", "ph.nohand", "ph.three", "ded.race", "demo.race"
for pid, m in ((PH, rt_manifest(PH, ["dedicated", "player_hosted"], handoff=True, ach_ph=False)), (PH2, rt_manifest(PH2, ["player_hosted", "dedicated"])), (DED, rt_manifest(DED)),
               (PH3, rt_manifest(PH3, ["player_hosted"], handoff=True, max_slots=3)), (DEMO, rt_manifest(DEMO, ["player_hosted"], max_slots=3))):
    ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, RT_FILES)))
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(REF_MANIFEST, REF_FILES)))
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(COORD_MANIFEST, {"client/web/index.html": b"<!doctype html>"})))

def admin(**kw):
    return ok(requests.put(B + "/api/games/admin", headers=H(A), json=kw))
def call(t, msg, pkg):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": pkg, "msg": msg}))
def library():
    return {p["id"]: {g["id"]: g["hosting"] for g in p["games"]} for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"]}
def servers():
    return ok(requests.get(B + "/api/games/servers", headers=H(A)))["servers"]

class Ear:
    """A signed-in app on the gateway (keeps GAME, GAME_RT, GAME_HOST and GAME_LINK events)."""
    def __init__(self, t):
        self.t = t; self.ev = []; self.alive = True
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t)
        self.ws.recv()
        threading.Thread(target=self.loop, daemon=True).start()
    def loop(self):
        while self.alive:
            try:
                raw = self.ws.recv()
                if isinstance(raw, bytes): continue
                m = json.loads(raw)
            except Exception:
                return
            if m.get("t") in ("GAME", "GAME_RT", "GAME_HOST", "GAME_LINK"):
                m["at"] = time.time(); self.ev.append(m); self.on(m)
    def on(self, m): pass
    def gw(self, op, **d):
        self.ws.send(json.dumps(dict(op=op, **d)))
    def close(self):
        self.alive = False
        try: self.ws.close()
        except Exception: pass
    def of(self, t): return [e["d"] if t != "GAME" else e["d"]["msg"] for e in list(self.ev) if e["t"] == t]
    def wait(self, t, pred, what, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for m in self.of(t):
                if pred(m): return m
            time.sleep(0.03)
        raise AssertionError(f"timed out waiting for {what}: {self.of(t)[-3:]}")
    def clear(self): self.ev.clear()
    def rt(self, pkg, msg): self.gw("game_rt", package=pkg, msg=msg)

class Host(Ear):
    """The desktop app hosting: it says it can host, then runs the server it's told to start
    (here: straight from the test folder; the demo covers the real download and checks) and
    passes its lines both ways over the gateway."""
    def __init__(self, t, platform="linux-x64", host=True):
        self.procs = {}; self.starts = []
        super().__init__(t)
        self.gw("game_host_ready", platform=platform, host=host, direct=True, candidates=["127.0.0.1:47001"])
    def on(self, m):
        if m["t"] != "GAME_HOST": return
        d = m["d"]
        if d["op"] == "start":
            self.starts.append(d)
            script = "fake_rt_server.py" if d["kind"] == "rt" else "fake_referee.py"
            p = subprocess.Popen([sys.executable, os.path.join(HERE, script)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1)
            self.procs[d["proc"]] = p
            def pump(n=d["proc"], p=p):
                for line in p.stdout:
                    try: self.gw("game_host_line", proc=n, line=line.strip())
                    except Exception: return
                try: self.gw("game_host_exit", proc=n)
                except Exception: pass
            threading.Thread(target=pump, daemon=True).start()
        elif d["op"] == "line":
            p = self.procs.get(d["proc"])
            if p:
                try: p.stdin.write(d["line"] + "\n"); p.stdin.flush()
                except Exception: pass
        elif d["op"] == "stop":
            p = self.procs.pop(d["proc"], None)
            if p: p.kill()
    def kill_all(self):
        for p in self.procs.values(): p.kill()
        self.procs.clear()

def snap(e, pred=lambda m: True, what="snap", timeout=8):
    return e.wait("GAME_RT", lambda m: m["msg"]["op"] == "rt_snap" and pred(m["msg"]), what, timeout)["msg"]
def ask(e, pkg, sid, d, pred, what):
    e.rt(pkg, {"op": "rt_send", "session": sid, "d": d})
    return e.wait("GAME_RT", lambda m: m["msg"]["op"] == "rt_msg" and pred(m["msg"]["d"]), what)["msg"]["d"]
def lobby_of(e):
    return [m["lobby"] for m in e.of("GAME") if m["op"] == "lobby"][-1]

# ---- the admin switch: llamble (as before) | players | both; only people who may turn games on
a = ok(requests.get(B + "/api/games/admin", headers=H(A)))
assert a["hosting"] == "llamble" and a["relay_only"] is False and a["hosting_exceptions"] == [], a
assert requests.put(B + "/api/games/admin", headers=H(A), json={"hosting": "sometimes"}).status_code == 400
assert requests.put(B + "/api/games/admin", headers=H(W), json={"hosting": "players"}).status_code == 403
assert ok(requests.get(B + "/api/games/hosting", headers=H(W)))["instance"]["mode"] == "llamble"

# ---- a server narrows it, never widens it
G = lambda: ok(requests.get(f"{B}/api/games/hosting/guild/{gid}", headers=H(A)))
PG = lambda **kw: requests.put(f"{B}/api/games/hosting/guild/{gid}", headers=H(A), json=kw)
assert G()["choices"] == ["llamble"] and G()["effective"]["mode"] == "llamble"
assert PG(mode="players").status_code == 400, "wider than the Llamble's"
assert PG(mode="both").status_code == 400
assert requests.get(f"{B}/api/games/hosting/guild/{gid}", headers=H(W)).status_code == 403, "server admins only"
admin(hosting="both")
assert G()["choices"] == ["llamble", "players", "both"]
assert ok(PG(mode="players"))["effective"]["mode"] == "players"
admin(hosting="llamble")
assert G()["effective"]["mode"] == "llamble", "the server's 'players' is wider than the Llamble's now: the Llamble's wins"
ok(PG(mode=None, relay_only=True))
assert G()["effective"] == {"mode": "llamble", "relay_only": True}, "a server can turn relay only on"
admin(relay_only=True); ok(PG(mode=None, relay_only=False))
assert G()["effective"]["relay_only"] is True, "...but never off when the Llamble has it on"
admin(relay_only=False)

# ---- the library: where each game runs here
lib = library()
assert lib[DED]["race"]["how"] == "llamble" and lib[PH]["race"]["how"] == "llamble"
admin(hosting="players")
lib = library()
assert lib[DED]["race"]["how"] == "unavailable" and lib[DED]["race"]["text"] == "Needs a dedicated server, not available on this Llamble yet", lib[DED]
assert [o["id"] for o in lib[DED]["race"]["options"]] == ["exception", "sister", "studio", "hosted"]
assert lib[PH]["race"]["how"] == "player" and lib["ph.ttt"]["ttt"]["how"] == "player"
assert call(W, {"op": "host", "game": "race"}, DED)["code"] == "needs_dedicated", "nothing can run it here"
admin(hosting_exceptions=[DED])
assert library()[DED]["race"]["how"] == "llamble", "an admin's exception"
admin(hosting="both", hosting_exceptions=[])
assert library()[PH]["race"]["how"] == "either" and library()[DED]["race"]["how"] == "llamble"
admin(hosting="players")

# ---- players host: nobody here can host yet
ew, ex, ey, ez = Ear(W), Ear(X), Ear(Y), Ear(Z)
assert call(W, {"op": "host", "game": "race"}, PH)["ok"]
LID = ew.wait("GAME", lambda m: m["op"] == "lobby" and m["lobby"].get("id"), "lobby")["lobby"]["id"]
time.sleep(0.5)
assert not [x for x in servers() if x["package"] == PH], "nothing warms up here when players host"
call(X, {"op": "join", "id": LID}, PH); call(X, {"op": "ready", "on": True}, PH)
r = call(W, {"op": "start"}, PH)
assert r["code"] == "no_host" and "Windows app" in r["message"], r

# ---- W's app can host: the match runs on W's PC; this Llamble runs nothing
hw = Host(W)
time.sleep(0.3)
assert call(W, {"op": "start"}, PH)["ok"]
st = until(lambda: hw.starts and hw.starts[-1], "the host's app is told to start the server")
assert st["kind"] == "rt" and st["package"] == PH and st["platform"] == "linux-x64" and st["ticket"] is None, st
SID = ew.wait("GAME", lambda m: m["op"] == "start", "start w")["session"]
assert ex.wait("GAME", lambda m: m["op"] == "start", "start x")["slot"] == 1
sv = [x for x in servers() if x["package"] == PH]
assert len(sv) == 1 and sv[0]["kind"] == "player_hosted" and sv[0]["host"] == WID and sv[0]["pid"] is None, sv
L = until(lambda: lobby_of(ew)["hosting"]["by"] == "player" and lobby_of(ew), "lobby marked hosted by a player")
assert L["hosting"]["host"] == WID and L["hosting"]["kind"] == "player_hosted"
# the server build's address reads the server build, nothing else
base = st["base"]
assert requests.get(B + base + "server/linux/dot-server").content == RT_FILES["server/linux/dot-server"]
assert requests.get(B + base + "client/web/index.html").status_code == 404
assert requests.get(B + base + "llamble-game.json").status_code == 200

# ---- the relay: X (no app that can link) plays through this Llamble
snap(ex, lambda m: m["full"], "x's full snap, relayed")
xl = ex.wait("GAME_LINK", lambda m: m["op"] == "use", "x told it's relayed")
assert xl["link"] == "relay" and xl["reason"] == "app", xl
ex.rt(PH, {"op": "rt_input", "session": SID, "seq": 1, "d": {"dx": 1}})
assert 1 in ask(ex, PH, SID, {"ask": "inputs"}, lambda d: "inputs" in d, "x's input reached the host's server")["inputs"]
# the host's own app: offered a direct link on this PC
wo = ew.wait("GAME_LINK", lambda m: m["op"] == "offer", "w offered its own server")
assert wo["candidates"] == ["127.0.0.1:47001"] and wo["ticket"] is None
assert hw.wait("GAME_HOST", lambda d: d["op"] == "expect" and d["key"] == wo["key"], "the host expects w")

# ---- direct links follow the rules: X's desktop app now can link (a member: direct)
hx = Host(X, host=False)
call(W, {"op": "set_setting", "key": "delay_s", "value": 0}, PH)  # any lobby change re-checks the links
xo = ex.wait("GAME_LINK", lambda m: m["op"] == "offer", "x offered a direct link")
assert xo["candidates"] == ["127.0.0.1:47001"] and xo["match"] == SID
xexp = hw.wait("GAME_HOST", lambda d: d["op"] == "expect" and d["key"] == xo["key"], "host expects x")
XCONN = xexp["conn"]
# only the match's host may say a link is up
ex.gw("game_host_direct", match=SID, conn=XCONN, on=True)
time.sleep(0.3)
assert not any(m["op"] == "use" and m["link"] == "direct" for m in ex.of("GAME_LINK"))
hw.gw("game_host_direct", match=SID, conn=XCONN, on=True)
assert ex.wait("GAME_LINK", lambda m: m["op"] == "use" and m["link"] == "direct", "x goes direct")
assert hw.wait("GAME_HOST", lambda d: d["op"] == "direct_ok" and d["conn"] == XCONN, "the host may send to x now")
time.sleep(0.4); ex.clear(); time.sleep(0.6)
assert not [m for m in ex.of("GAME_RT") if m["msg"]["op"] == "rt_snap"], "a direct player gets nothing through the relay"
call(W, {"op": "set_setting", "key": "delay_s", "value": 0}, PH)
until(lambda: lobby_of(ew)["hosting"]["links"].get(XID, {}).get("link") == "direct", "lobby shows x direct", 4)
# the link drops mid-match: back on the relay, the same conn joins again (a full snap first)
ex.gw("game_link_lost", match=SID)
assert ex.wait("GAME_LINK", lambda m: m["op"] == "use" and m["link"] == "relay", "x back on the relay")
assert hw.wait("GAME_HOST", lambda d: d["op"] == "drop" and d["conn"] == XCONN, "the host drops x's link")
snap(ex, lambda m: m["full"], "full snap after falling back")
info = ask(ex, PH, SID, {"info": True}, lambda d: "joins" in d, "x info")
assert info["conn"] == XCONN and info["joins"] == [1, 1] and info["leaves"] == ["away"], info

# ---- strangers, "Always use the relay" and relay only
ok(requests.post(B + "/api/games/hosting/test-network", headers=H(A), json={"user": XID, "kind": "stranger"}))
call(W, {"op": "set_setting", "key": "delay_s", "value": 0}, PH)
assert ex.wait("GAME_LINK", lambda m: m["op"] == "use" and m.get("reason") == "stranger", "a stranger is relayed")
ok(requests.post(B + "/api/games/hosting/test-network", headers=H(A), json={"user": XID, "kind": "sister"}))
ok(requests.put(B + "/api/games/hosting/me", headers=H(X), json={"always_relay": True}))
assert ok(requests.get(B + "/api/games/hosting", headers=H(X)))["me"]["always_relay"] is True
call(W, {"op": "set_setting", "key": "delay_s", "value": 0}, PH)
assert ex.wait("GAME_LINK", lambda m: m["op"] == "use" and m.get("reason") == "your_setting", "always use the relay")
ok(requests.put(B + "/api/games/hosting/me", headers=H(X), json={"always_relay": False}))
call(W, {"op": "set_setting", "key": "delay_s", "value": 0}, PH)
ex.wait("GAME_LINK", lambda m: m["op"] == "offer" and m["match"] == SID and m["key"] != xo["key"], "a sister guest is offered direct again")
admin(relay_only=True)
call(W, {"op": "set_setting", "key": "delay_s", "value": 0}, PH)
assert ex.wait("GAME_LINK", lambda m: m["op"] == "use" and m.get("reason") == "relay_only", "relay only")
admin(relay_only=False)
# spectators are always relayed (their delay is kept here)
call(Y, {"op": "join", "id": LID, "spectate": True}, PH)
assert ey.wait("GAME_LINK", lambda m: m["op"] == "use", "spectator")["reason"] in ("spectator", "app")

# ---- tournaments need a Llamble-run server
assert call(W, {"op": "tournament_create"}, PH)["code"] in ("needs_llamble", "playing")

# ---- results: "hosted by a player", not ranked; this game's achievements stay Llamble-run only
ex.clear()
ex.rt(PH, {"op": "rt_input", "session": SID, "seq": 5, "d": {"dx": 9}})
end = ex.wait("GAME", lambda m: m["op"] == "ended", "ended")
assert end["outcome"]["winners"] == [1]
stv = ex.wait("GAME", lambda m: m["op"] == "stats", "stats")
assert stv["verified"] is False and stv["hosted_by_player"] is True, stv
time.sleep(0.3)
assert not any(m["op"] == "achievement" for m in ex.of("GAME")), "the studio turned achievements off for player-hosted matches"
us = ok(requests.get(f"{B}/api/games/stats/{PH}/user/{XID}", headers=H(X)))["games"][0]
assert us["totals"]["wins"] == 1 and us["matches"][0]["hosted_by_player"] is True and us["matches"][0]["ranked"] is False, us["matches"]

# ---- a disconnect: the host's app goes away mid-match; their seat (and the match) waits for
# them, and the match goes on on their PC when they're back in the window (no new host)
hx.close()
hx = Host(X)  # X's app could host too: it must not take the match over
time.sleep(0.3)
for e in (ew, ex): e.clear()
assert call(W, {"op": "rematch"}, PH)["ok"]
SID2 = ex.wait("GAME", lambda m: m["op"] == "start", "rematch")["session"]
snap(ex, lambda m: m["full"], "rematch full")
assert len(hw.starts) == 1, "the same host's server keeps going for a rematch"
ex.rt(PH, {"op": "rt_input", "session": SID2, "seq": 1, "d": {"dx": 3}})
ex.rt(PH, {"op": "rt_send", "session": SID2, "d": {"checkpoint": True}})
time.sleep(0.6)
ex.clear()
hw.kill_all(); hw.close()
assert ex.wait("GAME", lambda m: m["op"] == "notice" and m.get("code") == "host_waiting", "waiting for the host")["text"].startswith("Waiting for wren")
time.sleep(0.5)
assert not hx.starts, "nobody else takes the match over during the window"
hw = Host(W)  # back within the window
assert ex.wait("GAME", lambda m: m["op"] == "notice" and m.get("code") == "host_changed", "w hosts again")["text"].startswith("wren")
assert hw.starts, "w's app started the server again"
info = ask(ex, PH, SID2, {"info": True}, lambda d: "resumed" in d, "x info")
assert info["resumed"] is True and info["phase"] == "play", info
snap(ex, lambda m: m["d"]["dots"].get("1") == 3, "the match carried on from the checkpoint")
assert until(lambda: lobby_of(ex)["hosting"].get("host") == WID, "lobby: w hosts")
ex.rt(PH, {"op": "rt_input", "session": SID2, "seq": 2, "d": {"dx": 5}})
assert ex.wait("GAME", lambda m: m["op"] == "ended", "ended")["outcome"]["winners"] == [1]
for x in (ew, ex, ey): call(x.t, {"op": "leave"}, PH)

# ---- a 2-player real-time game: the host leaves mid-match: their forfeit, no new host
for e in (ew, ex): e.clear()
assert call(X, {"op": "host", "game": "race"}, PH2)["ok"]
L2 = ex.wait("GAME", lambda m: m["op"] == "lobby" and m["lobby"].get("package") == PH2, "lobby 2")["lobby"]["id"]
r = call(W, {"op": "join", "id": L2}, PH2); assert r["ok"], r; call(W, {"op": "ready", "on": True}, PH2)
r = call(X, {"op": "start"}, PH2); assert r["ok"], r
snap(ew, lambda m: m["full"], "w plays on x's PC")
until(lambda: [x for x in servers() if x["package"] == PH2 and x["host"] == XID], "x hosts")
n_w = len(hw.starts)
call(X, {"op": "leave"}, PH2)
e2 = ew.wait("GAME", lambda m: m["op"] == "ended", "the game ends")
assert e2["outcome"]["reason"] == "forfeit" and e2["outcome"]["winners"] == [1] and e2["outcome"]["forfeit"] == 0, e2
until(lambda: not [x for x in servers() if x["package"] == PH2], "the old host's server stops")
assert len(hw.starts) == n_w, "no new host"
us = ok(requests.get(f"{B}/api/games/stats/{PH2}/user/{XID}", headers=H(X)))["games"][0]
assert us["matches"][0]["won"] is False and us["totals"]["games_played"] == 1, "the leaver's loss is recorded"
call(W, {"op": "leave"}, PH2)

# ---- 3 players: the host leaves; their seat is out, the hosting moves, the others play on
PH3 = "ph.three"
for e in (ew, ex, ey): e.clear()
hy = Host(Y)
time.sleep(0.3)
assert call(W, {"op": "host", "game": "race"}, PH3)["ok"]
L6 = ew.wait("GAME", lambda m: m["op"] == "lobby" and m["lobby"].get("package") == PH3, "3-player lobby")["lobby"]["id"]
for t in (X, Y):
    call(t, {"op": "join", "id": L6}, PH3); call(t, {"op": "ready", "on": True}, PH3)
r = call(W, {"op": "start"}, PH3); assert r["ok"], r
S6 = ex.wait("GAME", lambda m: m["op"] == "start", "x starts")["session"]
snap(ex, lambda m: m["full"], "x full")
ex.rt(PH3, {"op": "rt_input", "session": S6, "seq": 1, "d": {"dx": 2}})
time.sleep(0.4)
ex.clear()
call(W, {"op": "leave"}, PH3)
assert ex.wait("GAME", lambda m: m["op"] == "notice" and m.get("code") == "host_changed", "someone else hosts")
assert hx.starts or hy.starts, "the hosting moved"
info = ask(ex, PH3, S6, {"info": True}, lambda d: "resumed" in d, "x info on the new host")
assert info["resumed"] is True, info
snap(ex, lambda m: m["d"]["dots"].get("1") == 2, "the state carried over")
ex.rt(PH3, {"op": "rt_input", "session": S6, "seq": 2, "d": {"dx": 5}})
e6 = ex.wait("GAME", lambda m: m["op"] == "ended", "the others played on")
assert e6["outcome"]["winners"] == [1], e6
for t in (X, Y): call(t, {"op": "leave"}, PH3)
hy.close()

# ---- turn-based (checkers-style, 2 players): the host leaves mid-game: a forfeit, recorded, no reload
TTT = "ph.ttt"
def ttt_lobby():
    for e in (ew, ex): e.clear()
    assert call(W, {"op": "host", "game": "ttt"}, TTT)["ok"]
    lid = ew.wait("GAME", lambda m: m["op"] == "lobby" and m["lobby"].get("package") == TTT, "ttt lobby")["lobby"]["id"]
    call(X, {"op": "join", "id": lid}, TTT); call(X, {"op": "ready", "on": True}, TTT)
    r = call(W, {"op": "start"}, TTT); assert r["ok"], r
    ew.wait("GAME", lambda m: m["op"] == "view", "first view")
    assert call(W, {"op": "action", "action": {"type": "move", "cell": 4}}, TTT)["ok"]
    ex.wait("GAME", lambda m: m["op"] == "view" and m["view"]["state"]["cells"][4] == 0, "x sees the move")
    return lid
n_w, n_x = len(hw.starts), len(hx.starts)
ttt_lobby()
assert len(hw.starts) == n_w + 1 and hw.starts[-1]["kind"] == "referee", "the referee runs on w's PC"
assert not [x for x in servers() if x["kind"] == "referee" and x["package"] == TTT], "no referee runs here"
call(W, {"op": "leave"}, TTT)
end = ex.wait("GAME", lambda m: m["op"] == "ended", "forfeit")
assert end["outcome"]["winners"] == [1] and end["outcome"]["reason"] == "resigned", end
assert ex.wait("GAME", lambda m: m["op"] == "stats", "x's stats")["match"]["wins"] == 1
time.sleep(0.5)
assert len(hx.starts) == n_x and not any(m["op"] == "notice" and m.get("code") == "host_changed" for m in ex.of("GAME")), "no reload, no new host"
call(X, {"op": "leave"}, TTT)

# ---- turn-based: the host's app drops and comes back within the window: the game goes on
ttt_lobby()
ex.clear()
hw.kill_all(); hw.close()
assert ex.wait("GAME", lambda m: m["op"] == "notice" and m.get("code") == "host_waiting", "waiting for w")
time.sleep(0.5)
assert len(hx.starts) == n_x, "nobody else hosts during the window"
hw = Host(W)
assert hw.wait("GAME_HOST", lambda d: d["op"] == "start" and d["kind"] == "referee", "w's referee again")
v = ex.wait("GAME", lambda m: m["op"] == "view" and m["view"]["state"].get("loaded"), "reloaded from the shared save on w's PC")
assert v["view"]["state"]["cells"][4] == 0 and v["view"]["state"]["turn"] == 1, v["view"]["state"]
assert call(X, {"op": "action", "action": {"type": "move", "cell": 0}}, TTT)["ok"], "the game goes on"

# ---- ... and drops again without coming back: past the window it's their forfeit (no new host)
ex.clear()
hw.kill_all(); hw.close()
ex.wait("GAME", lambda m: m["op"] == "notice" and m.get("code") == "host_waiting", "waiting again")
end = ex.wait("GAME", lambda m: m["op"] == "ended", "forfeit after the window", timeout=10)
assert end["outcome"]["winners"] == [1] and end["outcome"]["reason"] == "forfeit", end
assert ex.wait("GAME", lambda m: m["op"] == "stats", "recorded")["hosted_by_player"] is True
assert len(hx.starts) == n_x, "no new host for a 2-player game"
for t in (W, X): call(t, {"op": "leave"}, TTT)
hx.close()
hw = Host(W)

# ---- a coordinated game (its own netcode): the host's game is the server, Llamble relays
CO = "co.duel"
for e in (ew, ex): e.clear()
assert call(W, {"op": "host", "game": "duel"}, CO)["ok"]
L5 = ew.wait("GAME", lambda m: m["op"] == "lobby" and m["lobby"].get("package") == CO, "duel lobby")["lobby"]["id"]
call(X, {"op": "join", "id": L5}, CO); call(X, {"op": "ready", "on": True}, CO)
r = call(W, {"op": "start"}, CO); assert r["ok"], r
sw = ew.wait("GAME", lambda m: m["op"] == "start", "w starts")
sx = ex.wait("GAME", lambda m: m["op"] == "start", "x starts")
assert sw["coord"]["role"] == "host" and sx["coord"]["role"] == "client" and sx["coord"]["host_slot"] == 0 and sx["coord"]["ticket"] is None, (sw, sx)
CSID = sx["session"]
assert not hw.starts or all(st["package"] != CO for st in hw.starts), "nothing to start: the host's game is the server"
cs = lambda e, to, d: e.gw("game_coord", package=CO, msg={"op": "coord_send", "session": CSID, "to": to, "d": d})
cs(ex, "host", {"hello": 1})
got = ew.wait("GAME_RT", lambda m: m["msg"]["op"] == "coord_recv", "the host gets x's message")["msg"]
assert got["from"] == 1 and got["d"] == {"hello": 1}, got
cs(ex, "all", {"sneaky": 1})  # players reach only the host
cs(ew, 1, {"state": 7})
got = ex.wait("GAME_RT", lambda m: m["msg"]["op"] == "coord_recv", "x gets the host's message")["msg"]
assert got["from"] == "host" and got["d"] == {"state": 7}
time.sleep(0.3)
assert not [m for m in ew.of("GAME_RT") if m["msg"].get("d") == {"sneaky": 1}]
assert call(X, {"op": "coord_ended", "session": CSID, "outcome": {"winners": [1]}}, CO)["code"] == "not_host"
assert call(W, {"op": "coord_ended", "session": CSID, "outcome": {"winners": [0], "reason": "ko"}}, CO)["ok"]
assert ew.wait("GAME", lambda m: m["op"] == "stats", "w's stats")["hosted_by_player"] is True
for t in (W, X): call(t, {"op": "leave"}, CO)
hw.close()

# ---- Llamble-run games are exactly as before: a stranger joins and plays through this Llamble
admin(hosting="llamble")
ok(requests.post(B + "/api/games/hosting/test-network", headers=H(A), json={"user": ZID, "kind": "stranger"}))
hz = Host(Z, host=False)
for e in (ex, ez): e.clear()
assert call(X, {"op": "host", "game": "race"}, DED)["ok"]
L4 = ex.wait("GAME", lambda m: m["op"] == "lobby" and m["lobby"].get("package") == DED, "ded lobby")["lobby"]["id"]
assert call(Z, {"op": "join", "id": L4}, DED)["ok"], "a stranger joins a Llamble-run game"
call(Z, {"op": "ready", "on": True}, DED)
assert call(X, {"op": "start"}, DED)["ok"]
SID4 = ez.wait("GAME", lambda m: m["op"] == "start", "z starts")["session"]
snap(ez, lambda m: m["full"], "z's snaps from this Llamble")
assert [x for x in servers() if x["package"] == DED and x["kind"] == "dedicated"], "the server runs here"
assert lobby_of(ez)["hosting"] == {"by": "llamble"}
ez.rt(DED, {"op": "rt_input", "session": SID4, "seq": 1, "d": {"dx": 9}})
assert ez.wait("GAME", lambda m: m["op"] == "stats", "z's stats")["verified"] is True
time.sleep(0.3)
assert not ez.of("GAME_LINK"), "no links for Llamble-run games"
for t in (X, Z): call(t, {"op": "leave"}, DED)
hz.close()
for e in (ew, ex, ey, ez): e.close()

# ---- the demo: the desktop app's real host agent, one player direct, one through the relay
admin(hosting="players", relay_only=False)
ok(requests.post(B + "/api/games/hosting/test-network", headers=H(A), json={"user": ZID, "kind": None}))
ok(requests.post(B + "/api/games/hosting/test-network", headers=H(A), json={"user": XID, "kind": None}))
ok(requests.put(B + "/api/games/hosting/me", headers=H(Y), json={"always_relay": True}))
# the desktop app trusts only the Store key built into it (security H1): the demo's agent is
# told to trust this test's fake Store too, the way the app's own tests do
demo_env = dict(os.environ, LLAMBLE_TRUST_STORE_KEY=fake_store.PUB)
demo = subprocess.run(["node", os.path.join(HERE, "hosted_demo.cjs"), B, json.dumps({"host": W, "direct": X, "relayed": Y, "package": DEMO, "admin": A})], capture_output=True, text=True, timeout=120, env=demo_env)
print(demo.stdout)
assert demo.returncode == 0, demo.stdout[-2000:] + demo.stderr[-2000:]
# ---- added only to be hosted: nothing of it is kept here; the host gets the server from the store
admin(hosting="llamble", relay_only=False)
OWN = "own.race"
fake_store.products["own-race"] = {"title": "Own Race", "package": OWN, "version": "1.0.0", "free": False, "min_seats": 1, "seats": 1, "server_part": True,
    "bytes": fake_store.signed_package(dict(rt_manifest(OWN, ["dedicated", "player_hosted"]),
        server=dict(rt_manifest(OWN)["server"], builds={"linux-x64": "server/linux/dot-server", "windows-x64": "server/windows/dot.exe"})),
        dict(RT_FILES, **{"server/windows/dot.exe": b"MZ"}))}
fake_store.next_account["email"] = "wren@example.com"
assert "Linked" in requests.get(ok(requests.post(B + "/api/games/account/link", headers=H(W), json={"server": B}))["url"]).text
fake_store.own("wren@example.com", "own-race", "OWN-1", kind="personal")
ok(requests.post(B + "/api/games/account/refresh", headers=H(W)))
ok(requests.post(B + "/api/games/store/install", headers=H(W), json={"slug": "own-race", "host": True}))
assert library()[OWN]
ew, hw = Ear(W), Host(W)
time.sleep(0.3)
assert call(W, {"op": "host", "game": "race"}, OWN)["ok"]
ew.wait("GAME", lambda m: m["op"] == "lobby" and m["lobby"].get("id"), "lobby")
call(W, {"op": "add_bot", "slot": 1}, OWN)
call(W, {"op": "set_option", "key": "x", "value": 1}, OWN)
X2 = Ear(X)
fake_store.next_account["email"] = "xena@example.com"
assert "Linked" in requests.get(ok(requests.post(B + "/api/games/account/link", headers=H(X), json={"server": B}))["url"]).text
fake_store.own("xena@example.com", "own-race", "OWN-2", kind="personal")
ok(requests.post(B + "/api/games/account/refresh", headers=H(X)))
LID = [m["lobby"] for m in ew.of("GAME") if m["op"] == "lobby"][-1]["id"]
call(X, {"op": "join", "id": LID}, OWN); call(X, {"op": "ready", "on": True}, OWN)
r = call(W, {"op": "start"}, OWN)
assert r["ok"], r
st = until(lambda: hw.starts and hw.starts[-1], "the host is told to start")
assert requests.get(B + st["base"] + "server/linux/dot-server").content == RT_FILES["server/linux/dot-server"]
assert requests.get(B + st["base"] + "llamble-game.json").status_code == 200
assert requests.get(B + st["base"] + "client/web/index.html").status_code == 404
sv = until(lambda: [x for x in servers() if x["package"] == OWN], "running")
assert sv[0]["kind"] == "player_hosted" and sv[0]["pid"] is None, sv
for e in (ew, X2): e.close()
hw.kill_all(); hw.close()

print("games_hosted_test: all good")
