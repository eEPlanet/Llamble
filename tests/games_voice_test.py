# Team voice for games (manifest voice: {"in_game": "team"}), checked against a stand-in for the
# voice server's room service: a lobby started from a call splits it at Start (each player's
# permissions in the call are turned off: they receive and send nothing there; people in the
# call who aren't in the lobby are left alone), game voice rooms only take who belongs there
# (tokens for your own room only; anyone else in a room is removed), someone who comes back to
# the call with full permissions is turned off again, and after the game everyone gets back
# what they had. People not in the call get game voice only when they ask (a token for the
# lobby room, then the spectators' room during the game).
# Players who are out (the game server's or the referee's voice_state) go where the host's
# dead_voice setup says: with the spectators, a dead room per team plus listening (only) to
# their team, only listening to their team, or one shared dead room with the spectators in the
# lobby; tokens for a listen-only room can't send, the voice server is told, the sweep makes
# anyone who could send there listen-only again, and a new round brings everyone back. Every
# lobby has a voice room of its own, even for games without team voice. Kids are only put in
# rooms where everyone (talking or listening) may talk with them.
# Where a lobby starts decides who's in it and its voice: a DM or party call pulls everyone in
# it into the lobby (locked to the call; the host unlocks it or invites more; someone already
# in a lobby is invited instead; a party's call splits into teams like any call); a server's
# voice room pulls nobody in but its people get a Join button (only the room, the server, or
# invites; people outside the server, bans and kids checked; lists only show lobbies you may
# join), "Move players to lobby voice" moves the lobby's people out of the room into the
# lobby's own and back; Games inside a server: open, the server's people or invites.
# One voice at a time: joining a lobby's own voice takes you out of the voice room you're in (not
# the lobby's own call), joining a voice room ends your lobby voice (your apps are told), and the
# lobby's list of who's in voice changes at once, also when you join or leave its call.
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
def claims(tok):
    p = tok.split(".")[1]; p += "=" * (-len(p) % 4)
    return json.loads(base64.urlsafe_b64decode(p))
def jwt_room(tok):
    return claims(tok)["video"]["room"]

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
        self.hub = []  # other game events: GAME_ASK, GAME_LOBBIES, GAME_INVITE (and voice rooms' VOICE_STATE_UPDATE)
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
            elif m.get("t") in ("GAME_ASK", "GAME_PULLED", "GAME_LOBBIES", "GAME_INVITE", "VOICE_STATE_UPDATE"): self.hub.append((m["t"], m["d"]))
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
        self.ev.clear(); self.hub.clear()
    def got(self, t, pred=lambda d: True, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for (k, d) in list(self.hub):
                if k == t and pred(d): return d
            time.sleep(0.05)
        raise AssertionError(f"timed out waiting for {t}: {self.hub[-3:]}")
    def send(self, pkg, msg):
        self.ws.send(json.dumps({"op": "game_rt", "package": pkg, "msg": msg}))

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
               "voice": {"in_game": "team", "spectators": "separate", "lobby": "all", "dead": "with_spectators",
                         "dead_options": ["with_spectators", "team_dead", "silent", "spectators_in_lobby", "bogus"]}},
              # no team voice: the lobby still has its own voice room
              {"id": "plain", "name": "Plain", "slots": {"min": 1, "max": 4}, "kids_ok": True, "server": "dedicated",
               "spectate": {"allowed": True, "modes": ["feed"]}, "options": []},
              # rated Mature: off on this Llamble until the Master Admin allows it
              {"id": "grim", "name": "Grim", "slots": {"min": 1, "max": 4}, "rating": "m", "server": "dedicated",
               "spectate": {"allowed": True, "modes": ["feed"]}, "options": []},
              {"id": "xxx", "name": "After Dark", "slots": {"min": 1, "max": 4}, "rating": "ao", "genres": ["party"], "server": "dedicated",
               "spectate": {"allowed": True, "modes": ["feed"]}, "options": []}],
    "client": {"web": "client/web/index.html"},
    "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"}, "rt": {"input_hz": 20, "snap_hz": 10}, "warm": "on_start"},
}
files = {"server/linux/dot-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, files)))
call = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": PK, "msg": msg}))
token = lambda t, l, room=None: requests.post(B + "/api/games/voice", headers=H(t), json=dict({"lobby": l}, **({"room": room} if room else {})))

# ---- a call: the boss, wren, xena and yuri (zane isn't in it)
joined = {}
for t, uid in ((A, AID), (W, WID), (X, XID), (Y, YID)):
    j = ok(requests.post(f"{B}/api/channels/{room}/voice", headers=H(t)))
    joined[uid] = j
ROOMS[room] = [{"identity": u, "permission": {"can_subscribe": True, "can_publish": True}} for u in (AID, WID, XID, YID)]

# ---- wren starts a game from the voice room: its people may join (nobody is pulled in)
assert call(W, {"op": "host", "game": "race", "origin": room})["ok"]
L = ew.wait(lambda m: m["op"] == "lobby", "lobby")["lobby"]
assert L["origin"]["kind"] == "voice_room" and L["origin"]["channel"] == room and L["origin"]["guild"] == gid, L["origin"]
assert L["join"] == "call" and L["settings"]["team_voice"] is True and [m["user"] for m in L["members"]] == [WID]
assert L["settings"]["team_voice_required"] is False and L["settings"]["spectators_hear"] == "spectators", L["settings"]
assert L["settings"]["dead_voice"] == "with_spectators"
assert L["voice"]["dead"] == "with_spectators" and L["voice"]["dead_options"] == ["with_spectators", "team_dead", "silent", "spectators_in_lobby"], L["voice"]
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
assert call(X, {"op": "set_setting", "key": "dead_voice", "value": "silent"})["code"] == "not_host"
assert call(W, {"op": "set_setting", "key": "dead_voice", "value": "bogus"})["code"] == "bad_setting"

# ---- Team voice required (the host's; players are told): the call splits into teams. Without
# it the call stays everyone's voice (checked below).
assert call(X, {"op": "set_setting", "key": "team_voice_required", "value": True})["code"] == "not_host"
assert call(W, {"op": "set_setting", "key": "team_voice_required", "value": True})["ok"]
assert ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["settings"].get("team_voice_required") is True, "required on")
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
c = claims(ok(token(Y, LID))["token"])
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

# ---- players who are out (the game server's voice_state)
SID = ew.wait(lambda m: m["op"] == "start", "start")["session"]
T0, T0D, T1, SP, DD, LB = f"game-{LID}-t0", f"game-{LID}-t0-d", f"game-{LID}-t1", f"game-{LID}-s", f"game-{LID}-d", f"game-{LID}"
def rooms_of(r): return [(g["room"], g["talk"]) for g in r["rooms"]]
def grant(tok):
    v = claims(tok)["video"]; return (v["room"], v["canPublish"], v["canPublishData"], v["canPublishSources"])
