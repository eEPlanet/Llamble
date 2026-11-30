# Games module: installing signed packages, the game's web files, and lobbies (protocol
# llamble-lobby/1): host, list, join, ready, options, start, moves through the referee,
# per-player views, spectators (player view, free look, delay, who they can talk to), the
# end of a game, rematch, host handoff, leaving mid-game, the grace period and vote kick,
# computer players, clocks (referee events), seats for paid games (instance licenses,
# personal licenses and their guest seats, offering seats to the instance, the line), kids,
# linking to the store (tests/fake_store.py), one-click installs, suggestions, and removing
# a package.
# Needs LLAMBLE_GAME_GRACE_MS=1500, LLAMBLE_GAME_BOT_PAUSE_MS=200 and LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets them).
import base64, hashlib, io, json, os, sys, threading, time, zipfile, requests
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

def raw(k):
    return k.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)

def package(key, pid, paid=False, version="1.0.0", raw=False):
    """A store-signed .llgame holding the fake referee and a stand-in web client."""
    files = {
        "server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(),
        "client/web/index.html": b"<!doctype html><title>ttt</title>",
        "client/web/game.pck": b"\x00pck",
    }
    m = {
        "id": pid, "name": "Test Games", "studio": "Test", "publisher": "Test", "version": version, "protocol": 1,
        "games": [{
            "id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2, "names": ["X", "O"]},
            "bots": {"fill": True, "levels": [1, 2], "level_names": ["Easy", "Hard"]},
            "spectate": {"allowed": True, "free_look": True}, "kids_ok": True,
            "options": [{"key": "clock", "label": "Clock", "type": "choice", "default": 0,
                         "choices": [{"label": "None", "value": None}, {"label": "1 s", "value": {"initial_s": 1}}]},
                        {"key": "big", "label": "Big", "type": "bool", "default": False}],
            "server": "referee"}],
        "client": {"web": "client/web/index.html"},
        "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}},
        "files": {n: {"sha256": hashlib.sha256(d).hexdigest(), "size": len(d)} for n, d in files.items()},
        "encrypted": False, "format": "llgame/1",
    }
    if paid: m["license"] = "paid"
    if raw: return m, files
    mb = json.dumps(m).encode()
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("llamble-game.json", mb)
        z.writestr("llamble-game.sig", key.sign(mb).hex())
        for n, d in files.items():
            z.writestr("files/" + n, d)
    return buf.getvalue()

# ---- accounts
s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X, Y, Z = reg("wren"), reg("xena"), reg("yuri"), reg("zane")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
WID, XID, YID, ZID = me(W), me(X), me(Y), me(Z)

# ---- off by default
assert ok(requests.get(B + "/api/games", headers=H(W)))["enabled"] is False
assert requests.post(B + "/api/games/call", headers=H(W), json={"package": "x", "msg": {"op": "hello"}}).status_code == 403

store = fake_store.start(8188)
pub_key = store_key = fake_store.KEY
other_key = Ed25519PrivateKey.generate()

# ---- turning games on: only by linking a store account
r = requests.put(B + "/api/admin/settings", headers=H(A), json={"games_enabled": True})
assert r.status_code == 400 and "Llamble account" in r.text, r.text
assert requests.put(B + "/api/games/admin", headers=H(A), json={"enabled": True}).status_code == 400
assert requests.post(B + "/api/games/admin/link", headers=H(W), json={"server": B}).status_code == 403
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert link.startswith("http://127.0.0.1:8188/link?") and "state=" in link
back = requests.get(link, allow_redirects=False).headers["location"]
assert back.startswith(B + "/api/games/store/linked?")
# the link carries this Llamble's identity: its ID (a hash of its key, checked by the store),
# its address, and its address as the starting name; /api/instance says the same ID
inst = ok(requests.get(B + "/api/instance"))
assert len(inst["id"]) == 52 and fake_store.seen_link["id"] == inst["id"], fake_store.seen_link
assert fake_store.seen_link["address"] == B and fake_store.seen_link["name"] == B.split("://")[1]
assert "Linked" in requests.get(back).text
assert "old or was already used" in requests.get(back).text, "a link works once"
adm = ok(requests.get(B + "/api/games/admin", headers=H(A)))
assert adm["enabled"] and adm["linked"]["account"] == "boss@example.com"
assert requests.get(B + "/api/games/admin", headers=H(W)).status_code == 403

