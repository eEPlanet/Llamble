# Team voice for games (manifest voice: {"in_game": "team"}), checked against a stand-in for the
# voice server's room service: a lobby started from a call splits it at Start (each player's
# permissions in the call are turned off: they receive and send nothing there; people in the
# call who aren't in the lobby are left alone), game voice rooms only take who belongs there
# (tokens for your own room only; anyone else in a room is removed), someone who comes back to
# the call with full permissions is turned off again, and after the game everyone gets back
# what they had. People not in the call get game voice only when they ask (a token for the
# lobby room, then the spectators' room during the game).
# Needs the external voice server settings (LIVEKIT_URL, key and secret),
# LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087, LLAMBLE_GAME_VOICE_MS=300 and
# LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets them).
import base64, json, os, sys, threading, time, requests
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

# ---- the voice server's room service, recording what it's asked
CALLS = []
ROOMS = {}  # room -> [participant]
lock = threading.Lock()
class LK(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert self.headers["Authorization"].startswith("Bearer ")
        op = self.path.rsplit("/", 1)[1]
        with lock:
            CALLS.append((op, body, time.time()))
            out = {}
            if op == "ListParticipants":
                out = {"participants": ROOMS.get(body["room"], [])}
            elif op == "RemoveParticipant":
                ROOMS[body["room"]] = [p for p in ROOMS.get(body["room"], []) if p["identity"] != body["identity"]]
            elif op == "UpdateParticipant":
                for p in ROOMS.get(body["room"], []):
                    if p["identity"] == body["identity"]:
                        p["permission"] = {"can_subscribe": body["permission"]["canSubscribe"], "can_publish": body["permission"]["canPublish"]}
        b = json.dumps(out).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.end_headers(); self.wfile.write(b)
threading.Thread(target=ThreadingHTTPServer(("127.0.0.1", 8087), LK).serve_forever, daemon=True).start()

def calls(op, room=None, who=None, since=0):
    with lock:
        return [b for (o, b, t) in CALLS if o == op and t >= since and (room is None or b["room"] == room) and (who is None or b.get("identity") == who)]
def until(pred, what, timeout=8):
    end = time.time() + timeout
    while time.time() < end:
        v = pred()
        if v: return v
        time.sleep(0.05)
    raise AssertionError("timed out waiting for " + what)
def jwt_room(tok):
    p = tok.split(".")[1]; p += "=" * (-len(p) % 4)
    return json.loads(base64.urlsafe_b64decode(p))["video"]["room"]

# ---- people, a voice room, the store, a dedicated racing game with team voice
s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X, Y, Z = reg("wren"), reg("xena"), reg("yuri"), reg("zane")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
AID, WID, XID, YID, ZID = me(A), me(W), me(X), me(Y), me(Z)

class Ear:
    def __init__(self, t):
        self.ev = []
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t)
        self.ready = json.loads(self.ws.recv())["d"]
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
    def route(self, pred, what):
        return self.wait(lambda m: m["op"] == "voice_route" and pred(m), what)
    def clear(self):
        self.ev.clear()