def dies(slot, state="dead"):
    ew.send(PK, {"op": "rt_send", "session": SID, "d": {"voice": {"slot": slot, "state": state} if slot is not None else {"state": state}}})
def setup(v):
    assert call(W, {"op": "set_setting", "key": "dead_voice", "value": v})["ok"]
# alive: everyone talks in their own room; the game hears state and rooms
for e in (ew, ex, ey, ez): e.clear()
ROOMS[T0] = [{"identity": WID, "permission": {"can_subscribe": True, "can_publish": True}}, {"identity": XID, "permission": {"can_subscribe": True, "can_publish": True}}]
t4 = time.time()
dies(1)  # xena (team 0, slot 1) is out: with the spectators by default
rx = ex.route(lambda m: m["state"] == "dead", "x dead")
assert rx["room"] == "spectators" and rooms_of(rx) == [("spectators", True)] and rx["hear"] == [ZID], rx
assert ew.route(lambda m: True, "w")["hear"] == [], "wren's teammate is gone from her room"
assert ez.route(lambda m: True, "z")["hear"] == [XID]
assert grant(ok(token(X, LID))["token"]) == (SP, True, True, ["microphone"])
assert token(X, LID, "team").status_code == 403, "not her team's room any more"
until(lambda: calls("RemoveParticipant", T0, XID, since=t4), "xena out of team 0's room now")
vr = ew.wait(lambda m: m["op"] == "voice_rooms" and m["people"][XID]["state"] == "dead", "who is where")
assert vr["people"][XID]["room"] == "spectators" and vr["people"][WID]["rooms"] == [{"room": "team", "talk": True}] and vr["split"], vr
# team_dead: her team's dead room to talk in, her team's room to listen to
for e in (ew, ex): e.clear()
setup("team_dead")
rx = ex.route(lambda m: m["room"] == "dead", "x dead room")
assert rooms_of(rx) == [("dead", True), ("team", False)] and rx["hear"] == [WID] and rx["state"] == "dead", rx
assert grant(ok(token(X, LID))["token"])[0] == T0D
assert grant(ok(token(X, LID, "dead"))["token"]) == (T0D, True, True, ["microphone"])
lt = ok(token(X, LID, "team"))
assert lt["talk"] is False and grant(lt["token"]) == (T0, False, False, []), "listen-only: the token can't send anything"
assert token(X, LID, "spectators").status_code == 403
vr = ew.wait(lambda m: m["op"] == "voice_rooms" and m["dead_voice"] == "team_dead", "who is where (team_dead)")
assert vr["people"][XID]["rooms"] == [{"room": "dead", "talk": True}, {"room": "team", "talk": False}]
assert not any(m["op"] == "voice_route" for m in ew.ev), "a listener isn't heard: nothing changes for wren"
# the check: xena back in her team's room able to send is made listen-only; yuri in team 0's
# dead room is removed
t5 = time.time()
ROOMS[T0] = [{"identity": WID, "permission": {"can_subscribe": True, "can_publish": True}}, {"identity": XID, "permission": {"can_subscribe": True, "can_publish": True}}]
ROOMS[T0D] = [{"identity": XID}, {"identity": YID}]
up = until(lambda: calls("UpdateParticipant", T0, XID, since=t5), "xena listen-only in team 0")
assert up[0]["permission"]["canPublish"] is False and up[0]["permission"]["canPublishData"] is False and up[0]["permission"]["canPublishSources"] == [], up
until(lambda: calls("RemoveParticipant", T0D, YID, since=t5), "yuri out of team 0's dead room")
time.sleep(0.8)
assert not calls("UpdateParticipant", T0, WID, since=t5) and not calls("RemoveParticipant", T0, XID, since=t5), "the living and listeners stay"
assert len(calls("UpdateParticipant", T0, XID, since=t5)) == 1, "once listen-only, left alone"
# silent: only listening to her team until the next round
ex.clear(); t6 = time.time()
setup("silent")
rx = ex.route(lambda m: rooms_of(m) == [("team", False)], "x silent")
assert rx["room"] == "team" and rx["hear"] == [WID]
assert grant(ok(token(X, LID))["token"]) == (T0, False, False, [])
until(lambda: calls("RemoveParticipant", T0D, XID, since=t6), "xena out of the dead room")
# a new round: everyone is back; xena may talk in her team's room again (told live)
for e in (ew, ex): e.clear(); t7 = time.time()
dies(None, "alive")
rx = ex.route(lambda m: m["state"] == "alive", "x alive")
assert rooms_of(rx) == [("team", True)] and rx["hear"] == [WID]
assert ew.route(lambda m: True, "w")["hear"] == [XID]
up = until(lambda: calls("UpdateParticipant", T0, XID, since=t7), "xena may talk again")
assert up[0]["permission"]["canPublish"] is True and up[0]["permission"]["canPublishSources"] == ["MICROPHONE"], up
assert grant(ok(token(X, LID))["token"]) == (T0, True, True, ["microphone"])
# spectators_in_lobby: spectators in the lobby's room (or their call); one dead room for all
for e in (ew, ex, ey, ez): e.clear()
setup("spectators_in_lobby")
rz = ez.route(lambda m: m["room"] == "lobby", "z in the lobby room")
assert rooms_of(rz) == [("lobby", True)]
assert jwt_room(ok(token(Z, LID))["token"]) == LB
dies(1); dies(2)
rx = ex.route(lambda m: m["room"] == "dead" and m["hear"] == [YID], "x with yuri in the dead room")
ry = ey.route(lambda m: m["room"] == "dead" and m["hear"] == [XID], "y with xena")
assert rooms_of(rx) == rooms_of(ry) == [("dead", True)]
assert jwt_room(ok(token(X, LID))["token"]) == jwt_room(ok(token(Y, LID))["token"]) == DD
assert token(Y, LID, "team").status_code == 403
# a dead player comes back mid-round (alive for one slot)
ey.clear(); dies(2, "alive")
assert rooms_of(ey.route(lambda m: m["state"] == "alive", "y back")) == [("team", True)]
# a slot nobody plays, or a bad state, changes nothing
ew.clear(); dies(3); ew.send(PK, {"op": "rt_send", "session": SID, "d": {"voice": {"slot": 0, "state": "zombie"}}})
time.sleep(0.6)
assert not any(m["op"] == "voice_route" for m in ew.ev), "nothing for wren"
setup("with_spectators")