# ---- getting games: the store's list, one click for staff, suggestions from members
P = "test.games"
m, fs = package(None, P, raw=True)
fake_store.add("test-games", "Test Games", m, fs)
items = ok(requests.get(B + "/api/games/store", headers=H(W)))
assert items["manager"] is False and [i["slug"] for i in items["items"]] == ["test-games"] and items["items"][0]["installed"] is False
r = requests.post(B + "/api/games/store/install", headers=H(W), json={"slug": "test-games"})
assert r.status_code == 403 and "admin" in r.text
ok(requests.post(B + "/api/games/suggest", headers=H(W), json={"slug": "test-games", "title": "Test Games", "note": "for game night"}))
sug = ok(requests.get(B + "/api/games/admin", headers=H(A)))["suggestions"]
assert sug[0]["slug"] == "test-games" and sug[0]["by"] == "wren" and sug[0]["note"] == "for game night"
# admins can let someone else manage games
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"managers": ["zane"]}))
assert ok(requests.get(B + "/api/games/store", headers=H(Z)))["manager"] is True
assert requests.put(B + "/api/games/admin", headers=H(A), json={"managers": ["nobody"]}).status_code == 400
info = ok(requests.post(B + "/api/games/store/install", headers=H(Z), json={"slug": "test-games"}))
assert info["id"] == P and info["version"] == "1.0.0"
assert ok(requests.get(B + "/api/games/admin", headers=H(A)))["suggestions"] == [], "installing clears its suggestions"
assert ok(requests.get(B + "/api/games/store", headers=H(W)))["items"][0]["installed"] is True
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"managers": []}))

# ---- installing from a file: only staff, only store-signed, nothing tampered
assert requests.post(B + "/api/games/packages", headers=H(W), data=package(pub_key, P)).status_code == 403
r = requests.post(B + "/api/games/packages", headers=H(A), data=package(other_key, P))
assert r.status_code == 400 and "Llamble Store" in r.text, r.text
bad = bytearray(package(pub_key, P)); zf = zipfile.ZipFile(io.BytesIO(bytes(bad)))
tampered = io.BytesIO()
with zipfile.ZipFile(tampered, "w") as z:
    for n in zf.namelist():
        d = zf.read(n)
        z.writestr(n, d + b"!" if n == "files/client/web/index.html" else d)
r = requests.post(B + "/api/games/packages", headers=H(A), data=tampered.getvalue())
assert r.status_code == 400 and "changed" in r.text, r.text
info = ok(requests.post(B + "/api/games/packages", headers=H(A), data=package(pub_key, P)))
assert info["publisher"] == "Test" and info["version"] == "1.0.0"
g = ok(requests.get(B + "/api/games", headers=H(W)))
assert g["enabled"] and g["packages"][0]["id"] == P and g["packages"][0]["games"][0]["id"] == "ttt" and g["packages"][0]["free"]

# ---- the game's web files: a signed address; never the referee
url = ok(requests.post(f"{B}/api/games/play/{P}", headers=H(W)))["url"]
r = requests.get(B + url)
assert r.status_code == 200 and b"ttt" in r.content and r.headers["access-control-allow-origin"] == "*", r.status_code
assert requests.get(B + url.replace("index.html", "game.pck")).status_code == 200
assert requests.get(B + url.replace("client/web/index.html", "server/linux/ref")).status_code == 404
tok = url.split("/")[3]
assert requests.get(B + url.replace(tok, tok[:-2] + "xx")).status_code == 404

# ---- gateway listeners
class Ear:
    def __init__(self, t):
        self.t = t; self.ev = []; self.open()
    def open(self):
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + self.t)
        self.ws.recv()
        self.alive = True
        threading.Thread(target=self.loop, daemon=True).start()
    def loop(self):
        ws = self.ws
        while self.alive:
            try:
                m = json.loads(ws.recv())
            except Exception:
                return
            if m.get("t") in ("GAME", "GAME_INVITE"):
                self.ev.append(m)
    def close(self):
        self.alive = False; self.ws.close()
    def game(self):
        return [e["d"]["msg"] for e in self.ev if e["t"] == "GAME"]
    def wait(self, pred, what, timeout=6):
        end = time.time() + timeout
        while time.time() < end:
            for m in self.game():
                if pred(m): return m
            time.sleep(0.05)
        raise AssertionError(f"timed out waiting for {what}: {self.game()[-4:]}")
    def last(self, op):
        ms = [m for m in self.game() if m["op"] == op]
        return ms[-1] if ms else None
    def clear(self):
        self.ev.clear()