ea, ew, ex, ey, ez = Ear(A), Ear(W), Ear(X), Ear(Y), Ear(Z)
room = next(c["id"] for g in ea.ready["guilds"] for c in g["channels"] if c["kind"] == "voice")
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text
PK = "rt.voice"
m = {
    "id": PK, "name": "Voice Race", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
    "games": [{"id": "race", "name": "Race", "slots": {"min": 1, "max": 4}, "kids_ok": True, "server": "dedicated",
               "spectate": {"allowed": True, "modes": ["feed", "follow"]}, "options": [],
               "teams": {"size": {"min": 1, "max": 2}, "count": {"min": 2, "max": 2}, "roles": [{"id": "driver", "required": True}, {"id": "codriver"}]},
               "voice": {"in_game": "team", "spectators": "separate", "lobby": "all"}}],
    "client": {"web": "client/web/index.html"},
    "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"}, "rt": {"input_hz": 20, "snap_hz": 10}, "warm": "on_start"},
}
files = {"server/linux/dot-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, files)))
call = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": PK, "msg": msg}))
token = lambda t, l: requests.post(B + "/api/games/voice", headers=H(t), json={"lobby": l})

# ---- a call: the boss, wren, xena and yuri (zane isn't in it)
joined = {}
for t, uid in ((A, AID), (W, WID), (X, XID), (Y, YID)):
    j = ok(requests.post(f"{B}/api/channels/{room}/voice", headers=H(t)))
    joined[uid] = j
ROOMS[room] = [{"identity": u, "permission": {"can_subscribe": True, "can_publish": True}} for u in (AID, WID, XID, YID)]

# ---- wren starts a game from the call: a locked lobby, the call invited
assert call(W, {"op": "host", "game": "race", "origin": room})["ok"]
L = ew.wait(lambda m: m["op"] == "lobby", "lobby")["lobby"]
assert L["origin"] == room and L["settings"]["team_voice"] is True
LID = L["id"]
call(X, {"op": "join", "id": LID}); call(X, {"op": "ready", "on": True})
call(Y, {"op": "join", "id": LID})
assert call(Y, {"op": "pick_team", "team": 1, "role": "driver"})["ok"]
call(Y, {"op": "ready", "on": True})
ok(requests.post(B + "/api/games/invite", headers=H(W), json={"lobby": LID, "users": [ZID]}))
call(Z, {"op": "join", "id": LID, "spectate": True})
# before the game: the call is everyone's voice; zane (not in the call) may ask for the lobby room
r = ew.route(lambda m: True, "w's route")
assert r["room"] == "main" and r["game_room"] is False, r
rz = ez.route(lambda m: m["room"] == "lobby", "z's route")
assert rz["game_room"] is True and rz["hear"] == [], rz
tz = ok(token(Z, LID))
assert jwt_room(tz["token"]) == f"game-{LID}" and tz["label"] == "lobby"
assert token(W, LID).status_code == 400, "people in the call use the call"
assert token(A, LID).status_code == 403, "not in the lobby"
time.sleep(0.5)
assert not any(m["op"] == "voice_route" for m in ea.ev), "people outside the lobby hear nothing about it"
assert not calls("UpdateParticipant"), "nothing changes before the game"

# ---- the team host setting is the host's alone
assert call(X, {"op": "set_setting", "key": "team_voice", "value": False})["code"] == "not_host"

# ---- Start: the call is split
for e in (ew, ex, ey, ez, ea): e.clear()
t0 = time.time()
assert call(W, {"op": "start"})["ok"]
rw = ew.route(lambda m: m["room"] == "team", "w to team 0")
assert rw["team"] == 0 and rw["hear"] == [XID] and rw["game_room"] is True and rw["split"] is True, rw
ry = ey.route(lambda m: m["room"] == "team", "y to team 1")
assert ry["team"] == 1 and ry["hear"] == [], ry
assert ez.route(lambda m: True, "z")["room"] == "spectators"
until(lambda: {b["identity"] for b in calls("UpdateParticipant", room, since=t0)} == {WID, XID, YID}, "players turned off in the call")
for b in calls("UpdateParticipant", room, since=t0):
    assert b["permission"]["canSubscribe"] is False and b["permission"]["canPublish"] is False, b
assert not calls("UpdateParticipant", room, AID), "the boss isn't in the lobby: left alone (and hears no player)"
assert jwt_room(ok(token(W, LID))["token"]) == f"game-{LID}-t0"
assert jwt_room(ok(token(X, LID))["token"]) == f"game-{LID}-t0"
assert jwt_room(ok(token(Y, LID))["token"]) == f"game-{LID}-t1", "only your own team's room"
assert jwt_room(ok(token(Z, LID))["token"]) == f"game-{LID}-s"
claims = ok(token(Y, LID))["token"].split(".")[1]; claims += "=" * (-len(claims) % 4)
c = json.loads(base64.urlsafe_b64decode(claims))
assert c["exp"] - time.time() <= 130, "game voice tokens are short-lived"

# ---- the checks: someone in a team room who doesn't belong is removed; someone back in the
# call with full permissions is turned off again
ROOMS[f"game-{LID}-t0"] = [{"identity": WID}, {"identity": XID}, {"identity": YID}]
until(lambda: calls("RemoveParticipant", f"game-{LID}-t0", YID), "yuri removed from team 0's room")
assert not calls("RemoveParticipant", f"game-{LID}-t0", WID)
t1 = time.time()
for p in ROOMS[room]:
    if p["identity"] == WID: p["permission"] = {"can_subscribe": True, "can_publish": True}
until(lambda: calls("UpdateParticipant", room, WID, since=t1), "wren turned off again")

# ---- the game ends: everyone gets their call back
for e in (ew, ex, ey, ez): e.clear()
t2 = time.time()
assert call(W, {"op": "stop"})["ok"]
ew.wait(lambda m: m["op"] == "ended", "ended")
assert ew.route(lambda m: m["room"] == "main", "w back in the call")["game_room"] is False
until(lambda: {b["identity"] for b in calls("UpdateParticipant", room, since=t2)} == {WID, XID, YID}, "players back on")
for b in calls("UpdateParticipant", room, since=t2):
    assert b["permission"]["canSubscribe"] is True and "MICROPHONE" in b["permission"]["canPublishSources"], b
assert ez.route(lambda m: m["room"] == "lobby", "z back to the lobby room")
assert jwt_room(ok(token(Z, LID))["token"]) == f"game-{LID}"

# ---- the host turns team voice off: the next game doesn't split the call
ok(requests.post(f"{B}/api/channels/{room}/voice", headers=H(W)))
assert call(W, {"op": "set_setting", "key": "team_voice", "value": False})["ok"]
for t in (X, Y): call(t, {"op": "ready", "on": True})
t3 = time.time()
assert call(W, {"op": "rematch"})["ok"]
ew.wait(lambda m: m["op"] == "start", "rematch")
time.sleep(1)
assert not calls("UpdateParticipant", room, since=t3), "no split with team voice off"
assert ez.route(lambda m: m["room"] == "spectators", "spectators still apart")

# ---- the lobby closes: game voice is gone
for e in (ew, ez): e.clear()
for t in (W, X, Y, Z): call(t, {"op": "leave"})
ez.route(lambda m: m["room"] is None, "out of game voice")
assert token(Z, LID).status_code == 404
print("games voice ok")