# ---- the game ends: everyone gets their call back (and is alive again)
for e in (ew, ex, ey, ez): e.clear()
t2 = time.time()
assert call(W, {"op": "stop"})["ok"]
ew.wait(lambda m: m["op"] == "ended", "ended")
assert ew.route(lambda m: m["room"] == "main", "w back in the call")["game_room"] is False
assert ex.route(lambda m: m["room"] == "main", "x back in the call")["state"] == "alive"
until(lambda: {b["identity"] for b in calls("UpdateParticipant", room, since=t2)} == {WID, XID, YID}, "players back on")
for b in calls("UpdateParticipant", room, since=t2):
    assert b["permission"]["canSubscribe"] is True and "MICROPHONE" in b["permission"]["canPublishSources"], b
assert ez.route(lambda m: m["room"] == "lobby", "z back to the lobby room")
assert jwt_room(ok(token(Z, LID))["token"]) == f"game-{LID}"

# ---- casual (team voice on, not required): your voice stays where you are, the call isn't split
ok(requests.post(f"{B}/api/channels/{room}/voice", headers=H(W)))
assert call(W, {"op": "set_setting", "key": "team_voice_required", "value": False})["ok"]
for t in (X, Y): call(t, {"op": "ready", "on": True})
t3 = time.time()
assert call(W, {"op": "rematch"})["ok"]
ew.wait(lambda m: m["op"] == "start", "rematch")
time.sleep(1)
assert not calls("UpdateParticipant", room, since=t3), "no split for the call when team voice isn't required"
assert ew.route(lambda m: m["room"] == "main" and m["team"] == 0, "wren keeps the call")["game_room"] is False
assert ez.route(lambda m: m["room"] == "spectators", "spectators still apart")
# ---- spectators hear the teams (listen-only, the team they pick); a casual game: anyone
assert call(W, {"op": "set_setting", "key": "spectators_hear", "value": "bogus"})["code"] == "bad_setting"
assert call(Z, {"op": "listen_team", "team": 1})["ok"]
ez.clear()
assert call(W, {"op": "set_setting", "key": "spectators_hear", "value": "teams"})["ok"]
rz = ez.route(lambda m: len(m["rooms"]) == 2, "z listens to team 1")
assert [(g["room"], g["talk"]) for g in rz["rooms"]] == [("spectators", True), ("team", False)], rz
assert claims(ok(token(Z, LID, "team"))["token"])["video"]["room"] == f"game-{LID}-t1"
assert call(Y, {"op": "listen_team", "team": 0})["code"] == "not_spectator", "players don't listen in"
# the host can trust a spectator to listen (in a competitive game only they may)
assert call(Z, {"op": "set_listener", "user": ZID, "on": True})["code"] == "not_host"
assert call(W, {"op": "set_listener", "user": ZID, "on": True})["ok"]
ez.clear()
assert call(Z, {"op": "listen_team", "team": None})["ok"]
assert ez.route(lambda m: len(m["rooms"]) == 1, "z stops listening")["room"] == "spectators"
assert call(W, {"op": "set_setting", "key": "spectators_hear", "value": "spectators"})["ok"]

# ---- the lobby closes: game voice is gone
for e in (ew, ez): e.clear()
for t in (W, X, Y, Z): call(t, {"op": "leave"})
ez.route(lambda m: m["room"] is None, "out of game voice")
assert token(Z, LID).status_code == 404
# ---- lobby voice: every lobby has its own room, even without team voice
for e in (ex, ey, ez): e.clear()
assert call(X, {"op": "host", "game": "plain"})["ok"]
L2 = ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["game"] == "plain", "plain lobby")["lobby"]
assert L2["voice"]["in_game"] == "unchanged" and "team_voice" not in L2["settings"]
P2 = L2["id"]
rx = ex.route(lambda m: m["room"] == "lobby", "x lobby voice")
assert rx["game_room"] is True and rooms_of(rx) == [("lobby", True)] and rx["state"] == "alive", rx
assert grant(ok(token(X, P2))["token"]) == (f"game-{P2}", True, True, ["microphone"])
call(Y, {"op": "join", "id": P2}); call(Y, {"op": "ready", "on": True})
assert ex.route(lambda m: m["hear"] == [YID], "x hears yuri")
ok(requests.post(B + "/api/games/invite", headers=H(X), json={"lobby": P2, "users": [ZID]}))
call(Z, {"op": "join", "id": P2, "spectate": True})
assert call(X, {"op": "set_setting", "key": "dead_voice", "value": "silent"})["code"] == "bad_setting", "no team voice: no dead rooms"
assert call(X, {"op": "start"})["ok"]
assert ez.route(lambda m: m["room"] == "spectators", "spectators apart during the game")
time.sleep(0.5)
assert ex.route(lambda m: True, "x")["room"] == "lobby", "players keep the lobby room"
assert token(Z, P2, "lobby").status_code == 403, "the spectators' room only"
for t in (X, Y, Z): call(t, {"op": "leave"})
ex.route(lambda m: m["room"] is None, "out of lobby voice")