ew, ex, ey, ez = Ear(W), Ear(X), Ear(Y), Ear(Z)
def call(t, msg, pkg=P):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": pkg, "msg": msg}))

# ---- host, list, join
assert call(W, {"op": "host", "game": "nope"})["code"] == "bad_game"
assert call(W, {"op": "host", "game": "ttt", "options": {"big": "x"}, "settings": {"delay_s": 31}})["ok"]
lob = ew.wait(lambda m: m["op"] == "lobby", "lobby")["lobby"]
assert lob["host"] == WID and lob["members"][0]["slot"] == 0 and lob["options"] == {"clock": None, "big": False} and lob["settings"]["delay_s"] == 0
LID = lob["id"]
call(X, {"op": "list_lobbies", "filters": {"game": "ttt"}})
lst = ex.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"]
assert [l["id"] for l in lst] == [LID] and lst[0]["host_name"] == "wren" and lst[0]["slots_free"] == 1 and lst[0]["settings"]["spectators"] is True
call(X, {"op": "join", "id": LID})
lob = ex.wait(lambda m: m["op"] == "lobby" and len(m["lobby"]["members"]) == 2, "joined")["lobby"]
xm = next(m for m in lob["members"] if m["user"] == XID)
assert xm["slot"] == 1 and xm["ready"] is False and lob["you"] == XID
# a guest can't do host things; start waits for ready; options reset ready
assert call(X, {"op": "start"})["code"] == "not_host"
assert call(W, {"op": "start"})["code"] == "not_ready"
call(X, {"op": "ready", "on": True})
assert call(W, {"op": "set_option", "key": "clock", "value": {"initial_s": 99}})["code"] == "bad_option"
call(W, {"op": "set_option", "key": "big", "value": True})
lob = ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["options"]["big"] is True, "option")["lobby"]
assert not next(m for m in lob["members"] if m["user"] == XID)["ready"], "changing an option makes guests confirm again"
call(X, {"op": "ready", "on": True})
assert call(X, {"op": "pick_slot", "slot": 0})["code"] == "taken"

# ---- a spectator, before the start
call(Y, {"op": "join", "id": LID, "spectate": True})
ey.wait(lambda m: m["op"] == "lobby" and any(x["user"] == YID and x["spectator"] for x in m["lobby"]["members"]), "spectating")

# ---- play
ew.clear(); ex.clear(); ey.clear()
assert call(W, {"op": "start"})["ok"]
sw = ew.wait(lambda m: m["op"] == "start", "start w"); sx = ex.wait(lambda m: m["op"] == "start", "start x")
sy = ey.wait(lambda m: m["op"] == "start", "start y")
assert sw["slot"] == 0 and sx["slot"] == 1 and sy["slot"] is None and sw["slots"] == ["wren", "xena"] and sw["options"]["big"]
vw = ew.wait(lambda m: m["op"] == "view", "view w")
assert vw["view"]["seat"] == 0 and vw["view"]["state"]["legal"], "the player to move sees their legal moves"
vx = ex.wait(lambda m: m["op"] == "view", "view x")
assert "legal" not in vx["view"]["state"], "only your own view"
vy = ey.wait(lambda m: m["op"] == "view", "view y")
assert vy["of"] == "public" and vy["view"]["seat"] is None
assert call(X, {"op": "action", "action": {"type": "move", "cell": 4}})["code"] == "illegal"
assert call(Y, {"op": "action", "action": {"type": "move", "cell": 4}})["code"] == "watching"
assert call(W, {"op": "action", "slot": 1, "action": {"type": "move", "cell": 4}})["code"] == "bad_slot"
call(W, {"op": "action", "action": {"type": "move", "cell": 0}})
ex.wait(lambda m: m["op"] == "view" and m["view"]["moves"] == 1, "x sees the move")
assert call(X, {"op": "action", "action": {"type": "move", "cell": 0}})["code"] == "illegal"

