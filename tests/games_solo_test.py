# A one-player game with nothing to run (hosting "none": no referee, no game server; Little Cat
# Big Scat shipped like this): the library says it plays here in every hosting mode (never
# "Needs a dedicated server"), its lobby's Start opens it straight away with no referee and no
# host, the game reports its own end ("game_ended", only its players), the host can stop it,
# "Play" again works (rematch), and "server": "none" said in the manifest works the same as no
# server at all. A two-player game with a referee and no server build still can't start
# (unchanged).
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets it).
import json, sys, threading, time, requests
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
W = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "wren", "password": "pass-word-123"}))["token"]
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text

WEB = {"client/web/index.html": b"<!doctype html>"}
def solo(pid, **extra):
    m = {"id": pid, "name": "Cat " + pid, "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
         "games": [{"id": "cat", "name": "Cat", "slots": {"min": 1, "max": 1}, "kids_ok": True, "options": []}],
         "client": {"web": "client/web/index.html"}}
    m.update(extra)
    return m
NOSRV, SAID = "solo.none", "solo.said"
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(solo(NOSRV), WEB)))
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(solo(SAID, server="none"), WEB)))
# before: a game naming a referee it doesn't ship still can't start (nothing changed for it)
BROKEN = solo("duo.broken")
BROKEN["games"][0].update({"slots": {"min": 1, "max": 2}, "server": "referee"})
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(BROKEN, WEB)))

class Ear:
    def __init__(self, t):
        self.ev = []; self.alive = True
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t)
        self.ws.recv()
        threading.Thread(target=self.loop, daemon=True).start()
    def loop(self):
        while self.alive:
            try:
                m = json.loads(self.ws.recv())
            except Exception:
                return
            if m.get("t") == "GAME": self.ev.append(m["d"]["msg"])
    def wait(self, pred, what, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for m in list(self.ev):
                if pred(m): return m
            time.sleep(0.03)
        raise AssertionError(f"timed out waiting for {what}: {self.ev[-3:]}")

def call(t, msg, pkg):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": pkg, "msg": msg}))
def library():
    return {p["id"]: p["games"][0]["hosting"] for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"]}

ear = Ear(W)
for mode in ("players", "both", "llamble"):
    ok(requests.put(B + "/api/games/admin", headers=H(A), json={"hosting": mode}))
    lib = library()
    for pid in (NOSRV, SAID):
        assert lib[pid]["how"] == "local", (mode, lib[pid])
        assert "text" not in lib[pid], lib[pid]
        assert lib[pid]["hosting"] == ["none"], lib[pid]
    for pid in (NOSRV, SAID):
        ear.ev.clear()
        r = call(W, {"op": "host", "game": "cat", "access": "invited"}, pid)
        assert r["ok"], (mode, pid, r)
        r = call(W, {"op": "start"}, pid)
        assert r["ok"], (mode, pid, r)
        st = ear.wait(lambda m: m.get("op") == "start", "start")
        assert st["local"] is True and st["slot"] == 0 and st["session"], st
        # someone not playing can't end it; the player's game ends it
        sess = st["session"]
        r = call(W, {"op": "game_ended", "session": "other", "outcome": {}}, pid)
        assert not r["ok"], r
        r = call(W, {"op": "game_ended", "session": sess, "outcome": {"winners": [0]}}, pid)
        assert r["ok"], r
        ear.wait(lambda m: m.get("op") == "ended" and m.get("session") == sess, "ended")
        # Play again (rematch), then the host stops it
        r = call(W, {"op": "rematch"}, pid)
        assert r["ok"], r
        st2 = ear.wait(lambda m: m.get("op") == "start" and m.get("session") != sess, "second start")
        r = call(W, {"op": "stop"}, pid)
        assert r["ok"], r
        ear.wait(lambda m: m.get("op") == "ended" and m.get("session") == st2["session"], "stopped")
        r = call(W, {"op": "leave"}, pid)
        assert r["ok"], r
    print("ok:", mode)

# the stats count it, marked as not checked by a Llamble-run server
wid = ok(requests.get(B + "/api/users/@me", headers=H(W)))["id"]
st = ok(requests.get(f"{B}/api/games/stats/{NOSRV}/user/{wid}", headers=H(W)))
print("stats:", json.dumps(st)[:300])

# unchanged: a game that names a referee but ships none still can't start
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"hosting": "llamble"}))
assert library()["duo.broken"]["hosting"] == ["dedicated"]
r = call(W, {"op": "host", "game": "cat", "access": "invited"}, "duo.broken")
assert r["ok"], r
r = call(W, {"op": "start"}, "duo.broken")
assert not r["ok"], r
print("PASS games_solo")

# an online game's solo mode ("solo": "device"): the host asks for it and it starts at once on
# their device alone; without it the game still needs its players and its server
DUO = solo("duo.withsolo")
DUO["games"][0].update({"slots": {"min": 2, "max": 4}, "server": "referee", "solo": "device", "saves": "device"})
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(DUO, WEB)))
g = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == "duo.withsolo")["games"][0]
assert g["solo"] == "device" and g["saves"] == "device" and g["slots"]["max"] == 4, g
assert call(W, {"op": "host", "game": "cat", "access": "invited"}, "duo.withsolo")["ok"]
assert not call(W, {"op": "start"}, "duo.withsolo")["ok"], "online: one player isn't enough"
call(W, {"op": "leave"}, "duo.withsolo")
ear.ev.clear()
assert call(W, {"op": "host", "game": "cat", "access": "invited", "solo": True}, "duo.withsolo")["ok"]
r = call(W, {"op": "start"}, "duo.withsolo"); assert r["ok"], r
st = ear.wait(lambda m: m.get("op") == "start", "solo start")
assert st["local"] is True and st["slot"] == 0, st
assert call(W, {"op": "game_ended", "session": st["session"], "outcome": {"winners": [0]}}, "duo.withsolo")["ok"]
call(W, {"op": "leave"}, "duo.withsolo")
# asking for it on a game that has none changes nothing
assert call(W, {"op": "host", "game": "cat", "access": "invited", "solo": True}, "duo.broken")["ok"]
r = call(W, {"op": "start"}, "duo.broken"); assert not r["ok"], r
call(W, {"op": "leave"}, "duo.broken")
print("ok: a solo mode beside online play")
print("PASS games_solo_modes")