# ---- a referee game with team voice: the referee says who is out (in a response or an
# event); a kid only shares rooms with people who may talk with them
kid = ok(requests.post(B + "/api/kids", headers=H(A), json={"username": "kiddo", "display_name": "Kiddo", "password": "kid-pass12"}))
KID = kid["user"]["id"]
requests.post(f"{B}/api/kids/{KID}/guilds", headers=H(A), json={"guild_id": gid})
K = ok(requests.post(B + "/api/auth/login", json={"username": "kiddo", "password": "kid-pass12"}))["token"]
ek = Ear(K)
RV = "ref.voice"
mr = {
    "id": RV, "name": "Team Marks", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
    "games": [{"id": "tv", "name": "Team Marks", "slots": {"min": 2, "max": 4}, "kids_ok": True, "server": "referee",
               "spectate": {"allowed": True, "modes": ["feed"]}, "options": [],
               "teams": {"size": {"min": 1, "max": 2}, "count": {"min": 2, "max": 2}, "roles": [{"id": "a", "required": True}, {"id": "b"}]},
               "voice": {"in_game": "team", "dead": "with_spectators", "dead_options": ["with_spectators", "team_dead"]}}],
    "client": {"web": "client/web/index.html"},
    "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}},
}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(mr, {"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"})))
rcall = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": RV, "msg": msg}))
for e in (ea, ek, ey, ez): e.clear()
assert rcall(A, {"op": "host", "game": "tv"})["ok"]
R = ea.wait(lambda m: m["op"] == "lobby", "ref lobby")["lobby"]["id"]
ok(requests.post(B + "/api/games/invite", headers=H(A), json={"lobby": R, "users": [KID, YID, ZID]}))
assert rcall(K, {"op": "join", "id": R})["ok"]
assert rcall(K, {"op": "pick_team", "team": 0, "role": "b"})["ok"]; rcall(K, {"op": "ready", "on": True})
rcall(Y, {"op": "join", "id": R}); assert rcall(Y, {"op": "pick_team", "team": 1, "role": "a"})["ok"]; rcall(Y, {"op": "ready", "on": True})
rcall(Z, {"op": "join", "id": R, "spectate": True})
# before the game everyone shares the lobby room: yuri and zane may not talk with the kid, so
# the kid is on their own there (the host is told once)
assert ek.route(lambda m: m["room"] == "lobby" and m["alone"], "kid alone in the lobby room")["hear"] == []
n = ea.wait(lambda m: m["op"] == "notice" and m.get("code") == "voice_kid", "the host hears about it")
assert n["user"] == KID
assert jwt_room(ok(token(K, R))["token"]) == f"game-{R}-k{KID}"
for e in (ea, ek, ey, ez): e.clear()
assert rcall(A, {"op": "start"})["ok"]
rk = ek.route(lambda m: m["room"] == "team", "kid with their parent in team 0")
assert rk["hear"] == [AID] and not rk["alone"], rk
assert jwt_room(ok(token(K, R))["token"]) == f"game-{R}-t0"
ok(token(Z, R))  # zane in the spectators' room
# the referee's response: the kid is out, with the spectators: zane may not talk with them,
# so they're on their own again
ek.clear(); ez.clear()
assert rcall(A, {"op": "action", "action": {"type": "voice", "voice": [{"slot": 1, "state": "dead"}]}})["ok"]
rk = ek.route(lambda m: m["state"] == "dead", "kid out")
assert rooms_of(rk) == [("spectators", True)] and rk["alone"] and rk["hear"] == [], rk
assert jwt_room(ok(token(K, R))["token"]) == f"game-{R}-k{KID}", "a room of their own"
time.sleep(0.4)
assert not any(m["op"] == "voice_route" and KID in m.get("hear", []) for m in ez.ev), "zane doesn't hear the kid"
# a dead room per team: only the kid; listening to their parent's room is fine
ek.clear()
assert rcall(A, {"op": "set_setting", "key": "dead_voice", "value": "team_dead"})["ok"]
assert rcall(A, {"op": "set_setting", "key": "dead_voice", "value": "silent"})["code"] == "bad_setting", "not one this game offers"
rk = ek.route(lambda m: m["room"] == "dead", "kid in team 0's dead room")
assert rooms_of(rk) == [("dead", True), ("team", False)] and not rk["alone"] and rk["hear"] == [AID], rk
assert grant(ok(token(K, R, "team"))["token"]) == (f"game-{R}-t0", False, False, [])
# the referee's event: a new round, everyone back
ek.clear()
assert rcall(A, {"op": "action", "action": {"type": "voice_event", "voice": {"state": "alive"}}})["ok"]
rk = ek.route(lambda m: m["state"] == "alive", "kid back")
assert rooms_of(rk) == [("team", True)] and rk["hear"] == [AID]
for t in (A, K, Y, Z): rcall(t, {"op": "leave"})