# spectators: player view, free look only when the host allows, and the delay
call(Y, {"op": "watch", "of": 1})
assert ey.wait(lambda m: m["op"] == "view" and m["of"] == 1, "player view")["view"]["seat"] == 1
assert call(Y, {"op": "watch", "of": "all"})["code"] == "no_free_look"
call(W, {"op": "set_setting", "key": "free_look", "value": True})
assert call(Y, {"op": "watch", "of": "all"})["ok"]
ey.wait(lambda m: m["op"] == "view" and m["of"] == "all", "free look")
# who can talk to whom: spectators and players apart, unless the host lets them talk
ew.clear(); ex.clear(); ey.clear()
call(Y, {"op": "chat", "text": "nice"}); call(W, {"op": "chat", "text": "gl"})
ex.wait(lambda m: m["op"] == "chat" and m["text"] == "gl", "player chat")
ey.wait(lambda m: m["op"] == "chat" and m["text"] == "nice", "spectator chat")
time.sleep(0.3)
assert not any(m["op"] == "chat" and m["text"] == "nice" for m in ew.game() + ex.game()), "spectators don't reach players"
assert not any(m["op"] == "chat" and m["text"] == "gl" for m in ey.game()), "players don't reach spectators"
call(W, {"op": "set_setting", "key": "talk_to_players", "value": True})
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["settings"]["talk_to_players"], "talk on")["lobby"]
assert lob["settings"]["free_look"] is False, "talking to players turns free look off"
call(Y, {"op": "chat", "text": "hi all"})
ew.wait(lambda m: m["op"] == "chat" and m["text"] == "hi all", "spectator reaches players")
call(W, {"op": "set_setting", "key": "talk_to_players", "value": False})
# a 30 s delay: the spectator doesn't see the next move yet
call(W, {"op": "set_setting", "key": "delay_s", "value": 30})
ey.clear()
call(X, {"op": "action", "action": {"type": "move", "cell": 3}})
ew.wait(lambda m: m["op"] == "view" and m["view"]["moves"] == 2, "players see it now")
time.sleep(0.8)
assert not any(m["op"] == "view" for m in ey.game()), "spectators see it later"
call(W, {"op": "set_setting", "key": "delay_s", "value": 0})

# finish: wren wins
call(W, {"op": "action", "action": {"type": "move", "cell": 1}})
call(X, {"op": "action", "action": {"type": "move", "cell": 4}})
call(W, {"op": "action", "action": {"type": "move", "cell": 2}})
end = ex.wait(lambda m: m["op"] == "ended", "ended")
assert end["outcome"]["winners"] == [0]
ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["state"] == "ended", "lobby ended")
assert call(X, {"op": "rematch"})["code"] == "not_host"
ex.clear()
call(W, {"op": "rematch"})
ex.wait(lambda m: m["op"] == "view" and m["view"]["moves"] == 0, "rematch")

# hello again (a reloaded game frame) gets the lobby, the start and the view
ex.clear()
call(X, {"op": "hello"})
ex.wait(lambda m: m["op"] == "lobby", "hello lobby"); ex.wait(lambda m: m["op"] == "start", "hello start"); ex.wait(lambda m: m["op"] == "view", "hello view")

# the host leaves mid-game: they resign, the host role passes to xena
ex.clear()
call(W, {"op": "leave"})
assert ex.wait(lambda m: m["op"] == "ended", "resigned")["outcome"]["winners"] == [1]
lob = ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == XID, "handoff")["lobby"]
assert WID not in [m["user"] for m in lob["members"]]

# computer players and a clock (a referee event ends the game)
call(X, {"op": "add_bot", "slot": 0, "level": 1})
assert call(X, {"op": "add_bot", "slot": 1, "level": 1})["code"] == "taken"
call(X, {"op": "set_option", "key": "clock", "value": {"initial_s": 1}})
ex.clear()
call(X, {"op": "rematch"})
v = ex.wait(lambda m: m["op"] == "view", "the game started")["view"]
assert v["moves"] == 0, "the computer moves on its own, a moment later (so the move shows)"
v = ex.wait(lambda m: m["op"] == "view" and m["view"]["moves"] == 1, "bot moved")["view"]
assert v["state"]["cells"][0] == 0, "the computer (X) opened"
end = ex.wait(lambda m: m["op"] == "ended", "clock ran out", timeout=8)
assert end["outcome"]["reason"] == "time" and end["outcome"]["winners"] == [0]
call(X, {"op": "set_option", "key": "clock", "value": None})

