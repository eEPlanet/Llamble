"""An idle lobby closes: no game going and nobody doing anything asks "Still here?", and closes
when nobody answers. Any call (or "still_here") keeps it open.
(Run with LLAMBLE_LOBBY_IDLE_MS=1500 LLAMBLE_LOBBY_STILL_MS=1500.)"""
import json, os, sys, threading, time, requests
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 3}))["code"]
W = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "wren", "password": "pass-word-123"}))["token"]
X = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "xena", "password": "pass-word-123"}))["token"]

class Ear:
    def __init__(self, t):
        self.ev = []
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t)
        self.ws.recv()
        threading.Thread(target=self.loop, daemon=True).start()
    def loop(self):
        while True:
            try:
                raw = self.ws.recv()
            except Exception:
                return
            if isinstance(raw, bytes): continue
            m = json.loads(raw)
            if m.get("t") == "GAME": self.ev.append(m["d"]["msg"])
    def wait(self, pred, what, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for m in list(self.ev):
                if pred(m): return m
            time.sleep(0.05)
        raise AssertionError(f"timed out waiting for {what}: {self.ev[-3:]}")

ew, ex = Ear(W), Ear(X)
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text
PK = "idle.test"
m = {
    "id": PK, "name": "Idle", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
    "games": [{"id": "plain", "name": "Plain", "slots": {"min": 1, "max": 4}, "kids_ok": True, "server": "dedicated", "options": []}],
    "client": {"web": "client/web/index.html"},
    "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"}, "rt": {"input_hz": 20, "snap_hz": 10}},
}
files = {"server/linux/dot-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, files)))
call = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": PK, "msg": msg}))

assert call(W, {"op": "host", "game": "plain"})["ok"]
L = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"], "lobby")["lobby"]
assert call(X, {"op": "join", "id": L["id"]})["ok"]
# idle: everyone is asked
ew.wait(lambda m: m["op"] == "notice" and m["code"] == "still_here", "still here? (wren)")
q = ex.wait(lambda m: m["op"] == "notice" and m["code"] == "still_here", "still here? (xena)")
assert q["seconds"] == 1 and "Still here" in q["text"], q
# someone answers: it stays open, and everyone's question goes away
ex.ev.clear()
assert call(X, {"op": "still_here"})["ok"]
ex.wait(lambda m: m["op"] == "notice" and m["code"] == "still_here_ok", "answered")
time.sleep(1.0)
assert call(W, {"op": "ready", "on": True})["ok"], "still open"
# nobody answers this time: it closes, and each is told why
ew.ev.clear(); ex.ev.clear()
ew.wait(lambda m: m["op"] == "notice" and m["code"] == "still_here", "asked again", timeout=6)
k = ew.wait(lambda m: m["op"] == "kicked", "closed", timeout=6)
assert "Still here" in k["reason"], k
ex.wait(lambda m: m["op"] == "kicked", "closed for xena too")
ew.ev.clear()
call(W, {"op": "list_lobbies", "filters": {}})
assert ew.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"] == [], "gone"
print("games idle ok")