# ==== where a lobby starts decides who joins it, and its voice
voice_in = lambda t, c: ok(requests.post(f"{B}/api/channels/{c}/voice", headers=H(t)))
voice_out = lambda t: ok(requests.post(B + "/api/voice/leave", headers=H(t)))
lobbies_here = lambda t, c: ok(requests.get(B + "/api/games/lobbies", headers=H(t), params={"channel": c}))["lobbies"]
def listed(t, e, lid):
    e.clear(); call(t, {"op": "list_lobbies", "filters": {}})
    return any(l["id"] == lid for l in e.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"])
def entry(t, e, lid):
    e.clear(); call(t, {"op": "list_lobbies", "filters": {}})
    return next((l for l in e.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"] if l["id"] == lid), None)
def lobby_of(e, pred=lambda l: True, what="lobby"):
    return e.wait(lambda m: m["op"] == "lobby" and m["lobby"] and pred(m["lobby"]), what)["lobby"]
for t in (A, W, X, Y, Z):
    voice_out(t)
# olga is only in another server
og = ok(requests.post(B + "/api/guilds", headers=H(A), json={"name": "Elsewhere"}))
ogid = og.get("id") or og["guild"]["id"]
oinv = ok(requests.post(f"{B}/api/guilds/{ogid}/invites", headers=H(A), json={"max_uses": 3}))["code"]
O = ok(requests.post(B + "/api/auth/register", json={"invite": oinv, "username": "olga", "password": "pass-word-123"}))["token"]
OID = me(O); eo = Ear(O)

# ---- a DM call: "Bring everyone from this call" asks each of them (nobody is pulled in);
# locked to the call; voice is the call
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(W), json={"recipient_id": XID}))["id"]
voice_in(W, dm); voice_in(X, dm)
for e in (ew, ex, ey): e.clear()
assert call(W, {"op": "host", "game": "plain", "origin": dm, "bring": False})["ok"]
time.sleep(0.4)
assert not any(k == "GAME_ASK" for k, _ in ex.hub), "not brought: not asked"
call(W, {"op": "leave"})
ew.clear()
assert call(W, {"op": "host", "game": "plain", "origin": dm})["ok"]
D = lobby_of(ew)
DID = D["id"]
assert [m["user"] for m in D["members"]] == [WID], "nobody is pulled in"
assert D["origin"]["kind"] == "dm" and D["origin"]["channel"] == dm and D["origin"]["guild"] is None, D["origin"]
assert D["join"] == "members" and D["join_options"] == ["members", "call", "invite", "open"] and D["privacy"] == "open", D
a = ex.got("GAME_ASK", lambda d: d["lobby"] == DID)
assert a["kind"] == "bring" and a["from"] == WID and a["game_name"] == "Plain" and a["channel"] == dm and a["id"], a
assert call(X, {"op": "join", "id": DID})["ok"], "xena says Join"
assert lobby_of(ex)["id"] == DID
assert ex.route(lambda m: True, "x's route")["room"] == "main", "the call is their voice"
assert call(Y, {"op": "join", "id": DID})["code"] == "members_only", "for the DM's people"
ye = entry(Y, ey, DID)
assert ye and not ye["can_join"] and ye["can_ask"] and ye["origin"] == {"kind": "private"}, ("yuri sees it, may ask; the DM stays private", ye)
assert requests.get(f"{B}/api/games/lobbies/{DID}", headers=H(Y)).status_code == 404
assert requests.post(B + "/api/games/invite", headers=H(X), json={"lobby": DID, "users": [YID]}).status_code == 400, "only the host invites more"
ok(requests.post(B + "/api/games/invite", headers=H(W), json={"lobby": DID, "users": [YID]}))
assert listed(Y, ey, DID)
assert call(Y, {"op": "join", "id": DID})["ok"], "invites always work"
call(Y, {"op": "leave"})
# "Move this call to the lobby": wren moves now; xena is asked and moves only when she says OK
ROOMS[dm] = [{"identity": u, "permission": {"can_subscribe": True, "can_publish": True}} for u in (WID, XID)]
for e in (ew, ex): e.clear()
assert call(W, {"op": "move_call"})["ok"]
assert ew.route(lambda m: m["room"] == "lobby", "w in lobby voice")["moved"] is True
a = ex.got("GAME_ASK", lambda d: d["kind"] == "move")
assert a["lobby"] == DID and a["channel"] == dm
vr = ex.wait(lambda m: m["op"] == "voice_rooms" and m["people"][WID]["room"] == "lobby", "who is where")
assert vr["people"][XID]["room"] == "main", "xena stays in the call until she says OK"
assert call(X, {"op": "voice_back", "on": False})["ok"]
assert ex.route(lambda m: m["room"] == "lobby", "x moved")["moved"] is True
for t, e in ((W, ew), (X, ex)):
    assert call(t, {"op": "voice_back", "on": True})["ok"]
    e.route(lambda m: m["room"] == "main", "back in the call")
assert call(W, {"op": "set_join", "join": "server"})["code"] == "bad_join", "a DM has no server"
assert call(X, {"op": "set_join", "join": "open"})["code"] == "not_host"
assert call(W, {"op": "set_join", "join": "open"})["ok"], "the host unlocks it"
assert lobby_of(ew, lambda l: l["join"] == "open")["privacy"] == "open"
assert call(Z, {"op": "join", "id": DID})["ok"]
call(Z, {"op": "leave"})
assert call(W, {"op": "set_privacy", "privacy": "invite"})["ok"]
assert lobby_of(ew, lambda l: l["privacy"] == "invite")["join"] == "invite"
assert call(Z, {"op": "join", "id": DID})["code"] == "invite_only"
for t in (W, X): call(t, {"op": "leave"}); voice_out(t)

# ---- "Move to the lobby voice" at the start: the host moves; the people brought are asked to
# join and move in one question
voice_in(W, dm); voice_in(X, dm)
for e in (ew, ex): e.clear()
assert call(W, {"op": "host", "game": "plain", "origin": dm, "voice": "move"})["ok"]
D2 = lobby_of(ew)["id"]
assert ew.route(lambda m: m["lobby"] == D2 and m["room"] == "lobby", "w in lobby voice")["moved"] is True
a = ex.got("GAME_ASK", lambda d: d["lobby"] == D2)
assert a["kind"] == "bring_move", a
assert call(X, {"op": "join", "id": D2})["ok"] and call(X, {"op": "voice_back", "on": False})["ok"]
assert ex.route(lambda m: m["lobby"] == D2 and m["room"] == "lobby", "x in lobby voice")["moved"] is True
for t in (W, X): call(t, {"op": "leave"}); voice_out(t)

# ---- a party call: the same (everyone in it is asked, even someone in another lobby); with
# team voice required the party's call splits into teams like any call
party = ok(requests.post(B + "/api/parties", headers=H(W), json={"user_ids": [XID, YID], "name": "Racers"}))["id"]
for t in (W, X, Y): voice_in(t, party)
assert call(Y, {"op": "host", "game": "plain"})["ok"]
YL = lobby_of(ey, what="yuri's own lobby")["id"]
for e in (ew, ex, ey): e.clear()
assert call(W, {"op": "host", "game": "race", "origin": party})["ok"]
PL = lobby_of(ew)
assert ex.got("GAME_ASK", lambda d: d["lobby"] == PL["id"])["kind"] == "bring"
assert ey.got("GAME_ASK", lambda d: d["lobby"] == PL["id"])["kind"] == "bring", "yuri is asked too"
assert call(X, {"op": "join", "id": PL["id"]})["ok"]
PL = lobby_of(ew, lambda l: len(l["members"]) == 2, "x in the party's lobby")
assert PL["origin"]["kind"] == "party" and PL["origin"]["name"] == "Racers" and {m["user"] for m in PL["members"]} == {WID, XID}
call(Y, {"op": "leave"})
assert YL != PL["id"]
assert call(Y, {"op": "join", "id": PL["id"]})["ok"], "in the call (and invited)"
for t in (X, Y): call(t, {"op": "ready", "on": True})
assert call(W, {"op": "set_setting", "key": "team_voice_required", "value": True})["ok"]
ROOMS[party] = [{"identity": u, "permission": {"can_subscribe": True, "can_publish": True}} for u in (WID, XID, YID)]
t8 = time.time()
assert call(W, {"op": "start"})["ok"]
until(lambda: {b["identity"] for b in calls("UpdateParticipant", party, since=t8)} == {WID, XID, YID}, "the party's call split into teams")
assert ex.route(lambda m: m["room"] == "team", "x in team 0")["hear"] == [WID]
assert ey.route(lambda m: m["room"] == "team", "y in team 1")["team"] == 1
assert call(W, {"op": "stop"})["ok"]
for t in (W, X, Y): call(t, {"op": "leave"}); voice_out(t)

# ---- a server's voice room: nobody pulled in; its people get a Join button
voice_in(W, room); voice_in(X, room)
for e in (ew, ex, ey): e.clear()
assert call(W, {"op": "host", "game": "plain", "origin": room})["ok"]
V = lobby_of(ew)
VID = V["id"]
assert V["join"] == "call" and V["join_options"] == ["call", "server", "invite"] and "move_voice" not in V["settings"]
assert V["origin"]["name"], V["origin"]
ex.got("GAME_LOBBIES", lambda d: d["channel"] == room)
time.sleep(0.3)
assert not any(k in ("GAME_PULLED", "GAME_ASK") for k, _ in ex.hub) and len(lobby_of(ew)["members"]) == 1, "nobody is pulled in or asked"
here = lobbies_here(X, room)
assert [l["id"] for l in here] == [VID] and here[0]["can_join"] and here[0]["can_watch"] and here[0]["package"] == PK and here[0]["game_name"] == "Plain", here
yh = lobbies_here(Y, room)
assert [(l["id"], l["can_join"], l["can_ask"]) for l in yh] == [(VID, False, True)], ("yuri isn't in the voice room: he may ask", yh)
assert call(Y, {"op": "join", "id": VID})["code"] == "call_only"
voice_in(Y, room)
assert [l["id"] for l in lobbies_here(Y, room)] == [VID], "in the room: the Join button"
voice_out(Y)
assert call(X, {"op": "join", "id": VID})["ok"]
assert ex.route(lambda m: m["lobby"] == VID, "x keeps the voice room")["room"] == "main"
ok(requests.post(B + "/api/games/invite", headers=H(W), json={"lobby": VID, "users": [ZID]}))
assert call(Z, {"op": "join", "id": VID})["ok"], "invited from elsewhere"
assert ez.route(lambda m: m["lobby"] == VID and m["room"] == "lobby", "z gets the lobby's own voice room")["game_room"] is True
# anyone in this server: yuri may; olga (not in it) may not, unless invited
assert call(W, {"op": "set_join", "join": "open"})["code"] == "bad_join", "a voice room's lobby: the room, the server or invites"
assert call(W, {"op": "set_join", "join": "server"})["ok"]
assert entry(Y, ey, VID)["can_join"]
oe = entry(O, eo, VID)
assert not oe["can_join"] and oe["can_ask"] and oe["origin"] == {"kind": "private"}, ("olga sees it but not which server", oe)
assert call(O, {"op": "join", "id": VID})["code"] == "server_only"
assert requests.get(f"{B}/api/games/lobbies/{VID}", headers=H(O)).status_code == 404
assert call(Y, {"op": "join", "id": VID})["ok"]; call(Y, {"op": "leave"})
ok(requests.post(B + "/api/games/invite", headers=H(X), json={"lobby": VID, "users": [OID]}))
assert eo.got("GAME_INVITE")["lobby"] == VID, "any member invites to a server lobby"
assert call(O, {"op": "join", "id": VID})["ok"], "invites always work"
call(O, {"op": "leave"})
# a ban always applies, invited or not
bea = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "bea", "password": "pass-word-123"}))["token"]
BID = me(bea); eb = Ear(bea)
assert listed(bea, eb, VID)
ok(requests.put(f"{B}/api/guilds/{gid}/bans/{BID}", headers=H(A), json={"reason": "test"}))
assert not listed(bea, eb, VID)
eb.clear()
ok(requests.post(B + "/api/games/invite", headers=H(W), json={"lobby": VID, "users": [BID]}))
time.sleep(0.4)
assert not any(k == "GAME_INVITE" for k, _ in eb.hub), "no invite for someone banned from the server"
assert call(bea, {"op": "join", "id": VID})["code"] == "banned"
# invite only
assert call(W, {"op": "set_join", "join": "invite"})["ok"]
assert call(Y, {"op": "join", "id": VID})["code"] == "invite_only"
assert entry(Y, ey, VID)["can_ask"]
assert call(W, {"op": "set_join", "join": "call"})["ok"]
# kids join like anyone else (the game's rating and their guardian's limit apply)
voice_in(K, room)
assert [l["id"] for l in lobbies_here(K, room)] == [VID]
assert call(K, {"op": "join", "id": VID})["ok"]
call(K, {"op": "leave"}); voice_out(K)
# "Move this call to the lobby" from the room it started in: wren moves (the room is off for
# her); xena is asked and moves when she says OK; each goes back on their own
ROOMS[room] = [{"identity": u, "permission": {"can_subscribe": True, "can_publish": True}} for u in (WID, XID)]
for e in (ew, ex, ez): e.clear()
t9 = time.time()
assert call(W, {"op": "move_call"})["ok"]
rw = ew.route(lambda m: m["room"] == "lobby", "w moved to lobby voice")
assert rw["moved"] is True and rw["game_room"] is True and rw["call"] == room, rw
assert ex.got("GAME_ASK", lambda d: d["kind"] == "move")["lobby"] == VID
until(lambda: {b["identity"] for b in calls("UpdateParticipant", room, since=t9)} == {WID}, "the room off for wren only")
assert call(X, {"op": "voice_back", "on": False})["ok"]
assert ex.route(lambda m: m["room"] == "lobby", "x moved")["moved"] is True
assert set(ew.route(lambda m: set(m["hear"]) == {XID, ZID}, "w hears x and z")["hear"]) == {XID, ZID}
until(lambda: {b["identity"] for b in calls("UpdateParticipant", room, since=t9)} == {WID, XID}, "the room off for the movers")
for b in calls("UpdateParticipant", room, since=t9):
    # their voice is off in the room; camera and what they receive stay
    assert b["permission"]["canSubscribe"] is True and "MICROPHONE" not in b["permission"]["canPublishSources"], b