# ---- the grace period and vote kick
call(X, {"op": "kick", "user": "bot0"})
call(Y, {"op": "spectate", "on": False})
lob = ey.wait(lambda m: m["op"] == "lobby" and any(x["user"] == YID and x["slot"] == 0 for x in m["lobby"]["members"]), "yuri plays")["lobby"]
call(Z, {"op": "join", "id": LID})
ez.wait(lambda m: m["op"] == "lobby", "zane in")
ey.close()  # yuri's app closes
ex.wait(lambda m: m["op"] == "lobby" and any(x["user"] == YID and x["away"] for x in m["lobby"]["members"]), "away")
assert call(Z, {"op": "vote_kick", "user": XID})["code"] == "not_away"
ey.open()   # back within the grace period
ex.wait(lambda m: m["op"] == "lobby" and any(x["user"] == YID and not x["away"] for x in m["lobby"]["members"]), "back")
ey.close()
time.sleep(0.3)
ex.clear()
call(X, {"op": "vote_kick", "user": YID})
lob = ex.wait(lambda m: m["op"] == "lobby" and YID not in [x["user"] for x in m["lobby"]["members"]], "voted out")["lobby"]
ey.open()
time.sleep(2.0)
# zane closes and doesn't come back: out after the grace period
ex.clear()
ez.close()
ex.wait(lambda m: m["op"] == "lobby" and any(x["user"] == ZID and x["away"] for x in m["lobby"]["members"]), "zane away")
ex.wait(lambda m: m["op"] == "lobby" and ZID not in [x["user"] for x in m["lobby"]["members"]], "grace ran out", timeout=6)
ez.open()
call(X, {"op": "leave"})
time.sleep(0.2)
call(W, {"op": "list_lobbies", "filters": {}})
assert ew.wait(lambda m: m["op"] == "lobby_list", "empty list")["lobbies"] == [], "the last one out closes the lobby"

# ---- invite only, hidden, kids
call(W, {"op": "host", "game": "ttt", "privacy": "hidden"})
LID2 = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["privacy"] == "hidden", "hidden")["lobby"]["id"]
ex.clear(); call(X, {"op": "list_lobbies", "filters": {}})
assert ex.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"] == [], "hidden lobbies aren't listed"
assert call(X, {"op": "join", "id": LID2})["code"] == "invite_only"
ok(requests.post(B + "/api/games/invite", headers=H(W), json={"lobby": LID2, "users": [XID]}))
end = time.time() + 3
while not any(e["t"] == "GAME_INVITE" for e in ex.ev) and time.time() < end: time.sleep(0.05)
inv_ev = next(e for e in ex.ev if e["t"] == "GAME_INVITE")["d"]
assert inv_ev["lobby"] == LID2 and inv_ev["from_name"] == "wren"
assert call(X, {"op": "join", "id": LID2})["ok"]
assert call(Y, {"op": "host", "game": "ttt", "origin": "nowhere"})["code"] == "not_in_call"
call(X, {"op": "leave"}); call(W, {"op": "leave"})

# ---- seats for a paid game
PP = "test.paid"
ok(requests.post(B + "/api/games/packages", headers=H(A), data=package(pub_key, PP, paid=True)))
assert call(W, {"op": "host", "game": "ttt"}, PP)["code"] == "no_seat", "no licenses: no seats"
ew.wait(lambda m: m["op"] == "seat" and m["state"] == "waiting", "wren in line")
call(W, {"op": "leave"}, PP)
def lic(lid, seats, for_, min_seats=1):
    return fake_store.license(lid, PP, seats, min_seats, for_)
forged = lic("L1", 5, "instance"); forged["sig"] = base64.b64encode(other_key.sign(forged["payload"].encode())).decode()
assert requests.post(B + "/api/games/licenses", headers=H(A), json=forged).status_code == 400
assert requests.post(B + "/api/games/licenses", headers=H(W), json=lic("L1", 1, "instance")).status_code == 403
ok(requests.post(B + "/api/games/licenses", headers=H(A), json=lic("L1", 1, "instance")))
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)
assert pk["seats"]["total"] == 1 and pk["seats"]["open"] == 1
ew.clear()
call(W, {"op": "host", "game": "ttt"}, PP)
PL = ew.wait(lambda m: m["op"] == "lobby", "paid lobby")["lobby"]["id"]
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(X)))["packages"] if p["id"] == PP)
assert pk["seats"]["open"] == 0
# no seat left: xena joins but waits in line (in the lobby, no slot)
ex.clear()
call(X, {"op": "join", "id": PL}, PP)
assert ex.wait(lambda m: m["op"] == "seat", "line")["position"] == 1
lob = ex.wait(lambda m: m["op"] == "lobby", "waiting member")["lobby"]
xm = next(m for m in lob["members"] if m["user"] == XID)
assert xm["waiting"] and xm["slot"] is None
assert call(X, {"op": "pick_slot", "slot": 1}, PP)["code"] == "no_seat"
# yuri has his own license: he gets in on it
ok(requests.post(B + "/api/games/licenses", headers=H(Y), json=lic("L2", 1, "personal")))
assert requests.post(B + "/api/games/licenses", headers=H(Z), json=lic("L2", 1, "personal")).status_code == 400, "someone else's license"
ey.clear()
call(Y, {"op": "join", "id": PL}, PP)
lob = ey.wait(lambda m: m["op"] == "lobby" and any(x["user"] == YID for x in m["lobby"]["members"]), "yuri in")["lobby"]
assert next(m for m in lob["members"] if m["user"] == YID)["slot"] == 1
# wren leaves: her seat goes to the front of the line (xena), who joins automatically
ex.clear()
call(W, {"op": "leave"}, PP)
ex.wait(lambda m: m["op"] == "seat" and m["state"] == "held", "seat handed over")
lob = ex.wait(lambda m: m["op"] == "lobby" and any(x["user"] == XID and not x["waiting"] for x in m["lobby"]["members"]), "xena seated")["lobby"]
assert lob["host"] == YID or lob["host"] == XID
assert next(m for m in lob["members"] if m["user"] == XID)["slot"] == 0
# spectators hold no seat: xena watches, and wren can get a seat again
call(X, {"op": "spectate", "on": True}, PP)
ew.clear()
call(W, {"op": "join", "id": PL}, PP)
lob = ew.wait(lambda m: m["op"] == "lobby" and any(x["user"] == WID for x in m["lobby"]["members"]), "wren back")["lobby"]
assert not next(m for m in lob["members"] if m["user"] == WID)["waiting"]