assert jwt_room(ok(token(W, VID))["token"]) == f"game-{VID}"
ex.clear(); t10 = time.time()
assert call(X, {"op": "voice_back", "on": True})["ok"]
rx = ex.route(lambda m: m["room"] == "main", "x back in the room")
assert rx["moved"] is False and rx["game_room"] is False
up = until(lambda: calls("UpdateParticipant", room, XID, since=t10), "the room on again for x")
assert up[0]["permission"]["canSubscribe"] is True, up
assert not calls("UpdateParticipant", room, WID, since=t10)
# wren hangs up and comes back while still in the lobby: the move ended with the call
ew.clear(); voice_out(W); voice_in(W, room)
assert ew.route(lambda m: m["room"] == "main", "w calls back: the room is normal")["moved"] is False
assert call(W, {"op": "move_call"})["ok"]
ew.route(lambda m: m["room"] == "lobby", "w moved again")
ew.clear(); t11 = time.time()
assert call(W, {"op": "voice_back", "on": True})["ok"]
assert ew.route(lambda m: m["room"] == "main", "w back")["moved"] is False
until(lambda: calls("UpdateParticipant", room, WID, since=t11), "the room on again for w")
# the lobby closes: the room's Join buttons go
ex.clear()
for t in (W, X, Z): call(t, {"op": "leave"})
ex.got("GAME_LOBBIES", lambda d: d["channel"] == room)
assert lobbies_here(X, room) == []
for t in (W, X): voice_out(t)

# ---- Games inside a server: open, the server's people, or invites
assert call(W, {"op": "host", "game": "plain", "origin": {"guild": ogid}})["code"] == "not_member"
assert call(W, {"op": "host", "game": "plain", "origin": {"guild": gid}, "join": "server"})["ok"]
G1 = lobby_of(ew, lambda l: l["origin"]["kind"] == "games")
assert G1["origin"]["guild"] == gid and G1["join"] == "server" and G1["join_options"] == ["open", "server", "invite"], G1
assert call(O, {"op": "join", "id": G1["id"]})["code"] == "server_only"
assert call(Y, {"op": "join", "id": G1["id"]})["ok"]
assert call(W, {"op": "set_join", "join": "open"})["ok"]
assert call(O, {"op": "join", "id": G1["id"]})["ok"]
for t in (W, Y, O): call(t, {"op": "leave"})
# Home → Games: open or invites
assert call(W, {"op": "host", "game": "plain"})["ok"]
G2 = lobby_of(ew, lambda l: l["origin"]["kind"] == "games" and l["origin"]["guild"] is None)
assert G2["join"] == "open" and G2["join_options"] == ["open", "invite"]
assert call(W, {"op": "set_join", "join": "server"})["code"] == "bad_join"
call(W, {"op": "leave"})

# ---- "Move this call to the lobby" from another call: the others there are asked to join
# the lobby and its voice
dm2 = ok(requests.post(B + "/api/users/@me/channels", headers=H(W), json={"recipient_id": YID}))["id"]
voice_in(W, dm2); voice_in(Y, dm2)
ew.clear()
assert call(W, {"op": "host", "game": "plain"})["ok"]
G3 = lobby_of(ew, lambda l: l["origin"]["kind"] == "games")["id"]
ey.clear()
assert call(W, {"op": "move_call"})["ok"]
a = ey.got("GAME_ASK", lambda d: d["kind"] == "call_move")
assert a["lobby"] == G3 and a["channel"] == dm2, a
call(W, {"op": "set_join", "join": "invite"})
assert call(Y, {"op": "join", "id": G3})["ok"], "asked: invited"
assert ey.route(lambda m: m["lobby"] == G3, "y's route")["game_room"] is True
for t in (W, Y): call(t, {"op": "leave"}); voice_out(t)

# ---- a party's game button, from its chat (nobody in its call): a lobby for the party's
# members, each asked; someone in the party who isn't friends with anyone sees it and joins;
# someone outside it sees it (not the party's name) and may ask
devin = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "devin", "password": "pass-word-123"}))["token"]
DVID = me(devin); ed = Ear(devin)
fam = ok(requests.post(B + "/api/parties", headers=H(W), json={"user_ids": [XID, DVID], "name": "Dad and Devin"}))["id"]
for e in (ew, ex, ed): e.clear()
assert call(W, {"op": "host", "game": "plain", "origin": fam})["ok"], "from the chat: no call needed"
FL = lobby_of(ew, lambda l: l["origin"]["channel"] == fam)
assert FL["join"] == "members" and FL["origin"]["kind"] == "party", FL
assert ed.got("GAME_ASK", lambda d: d["lobby"] == FL["id"])["kind"] == "bring", "devin is asked"
assert ex.got("GAME_ASK", lambda d: d["lobby"] == FL["id"])["kind"] == "bring"
de = entry(devin, ed, FL["id"])
assert de["can_join"] and de["origin"]["name"] == "Dad and Devin", de
assert [l["id"] for l in ok(requests.get(f"{B}/api/games/lobbies?channel={fam}", headers=H(devin)))["lobbies"]] == [FL["id"]], "the party's game button"
assert call(devin, {"op": "join", "id": FL["id"]})["ok"], "devin joins (no friends needed)"
call(devin, {"op": "leave"})
oe = entry(O, eo, FL["id"])
assert oe and not oe["can_join"] and oe["can_ask"] and oe["origin"] == {"kind": "private"}, oe
assert call(O, {"op": "join", "id": FL["id"]})["code"] == "members_only"
assert call(O, {"op": "host", "game": "plain", "origin": fam})["code"] == "not_in_call", "not in the party: no"
call(W, {"op": "leave"})

# ---- a party call is its lobby's voice until someone who isn't on it joins: then the people in
# the lobby talk in the lobby's room, and the one on the call who isn't playing is asked to follow
for t in (W, X, devin):
    call(t, {"op": "leave"}); voice_out(t)
for t in (W, X, devin): voice_in(t, fam)
for e in (ew, ex, ed, ez): e.clear()
assert call(W, {"op": "host", "game": "plain", "origin": fam, "bring": False})["ok"]
M = lobby_of(ew)["id"]
assert call(X, {"op": "join", "id": M})["ok"]
assert ex.route(lambda m: m["lobby"] == M, "x's route")["room"] == "main", "only people on the call: the call is the voice"
assert call(W, {"op": "set_join", "join": "open"})["ok"]
ed.clear()
assert call(Z, {"op": "join", "id": M})["ok"]
for e, who in ((ew, "w"), (ex, "x")):
    r = e.route(lambda m: m["lobby"] == M and m["room"] == "lobby", who + " moved to the lobby's voice")
    assert r["moved"] is True and r["merged"] is True and r["game_room"] is True, r
a = ed.got("GAME_ASK", lambda d: d["kind"] == "follow")
assert a["lobby"] == M and a["channel"] == fam and "and 1 other" in a["from_name"], a
assert call(Z, {"op": "voice_follow", "id": M, "on": True})["code"] == "not_in_call"
assert call(devin, {"op": "voice_follow", "id": M, "on": True})["ok"]
assert ed.route(lambda m: m["lobby"] == M and m["room"] == "lobby", "devin follows")["moved"] is True
assert jwt_room(ok(token(devin, M))["token"]) == f"game-{M}"
assert call(devin, {"op": "voice_follow", "id": M, "on": False})["ok"]
ed.route(lambda m: m.get("lobby") == M and m["room"] is None, "devin back on the call only")
ex.clear()
assert call(X, {"op": "voice_back", "on": True})["ok"]
assert ex.route(lambda m: m["lobby"] == M and m["room"] == "main", "x tapped back to the call")["moved"] is False
assert call(X, {"op": "voice_back", "on": False})["ok"]
ex.route(lambda m: m["lobby"] == M and m["room"] == "lobby", "x in the lobby's voice again")
ew.clear(); ex.clear()
assert call(Z, {"op": "leave"})["ok"]
for e, who in ((ew, "w"), (ex, "x")):
    assert e.route(lambda m: m["lobby"] == M and m["room"] == "main", who + " back on the call")["moved"] is False
for t in (W, X, devin):
    call(t, {"op": "leave"}); voice_out(t)