# ---- a personal license sold with 2 seats: you and one guest; a pack offered to the instance
for e in (ew, ex, ey, ez): e.clear()
for t in (W, X, Y): call(t, {"op": "leave"}, PP)
ok(requests.post(B + "/api/games/licenses", headers=H(Z), json=lic("L3", 25, "personal", min_seats=2)))
call(Z, {"op": "host", "game": "ttt"}, PP)
ZL = ez.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == ZID, "zane hosts on his own license")["lobby"]["id"]
call(W, {"op": "join", "id": ZL}, PP)
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["id"] == ZL and any(x["user"] == WID for x in m["lobby"]["members"]), "wren in zane's lobby")["lobby"]
# (the instance seat is free again, so wren may be on it; fill it so the guest seat is tested)
call(Y, {"op": "join", "id": ZL}, PP)
lob = ey.wait(lambda m: m["op"] == "lobby" and m["lobby"]["id"] == ZL and len(m["lobby"]["members"]) == 3, "yuri in")["lobby"]
seated = [x for x in lob["members"] if not x["waiting"] and not x["spectator"]]
assert len(seated) == 3, lob["members"]
call(X, {"op": "join", "id": ZL}, PP)
ex.wait(lambda m: m["op"] == "seat" and m["state"] == "waiting", "no seats left for xena")
# zane offers his 25-pack to the instance; until staff accept it, it's still his (2 seats)
ok(requests.post(B + "/api/games/licenses/L3", headers=H(Z), json={"action": "offer"}))
assert requests.post(B + "/api/games/licenses/L3", headers=H(W), json={"action": "accept"}).status_code == 403
mine = ok(requests.get(B + "/api/games/licenses", headers=H(A)))["licenses"]
assert any(l["id"] == "L3" and l["lent"] == "offered" and l["owner_name"] == "zane" for l in mine)
ex.clear()
ok(requests.post(B + "/api/games/licenses/L3", headers=H(A), json={"action": "accept"}))
ex.wait(lambda m: m["op"] == "seat" and m["state"] == "held", "accepted pack: seats for everyone")
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)
assert pk["seats"]["total"] == 26, pk["seats"]
ok(requests.post(B + "/api/games/licenses/L3", headers=H(Z), json={"action": "take_back"}))
for t in (W, X, Y, Z): call(t, {"op": "leave"}, PP)

# ---- removing a package closes its lobbies
call(W, {"op": "host", "game": "ttt"}, PP)
ew.clear()
time.sleep(0.3)
ok(requests.delete(f"{B}/api/games/packages/{PP}", headers=H(A)))
assert ew.wait(lambda m: m["op"] == "kicked", "removed")["reason"].startswith("The game was removed")
assert call(W, {"op": "hello"}, PP)["code"] == "not_installed"
# ---- unlinking turns games off
ok(requests.post(B + "/api/games/admin/unlink", headers=H(A)))
assert ok(requests.get(B + "/api/games", headers=H(W)))["enabled"] is False
for e in (ew, ex, ey, ez):
    e.close()
store.shutdown()
print("games ok")