# ---- ratings: the Master Admin's highest (Teen by default) and a guardian's per kid
games_of = lambda t: [g["id"] for p in ok(requests.get(B + "/api/games", headers=H(t)))["packages"] if p["id"] == PK for g in p["games"]]
assert "grim" not in games_of(W) and "plain" in games_of(W), "Mature is off by default"
assert call(W, {"op": "host", "game": "grim"})["code"] == "rating"
assert requests.put(B + "/api/admin/settings", headers=H(A), json={"games_max_rating": "bogus"}).status_code == 400
ok(requests.put(B + "/api/admin/settings", headers=H(A), json={"games_max_rating": "ao"}))
assert "grim" in games_of(W)
rate = {g["id"]: g["rating"] for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PK for g in p["games"]}
assert rate == {"race": "e", "plain": "e", "grim": "m", "xxx": "ao"}, rate
ew.clear()
assert call(W, {"op": "host", "game": "grim"})["ok"]
GR = lobby_of(ew, lambda l: l["game"] == "grim")["id"]
call(W, {"op": "set_join", "join": "open"})
# kids: Everyone by default; the guardian raises it
assert "grim" not in games_of(K) and "plain" in games_of(K)
assert call(K, {"op": "join", "id": GR})["code"] == "rating"
assert not listed(K, ek, GR)
assert requests.post(f"{B}/api/kids/{KID}/settings", headers=H(A), json={"games_max_rating": "x"}).status_code == 400
ok(requests.post(f"{B}/api/kids/{KID}/settings", headers=H(A), json={"games_max_rating": "m"}))
assert "grim" in games_of(K)
assert call(K, {"op": "join", "id": GR})["ok"]
call(K, {"op": "leave"}); call(W, {"op": "leave"})
# Adults only: hidden from lists unless someone turns them on (and never for kids)
ew.clear()
assert call(W, {"op": "host", "game": "xxx"})["ok"]
AO = lobby_of(ew, lambda l: l["game"] == "xxx")["id"]
call(W, {"op": "set_join", "join": "open"})
assert entry(X, ex, AO) is None, "Adults only: hidden by default"
ex.clear(); call(X, {"op": "list_lobbies", "filters": {"adult": True}})
assert any(l["id"] == AO for l in ex.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"]), "turned on: shown"
assert not any(l["id"] == AO for l in ok(requests.get(B + "/api/games/lobbies", headers=H(X)))["lobbies"])
assert any(l["id"] == AO for l in ok(requests.get(B + "/api/games/lobbies?adult=true", headers=H(X)))["lobbies"])
ek.clear(); call(K, {"op": "list_lobbies", "filters": {"adult": True}})
assert not any(l["id"] == AO for l in ek.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"]), "never for a kid"
call(W, {"op": "leave"})
# ---- one voice at a time: a voice room or a lobby's own voice, never both (the lobby's own
# call is that lobby's voice); who's in voice (`in`) changes for everyone the moment it does
for t in (X, Y): call(t, {"op": "leave"}); voice_out(t)
lv_join = lambda t, l: requests.post(B + "/api/games/voice/join", headers=H(t), json={"lobby": l})
lv_leave = lambda t, l=None: ok(requests.post(B + "/api/games/voice/leave", headers=H(t), json={"lobby": l} if l else {}))
def is_in(e, lid, who, val, what):
    return e.wait(lambda m: m["op"] == "voice_rooms" and m["lobby"] == lid and who in m["people"] and m["people"][who].get("in") is val, what)
def voice_state(e, who, ch, what):
    return e.got("VOICE_STATE_UPDATE", lambda d: d["user_id"] == who and d.get("channel_id") == ch, timeout=8)
for e in (ex, ey): e.clear()
assert call(X, {"op": "host", "game": "plain"})["ok"]
P3 = lobby_of(ex, lambda l: l["game"] == "plain")["id"]
assert call(Y, {"op": "join", "id": P3})["ok"]
is_in(ey, P3, XID, False, "nobody's in voice yet")
assert lv_join(Z, P3).status_code == 403, "not in that lobby"
assert lv_join(X, "nope").status_code == 404
# xena is in the server's voice room, then joins lobby voice: she's out of the room
voice_in(X, room)
voice_state(ey, XID, room, "xena in the room")
for e in (ex, ey): e.clear()
r = ok(lv_join(X, P3))
assert r["left_call"] is True, r
voice_state(ey, XID, None, "everyone sees xena leave the room")
assert not any(v["user_id"] == XID for v in Ear(Y).ready["voice_states"]), "the server no longer lists her in the room"
is_in(ey, P3, XID, True, "xena in lobby voice")
assert ok(lv_join(Y, P3))["left_call"] is False, "yuri wasn't in a room"
is_in(ex, P3, YID, True, "yuri in lobby voice")
# xena joins the room again: her lobby voice ends (her apps are told), the lobby's list drops her
for e in (ex, ey): e.clear()
voice_in(X, room)
off = ex.wait(lambda m: m["op"] == "lobby_voice", "lobby voice off")
assert off["lobby"] == P3 and off["on"] is False and off["channel"] == room, off
is_in(ey, P3, XID, False, "xena off the lobby's voice list")
assert any(v["user_id"] == XID and v["channel_id"] == room for v in Ear(Y).ready["voice_states"]), "listed in the room"
# leaving lobby voice: off the list
for e in (ex, ey): e.clear()
lv_leave(Y, P3)
is_in(ex, P3, YID, False, "yuri left lobby voice")
voice_out(X)
for t in (X, Y): call(t, {"op": "leave"})
# a lobby started from the voice room: the room is its voice (joining lobby voice doesn't take
# you out of it); someone joining that room is in its voice; leaving the room updates it at once
voice_in(X, room)
for e in (ex, ey): e.clear()
assert call(X, {"op": "host", "game": "plain", "origin": room})["ok"]
P4 = lobby_of(ex, lambda l: l["game"] == "plain" and l["origin"]["channel"] == room)["id"]
voice_in(Y, room); assert call(Y, {"op": "join", "id": P4})["ok"]; voice_out(Y)
is_in(ex, P4, XID, True, "xena in the lobby's call")
is_in(ex, P4, YID, False, "yuri in no voice")
for e in (ex, ey): e.clear()
assert ok(lv_join(X, P4))["left_call"] is False, "the lobby's own call is its voice"
assert any(v["user_id"] == XID and v["channel_id"] == room for v in Ear(X).ready["voice_states"]), "still in the call"
voice_in(Y, room)
is_in(ex, P4, YID, True, "yuri joined the lobby's call: in its voice")
for e in (ex, ey): e.clear()
voice_out(Y)
is_in(ex, P4, YID, False, "yuri left the call: out of its voice at once")
for t in (X, Y): call(t, {"op": "leave"}); voice_out(t)
print("games voice ok")
