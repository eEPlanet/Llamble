# Games module: installing signed packages, the game's web files, and lobbies (protocol
# llamble-lobby/1): host, list, join, ready, options, start, moves through the referee,
# per-player views, spectators (player view, free look, delay, who they can talk to), the
# end of a game, rematch, host handoff, leaving mid-game, the grace period and vote kick,
# computer players, clocks (referee events), seats for paid games (members link their own
# Llamble accounts: their copies synced as personal licenses with guest seats, seat packs lent
# to the instance and accepted, taken back here or at the store, one Llamble at a time,
# unlinking; no license files by hand; the line), kids,
# linking to the store (tests/fake_store.py), one-click installs, suggestions, and removing
# a package. Lobbies v2: the game's status, the next-up queue and its rotations (winner stays,
# everyone rotates, just watch), tournaments (single elimination with and without a bye, round
# robin), stats, leaderboards, levels and achievements, and the ways spectators may watch.
# Teams and roles for referee games (pick_team, move_member, team names, balance, computer
# players by role, required roles, the referee's create gets teams and roles, per-slot views),
# and session blobs (limits, the referee deciding who may read them, deleted with the session).
# Join rules for lobbies from Games (open, invite only, a server's people; lists only show what
# you may join or watch; invites; kids only when invited, their own lobbies invite only).
# Needs LLAMBLE_GAME_ACCOUNT_SYNC_S=2, LLAMBLE_GAME_GRACE_MS=1500, LLAMBLE_GAME_BOT_PAUSE_MS=200, LLAMBLE_GAME_MATCH_PAUSE_MS=300
# and LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets them).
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
        "art/first_win.png": b"\x89PNG\r\n\x1a\nfake",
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
            "server": "referee"},
            # the same referee as a competitive game, with stats, achievements and levels
            {"id": "duel", "name": "Duel", "slots": {"min": 2, "max": 2, "names": ["X", "O"]}, "competitive": True,
             "spectate": {"allowed": True, "modes": ["feed", "follow"]}, "kids_ok": True, "options": [], "server": "referee",
             "stats": [{"id": "marks", "name": "Marks", "kind": "sum"}, {"id": "xp", "name": "XP", "kind": "sum"},
                       {"id": "fastest_win", "name": "Fastest win", "kind": "min", "higher_is_better": False, "format": "time"},
                       {"id": "bogus", "name": "Bogus", "kind": "count"}],
             "achievements": [{"id": "first_win", "name": "First win", "description": "Win a game", "picture": "art/first_win.png", "goal": {"stat": "wins", "value": 1}},
                              {"id": "veteran", "name": "Veteran", "description": "Play 100 games", "goal": {"stat": "games_played", "value": 100}},
                              {"id": "three_in_a_row", "name": "Three in a row", "goal": "game"},
                              {"id": "secret_one", "name": "Hidden thing", "description": "Never shown until unlocked", "goal": "game", "hidden": True}],
             "levels": {"stat": "xp", "per_level": 50}}],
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

assert requests.post(B + "/api/games/account/link", headers=H(W), json={"server": B}).status_code == 400, "the Master Admin links this Llamble first"
assert ok(requests.get(B + "/api/games/account", headers=H(W)))["games_on"] is False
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

# ---- the Master Admin decides: only they link or unlink; admins manage games only if allowed
V = reg("vic")
VID = me(V)
ok(requests.post(f"{B}/api/admin/users/{VID}/role", headers=H(A), json={"role": "admin"}))
assert requests.post(B + "/api/games/admin/link", headers=H(V), json={"server": B}).status_code == 403, "only the Master Admin links"
assert requests.post(B + "/api/games/admin/unlink", headers=H(V)).status_code == 403
assert requests.get(B + "/api/games/admin", headers=H(V)).status_code == 403, "admins only when allowed"
assert ok(requests.get(B + "/api/games", headers=H(V)))["manager"] is False
a = ok(requests.get(B + "/api/games/admin", headers=H(A)))
assert a["master"] is True and a["admins_manage"] is False and a["managers_approve"] is False
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"admins_manage": True}))
assert ok(requests.get(B + "/api/games", headers=H(V)))["manager"] is True
ok(requests.put(B + "/api/games/admin", headers=H(V), json={"autojoin": True}))
assert requests.put(B + "/api/games/admin", headers=H(V), json={"managers": ["vic"]}).status_code == 403, "only the Master Admin names managers"
assert requests.put(B + "/api/games/admin", headers=H(V), json={"admins_manage": False}).status_code == 403
assert requests.post(B + "/api/games/admin/unlink", headers=H(V)).status_code == 403, "allowed admins still can't unlink"
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"admins_manage": False}))
assert requests.get(B + "/api/games/admin", headers=H(V)).status_code == 403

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
            if m.get("t") in ("GAME", "GAME_INVITE", "GAME_ASK"):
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
# Start opens the game for both players (open_game, for the app), not for the spectator
assert ew.wait(lambda m: m["op"] == "open_game", "open w")["session"] == sw["session"]
assert ex.wait(lambda m: m["op"] == "open_game", "open x")["lobby"] == LID
vw = ew.wait(lambda m: m["op"] == "view", "view w")
assert vw["view"]["seat"] == 0 and vw["view"]["state"]["legal"], "the player to move sees their legal moves"
vx = ex.wait(lambda m: m["op"] == "view", "view x")
assert "legal" not in vx["view"]["state"], "only your own view"
vy = ey.wait(lambda m: m["op"] == "view", "view y")
assert vy["of"] == "public" and vy["view"]["seat"] is None
assert not any(m["op"] == "open_game" for m in ey.game()), "a spectator isn't pulled into the game"
# a reconnect whose open game already has this match: no second start, but where things stand
ex.clear()
call(X, {"op": "hello", "resync": True, "lobby": LID, "session": sw["session"]})
assert ex.wait(lambda m: m["op"] == "view", "the view again after a reconnect")["view"]["seat"] == 1
assert not any(m["op"] == "start" for m in ex.game()), "no second start for the same match"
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
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["settings"]["free_look"], "free look on")["lobby"]
assert lob["settings"]["spectate_modes"] == ["feed", "follow", "free"], "an old manifest's free_look flag is the free mode"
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
# zane's app still shows the lobby (it never heard while it was away): its hello after the
# reconnect says he's out
ez.clear()
call(Z, {"op": "hello", "resync": True, "lobby": LID})
assert ez.wait(lambda m: m["op"] == "lobby", "out after a reconnect")["lobby"] == {}
call(X, {"op": "leave"})
time.sleep(0.2)
call(W, {"op": "list_lobbies", "filters": {}})
assert ew.wait(lambda m: m["op"] == "lobby_list", "empty list")["lobbies"] == [], "the last one out closes the lobby"

# ---- lobbies v2: the game's status
TOK = {WID: W, XID: X, YID: Y, ZID: Z}
EAR = {WID: ew, XID: ex, YID: ey, ZID: ez}
def mem(lob, uid): return next((x for x in lob["members"] if x["user"] == uid), None)
def slot_of(lob, uid): return (mem(lob, uid) or {}).get("slot")
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "host", "game": "duel"})
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"].get("game") == "duel", "duel lobby")["lobby"]
DL = lob["id"]
assert lob["rotation"] == "hold" and lob["queue"] == [] and lob["status"] is None and lob["slots_max"] == 2
assert lob["settings"]["spectate_modes"] == ["feed", "follow"] and lob["settings"]["free_look"] is False
call(W, {"op": "set_status", "line": "Round 1 " + "x" * 300, "fields": {"k%02d" % i: i for i in range(20)}})
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["status"], "status")["lobby"]
assert len(lob["status"]["line"]) == 100 and len(lob["status"]["fields"]) == 8 and lob["status"]["fields"]["k00"] == "0", lob["status"]
assert call(W, {"op": "set_status", "line": "x", "picture": "https://example.com/p.png"})["code"] == "bad_status"
call(W, {"op": "set_status", "line": "Classic · first to three", "fields": {"mode": "classic", "round": 1}, "picture": "client/web/map.png"})
lob = ew.wait(lambda m: m["op"] == "lobby" and (m["lobby"]["status"] or {}).get("fields", {}).get("mode") == "classic", "status 2")["lobby"]
assert lob["status"]["picture"] == "client/web/map.png" and lob["status"]["fields"]["round"] == "1"
call(X, {"op": "list_lobbies", "filters": {"game": "duel"}})
li = ex.wait(lambda m: m["op"] == "lobby_list" and m["lobbies"], "list with status")["lobbies"][0]
assert li["status"]["line"] == "Classic · first to three" and li["slots_max"] == 2 and li["can_join"] and li["can_watch"] and li["queue"] == 0

# ---- the next-up queue: more people than slots
for t in (X, Y, Z): call(t, {"op": "join", "id": DL})
lob = ez.wait(lambda m: m["op"] == "lobby" and len(m["lobby"]["members"]) == 4, "four in")["lobby"]
assert slot_of(lob, XID) == 1 and lob["queue"] == [YID, ZID], lob["queue"]
assert mem(lob, YID)["queue"] == 1 and mem(lob, ZID)["queue"] == 2
assert call(X, {"op": "set_status", "line": "hi"})["ok"], "a player may set the status"
assert call(Y, {"op": "set_status", "line": "hi"})["code"] == "not_player"
assert call(X, {"op": "set_rotation", "rotation": "winner_stays"})["code"] == "not_host"
assert call(W, {"op": "set_rotation", "rotation": "sideways"})["code"] == "bad_rotation"
call(W, {"op": "set_status", "line": "Classic", "fields": {"mode": "classic"}})
call(W, {"op": "set_rotation", "rotation": "winner_stays"})
call(X, {"op": "ready", "on": True})
def ended_lobby(ear, timeout=6):
    "the lobby right after the round's end (anything older came before the ended event)"
    end = time.time() + timeout
    while time.time() < end:
        g = ear.game()
        i = next((i for i, m in enumerate(g) if m["op"] == "ended"), None)
        if i is not None:
            for m in g[i + 1:]:
                if m["op"] == "lobby": return m["lobby"]
        time.sleep(0.05)
    raise AssertionError("no lobby after the end: %s" % g[-4:])
def play(a, b):
    "slot 0 (a) wins: three in a row"
    for t, c in ((a, 0), (b, 3), (a, 1), (b, 4), (a, 2)):
        r = call(TOK[t], {"op": "action", "action": {"type": "move", "cell": c}}); assert r["ok"], r
for e in (ew, ex, ey, ez): e.clear()
assert call(W, {"op": "start"})["ok"]
play(WID, XID)
lob = ended_lobby(ew)
# winner stays: wren keeps her slot, xena goes to the back of the queue, yuri comes in
assert slot_of(lob, WID) == 0 and slot_of(lob, YID) == 1 and slot_of(lob, XID) is None, lob["members"]
assert lob["queue"] == [ZID, XID], lob["queue"]
assert mem(lob, YID)["ready"], "coming in from the queue counts as ready"
# stats, a level and achievements came with the result
st = ew.wait(lambda m: m["op"] == "stats", "stats")
assert st["match"]["wins"] == 1 and st["match"]["marks"] == 3 and st["match"]["xp"] == 30 and st["totals"]["wins"] == 1 and st["mode"] == "classic"
assert "bogus" not in st["match"] and st["level"] == 1 and st["verified"]
got = {m["id"] for m in ew.game() if m["op"] == "achievement"}
assert got == {"first_win", "three_in_a_row"}, got
assert not any(m["op"] == "achievement" for m in ex.game()), "the loser unlocked nothing"
# "Just watch": out of the queue, seat kept
call(X, {"op": "queue_leave"})
lob = ex.wait(lambda m: m["op"] == "lobby" and mem(m["lobby"], XID)["sitting_out"], "just watch")["lobby"]
assert lob["queue"] == [ZID] and not mem(lob, XID)["spectator"]
# everyone rotates: both players leave, the queue fills both slots
call(W, {"op": "set_rotation", "rotation": "everyone_rotates"})
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "rematch"})
play(WID, YID)
lob = ended_lobby(ew)
assert slot_of(lob, ZID) == 0 and slot_of(lob, WID) == 1 and slot_of(lob, YID) is None and lob["queue"] == [YID], (lob["members"], lob["queue"])
call(X, {"op": "queue_join"})
lob = ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["queue"] == [YID, XID], "back in the queue")["lobby"]
# rematch uses the queue: zane (slot 0) beats wren
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "rematch"})
play(ZID, WID)
lob = ended_lobby(ew)
assert slot_of(lob, ZID) is None and slot_of(lob, WID) is None and {slot_of(lob, YID), slot_of(lob, XID)} == {0, 1}, (lob["members"], lob["queue"])

# ---- tournaments: four players, single elimination, no byes
assert call(W, {"op": "tournament_create", "format": "swiss"})["code"] == "bad_tournament"
call(W, {"op": "tournament_create", "format": "single", "seeding": "join", "best_of": 1})
tt = ew.wait(lambda m: m["op"] == "tournament" and m["tournament"], "tournament set up")["tournament"]
assert tt["state"] == "setup" and tt["format"] == "single"
def match_on(a, b):
    "the tournament started the match a (slot 0) v b (slot 1)"
    return ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["state"] == "playing" and slot_of(m["lobby"], a) == 0 and slot_of(m["lobby"], b) == 1, f"match {a} v {b}", timeout=8)["lobby"]
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "tournament_start"})
lob = match_on(WID, ZID)   # seeds 1 v 4
assert slot_of(lob, XID) is None and slot_of(lob, YID) is None and lob["tournament"]["state"] == "running"
tt = lob["tournament"]
assert [(m["a"], m["b"]) for m in tt["matches"]] == [(WID, ZID), (XID, YID), (None, None)] and tt["current"] == 0 and tt["next"] == 1
assert call(X, {"op": "pick_slot", "slot": 0})["code"] == "tournament_on"
assert call(X, {"op": "queue_join"})["code"] == "tournament_on"
assert call(W, {"op": "start"})["code"] in ("playing", "tournament_on")
# no joining mid-tournament: the boss comes in watching
ea = Ear(A)
assert call(A, {"op": "join", "id": DL})["ok"]
lob = ea.wait(lambda m: m["op"] == "lobby" and mem(m["lobby"], m["lobby"]["you"]), "boss in")["lobby"]
assert mem(lob, lob["you"])["slot"] is None and mem(lob, lob["you"])["sitting_out"]
assert call(A, {"op": "queue_join"})["code"] == "tournament_on"
call(A, {"op": "leave"}); ea.close()
for e in (ew, ex, ey, ez): e.clear()
play(WID, ZID)
tt = ew.wait(lambda m: m["op"] == "tournament" and m["tournament"]["matches"][0]["winner"] == WID, "match 1 result")["tournament"]
assert ZID in tt["out"]
lob = match_on(XID, YID)
assert mem(lob, ZID)["sitting_out"], "knocked out: watching"
for e in (ew, ex, ey, ez): e.clear()
play(XID, YID)
lob = match_on(WID, XID)
for e in (ew, ex, ey, ez): e.clear()
play(WID, XID)
tt = ew.wait(lambda m: m["op"] == "tournament" and m["tournament"]["state"] == "done", "tournament over", timeout=8)["tournament"]
assert tt["champion"] == WID and set(tt["out"]) == {ZID, YID, XID}

# ---- three players: single elimination with a bye
call(Z, {"op": "leave"})
call(W, {"op": "tournament_create", "format": "single"})
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "tournament_start"})
lob = match_on(XID, YID)
tt = lob["tournament"]
assert tt["matches"][0]["state"] == "bye" and tt["matches"][0]["winner"] == WID and tt["matches"][2]["a"] == WID, tt["matches"]
for e in (ew, ex, ey, ez): e.clear()
play(XID, YID)
match_on(WID, XID)
for e in (ew, ex, ey, ez): e.clear()
play(WID, XID)
tt = ew.wait(lambda m: m["op"] == "tournament" and m["tournament"]["state"] == "done", "bye tournament over", timeout=8)["tournament"]
assert tt["champion"] == WID

# ---- round robin, three players (everyone sits out one round)
call(W, {"op": "tournament_create", "format": "round_robin"})
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "tournament_start"})
lob = match_on(XID, YID)
assert sum(1 for m in lob["tournament"]["matches"] if m["state"] == "bye") == 3
for a, b in ((XID, YID), (WID, YID), (WID, XID)):
    match_on(a, b)
    for e in (ew, ex, ey, ez): e.clear()
    play(a, b)
tt = ew.wait(lambda m: m["op"] == "tournament" and m["tournament"]["state"] == "done", "round robin over", timeout=8)["tournament"]
assert tt["champion"] == WID and tt["standings"][0]["user"] == WID and tt["standings"][0]["points"] == 2, tt["standings"]
call(W, {"op": "tournament_cancel"})
ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["rotation"] == "hold" and m["lobby"]["tournament"] is None, "tournament cleared")

# ---- leaderboards, a person's stats and achievements
lb = ok(requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "wins"}))
assert lb["rows"][0]["user"] == WID and lb["rows"][0]["name"] == "wren" and lb["rows"][0]["rank"] == 1 and lb["verified"]
wins = {r["user"]: r["value"] for r in lb["rows"]}
assert wins[WID] == 7 and wins[XID] == 3 and wins[ZID] == 1 and wins[YID] == 0, wins
assert lb["modes"] == ["classic"] and lb["rows"][0]["level"] >= 2
assert ok(requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "wins", "mode": "blitz"}))["rows"] == []
fw = ok(requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "fastest_win"}))
assert fw["rows"][0]["value"] == 5, "lowest first when lower is better"
assert requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "nope"}).status_code == 400
us = ok(requests.get(f"{B}/api/games/stats/{P}/user/@me", headers=H(W), params={"game": "duel"}))["games"][0]
assert us["totals"]["wins"] == 7 and us["totals"]["games_played"] == 8 and us["level"] == 1 + int(us["totals"]["xp"] // 50)
assert len(us["matches"]) == 8 and us["matches"][0]["verified"]
ach = {a["id"]: a for a in ok(requests.get(f"{B}/api/games/stats/{P}/achievements/{WID}", headers=H(X)))["achievements"]}
assert ach["first_win"]["unlocked"] and ach["three_in_a_row"]["unlocked"] and not ach["veteran"]["unlocked"]
# details: description, picture (served from the package), progress toward stat goals, rarity, secrets
fwa, vet, sec = ach["first_win"], ach["veteran"], ach["secret_one"]
assert fwa["description"] == "Win a game" and fwa["picture"].startswith(f"/api/games/media/{P}/art/first_win.png?b=1.0.0."), fwa
pic = requests.get(B + fwa["picture"], headers=H(X))
assert pic.status_code == 200 and pic.headers["content-type"] == "image/png" and pic.content.startswith(b"\x89PNG"), pic.status_code
assert "sandbox" in pic.headers["content-security-policy"]
assert requests.get(f"{B}/api/games/media/{P}/server/linux/ref", headers=H(X)).status_code == 404, "only pictures the manifest names"
assert requests.get(f"{B}/api/games/media/{P}/client/web/index.html", headers=H(X)).status_code == 404
assert requests.get(f"{B}/api/games/media/{P}/art/first_win.png").status_code == 401, "signed in only"
assert vet["progress"]["value"] == 8 and vet["progress"]["target"] == 100 and vet["progress"]["stat"] == "games_played", vet
assert 0 < fwa["rarity"] <= 100 and vet["rarity"] == 0
assert sec["hidden"] and sec["name"] == "Secret achievement" and "Never shown" not in json.dumps(sec) and sec["picture"] is None, sec
mine = ok(requests.get(f"{B}/api/games/stats/{P}/achievements/@me", headers=H(W)))
assert mine["total"] == 4 and mine["unlocked"] == 2, (mine["total"], mine["unlocked"])
# boards: your own row, pictures, this week / this month, friends only, how far people moved
assert lb["rows"][0]["me"] is False and lb["me"]["user"] == XID and lb["me"]["rank"] == 2 and "avatar" in lb["rows"][0], lb["me"]
assert lb["players"] == 4 and lb["period"] == "all" and lb["stat_def"]["id"] == "wins"
assert all(r["moved"] == "new" for r in lb["rows"]), "everyone's matches are from this week"
wk = ok(requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "wins", "period": "week"}))
assert {r["user"]: r["value"] for r in wk["rows"]} == wins and wk["rows"][0]["moved"] is None, wk["rows"]
mo = ok(requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "fastest_win", "period": "month"}))
assert mo["rows"][0]["value"] == 5 and mo["stat_def"]["format"] == "time"
fr = ok(requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "wins", "scope": "friends"}))
assert [r["user"] for r in fr["rows"]] == [XID] and fr["rows"][0]["rank"] == 1, "no friends yet: just you"
ok(requests.post(f"{B}/api/friends", headers=H(X), json={"username": "wren"}))
ok(requests.put(f"{B}/api/friends/{XID}", headers=H(W)))
fr = ok(requests.get(f"{B}/api/games/stats/{P}/leaderboard", headers=H(X), params={"game": "duel", "stat": "wins", "scope": "friends"}))
assert [r["user"] for r in fr["rows"]] == [WID, XID], fr["rows"]

# ---- the ways to watch (the game's modes; the host turns them on and off)
call(Z, {"op": "join", "id": DL, "spectate": True})
ez.wait(lambda m: m["op"] == "lobby" and mem(m["lobby"], ZID) and mem(m["lobby"], ZID)["spectator"], "zane watching")
assert call(W, {"op": "set_setting", "key": "free_look", "value": True})["code"] == "no_free_look"
assert call(W, {"op": "set_setting", "key": "spectate_modes", "value": ["free"]})["code"] == "bad_setting"
assert call(W, {"op": "set_setting", "key": "spectate_modes", "value": []})["code"] == "bad_setting"
call(W, {"op": "set_setting", "key": "spectate_modes", "value": ["feed"]})
ez.wait(lambda m: m["op"] == "lobby" and m["lobby"]["settings"]["spectate_modes"] == ["feed"], "feed only")
assert call(Z, {"op": "watch", "of": 0})["code"] == "no_follow"
assert call(Z, {"op": "watch", "of": "public"})["ok"]
call(W, {"op": "set_setting", "key": "spectate_modes", "value": ["follow", "feed"]})
ez.wait(lambda m: m["op"] == "lobby" and m["lobby"]["settings"]["spectate_modes"] == ["feed", "follow"], "follow back on")
assert call(Z, {"op": "watch", "of": 0})["ok"]
for t in (W, X, Y, Z): call(t, {"op": "leave"})

# ---- invite only, hidden (only on your own copy), kids
ew.ev.clear()
call(W, {"op": "host", "game": "ttt", "privacy": "hidden"})
L2 = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["members"], "invite only")["lobby"]
LID2 = L2["id"]
assert L2["privacy"] == "invite", ("a free game isn't your own copy: it shows in lists", L2["privacy"])
assert call(W, {"op": "set_privacy", "privacy": "hidden"})["code"] == "hide_own_copy"
ex.clear(); call(X, {"op": "list_lobbies", "filters": {}})
li2 = [l for l in ex.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"] if l["id"] == LID2]
assert li2 and not li2[0]["can_join"] and li2[0]["can_ask"], "everyone sees it, and may ask to join"
assert call(X, {"op": "join", "id": LID2})["code"] == "invite_only"
ok(requests.post(B + "/api/games/invite", headers=H(W), json={"lobby": LID2, "users": [XID]}))
end = time.time() + 3
while not any(e["t"] == "GAME_INVITE" for e in ex.ev) and time.time() < end: time.sleep(0.05)
inv_ev = next(e for e in ex.ev if e["t"] == "GAME_INVITE")["d"]
assert inv_ev["lobby"] == LID2 and inv_ev["from_name"] == "wren"
assert call(X, {"op": "join", "id": LID2})["ok"]
assert call(Y, {"op": "host", "game": "ttt", "origin": "nowhere"})["code"] == "not_in_call"
call(X, {"op": "leave"}); call(W, {"op": "leave"})

# ---- join rules for lobbies started from Games (calls and voice rooms: games_voice_test.py):
# open or invite only (and the server's people inside a server); lists only show lobbies you
# may join or watch; invites always work; kids join only when invited
def lst(t, e, game="ttt"):
    e.ev.clear(); call(t, {"op": "list_lobbies", "filters": {"game": game}})
    return {l["id"]: l for l in e.wait(lambda m: m["op"] == "lobby_list", "list")["lobbies"]}
ew.ev.clear()
call(W, {"op": "host", "game": "ttt"})
L3 = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["members"], "lobby from Games")["lobby"]
assert L3["origin"] == {"kind": "games", "channel": None, "guild": None, "name": None} and L3["join"] == "open" and L3["join_options"] == ["open", "invite"], L3
li = lst(X, ex)[L3["id"]]
assert li["join"] == "open" and li["can_join"] and li["can_watch"] and li["origin"]["kind"] == "games", li
assert call(W, {"op": "set_join", "join": "server"})["code"] == "bad_join", "no server here"
assert call(W, {"op": "set_join", "join": "call"})["code"] == "bad_join", "no call here"
assert call(W, {"op": "set_join", "join": "invite"})["ok"]
li = lst(X, ex)[L3["id"]]
assert not li["can_join"] and li["can_ask"] and li["rating"] in ("e", "t"), "invite only: listed, Ask to join"
assert requests.get(f"{B}/api/games/lobbies/{L3['id']}", headers=H(X)).status_code == 404
assert call(X, {"op": "join", "id": L3["id"]})["code"] == "invite_only"
assert [l["can_ask"] for l in ok(requests.get(B + "/api/games/lobbies", headers=H(X)))["lobbies"] if l["id"] == L3["id"]] == [True]
# "Ask to join": the host gets Let in / No; let in, they're invited and told
ew.ev.clear(); ex.ev.clear()
assert call(X, {"op": "ask_join", "id": L3["id"]})["ok"]
assert call(X, {"op": "ask_join", "id": L3["id"]})["code"] == "asked", "once a minute"
end = time.time() + 3
while not any(e["t"] == "GAME_ASK" for e in ew.ev) and time.time() < end: time.sleep(0.05)
req = next(e["d"] for e in ew.ev if e["t"] == "GAME_ASK")
assert req["kind"] == "join_request" and req["from"] == XID and req["lobby"] == L3["id"], req
assert call(Y, {"op": "let_in", "user": XID})["code"] in ("not_host", "no_lobby")
assert call(W, {"op": "let_in", "user": YID})["code"] == "not_asked"
assert call(W, {"op": "let_in", "user": XID})["ok"]
end = time.time() + 3
while not any(e["t"] == "GAME_ASK" for e in ex.ev) and time.time() < end: time.sleep(0.05)
assert next(e["d"] for e in ex.ev if e["t"] == "GAME_ASK")["kind"] == "let_in"
assert call(X, {"op": "join", "id": L3["id"]})["ok"], "let in: invited"
call(X, {"op": "leave"})
# quick match only joins open lobbies, and never makes one (Host a lobby does)
assert call(X, {"op": "quick_match", "game": "ttt"})["code"] == "none_open", "quick match only finds open lobbies"
assert lst(X, ex)[L3["id"]]["can_join"], "invited: listed, and may join"
assert [l["id"] for l in ok(requests.get(B + "/api/games/lobbies", headers=H(X)))["lobbies"]] == [L3["id"]]
assert lst(W, ew)[L3["id"]], "the host sees their own"
assert call(W, {"op": "set_privacy", "privacy": "open"})["ok"]
assert ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["join"] == "open", "open again")["lobby"]["privacy"] == "open"
assert lst(Y, ey)[L3["id"]]["can_join"]
# a kid joins and hosts like anyone else (the game's rating and their guardian's limit apply)
kid = ok(requests.post(B + "/api/kids", headers=H(A), json={"username": "kiddo", "display_name": "Kiddo", "password": "kid-pass12"}))
KID = kid["user"]["id"]
ok(requests.post(f"{B}/api/kids/{KID}/guilds", headers=H(A), json={"guild_id": gid}))
KT = ok(requests.post(B + "/api/auth/login", json={"username": "kiddo", "password": "kid-pass12"}))["token"]
ek = Ear(KT)
assert lst(KT, ek)[L3["id"]]["can_join"], "an open lobby: a kid may join"
assert call(KT, {"op": "join", "id": L3["id"]})["ok"]
call(KT, {"op": "leave"}); call(W, {"op": "leave"})
ek.ev.clear()
assert call(KT, {"op": "host", "game": "ttt", "join": "open"})["ok"]
KL = ek.wait(lambda m: m["op"] == "lobby" and m["lobby"]["members"] and m["lobby"]["host"] == KID, "kid's lobby")["lobby"]
assert KL["join"] == "open", "a kid's lobby is like anyone's"
assert KL["id"] in lst(X, ex)
call(KT, {"op": "leave"})
# inside a server: its people may join (not someone outside it, unless invited)
assert call(W, {"op": "host", "game": "ttt", "origin": {"guild": "nope"}})["code"] == "not_member"
ew.ev.clear()
assert call(W, {"op": "host", "game": "ttt", "origin": {"guild": gid}, "join": "server"})["ok"]
L4 = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["members"], "lobby in a server")["lobby"]
assert L4["origin"]["guild"] == gid and L4["origin"]["name"] == "Town" and L4["join"] == "server" and L4["join_options"] == ["open", "server", "invite"], L4
assert lst(Z, ez)[L4["id"]]["can_join"]
assert call(Z, {"op": "join", "id": L4["id"]})["ok"]
for t in (Z, W): call(t, {"op": "leave"})

# ---- seats for a paid game: licenses come from members' own linked Llamble accounts
PP = "test.paid"
ok(requests.post(B + "/api/games/packages", headers=H(A), data=package(pub_key, PP, paid=True)))
assert call(W, {"op": "host", "game": "ttt"}, PP)["code"] == "no_seat", "no licenses: no seats"
ew.wait(lambda m: m["op"] == "seat" and m["state"] == "waiting", "wren in line")
call(W, {"op": "leave"}, PP)
# license files aren't added by hand any more (the upload is gone)
assert requests.post(B + "/api/games/licenses", headers=H(A), json=fake_store.license("L0", PP, 5, 1, "instance")).status_code == 405
fake_store.products["test-paid"] = {"title": "Paid", "package": PP, "version": "1.0.0", "free": False, "min_seats": 1, "seats": 1, "bytes": package(pub_key, PP, paid=True)}
fake_store.own("boss@example.com", "test-paid", "L1", seats=2)
fake_store.own("yuri@example.com", "test-paid", "L2")
fake_store.own("zane@example.com", "test-paid", "L3", seats=25, min_seats=2)
r = requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "test-paid"})
assert r.status_code == 400 and "isn't free" in r.text, "nobody here who owns it has linked yet"

def link_account(t, email, expect="Linked"):
    """My Settings → Llamble account → Link: the browser goes to the store and back."""
    fake_store.next_account["email"] = email
    url = ok(requests.post(B + "/api/games/account/link", headers=H(t), json={"server": B}))["url"]
    assert url.startswith("http://127.0.0.1:8188/link/member?") and "member=" in url and "sig=" in url
    r = requests.get(url)
    assert expect in r.text, r.text[:300]
    return url

# the member's ID for the store is opaque (not their user ID); the request is signed by this
# Llamble's key, so a changed member ID is refused
url = link_account(Y, "yuri@example.com")
q = dict(x.split("=", 1) for x in url.split("?", 1)[1].split("&"))
assert q["member"] != YID and len(q["member"]) == 32
assert requests.get(url.replace(q["member"], "0" * 32), allow_redirects=False).status_code == 400, "the store checks the signature"
st = ok(requests.get(B + "/api/games/account", headers=H(Y)))
assert st["linked"] and st["account"] == "yuri@example.com" and st["synced_at"], st
mine = ok(requests.get(B + "/api/games/licenses", headers=H(Y)))["licenses"]
assert [(l["id"], l["source"], l["legacy"]) for l in mine] == [("L2", "account", False)], mine
# the boss lends a 2-seat pack to this Llamble (the store records it); accepted, it's 2 seats for everyone
link_account(A, "boss@example.com")
ok(requests.post(B + "/api/games/licenses/L1", headers=H(A), json={"action": "offer"}))
LLID = fake_store.seen_link["id"]
assert fake_store.lends["L1"][LLID]["status"] == "pending", "the lend waits for this Llamble's admin"
ok(requests.post(B + "/api/games/licenses/L1", headers=H(A), json={"action": "accept"}))
assert fake_store.lends["L1"][LLID]["status"] == "approved" and fake_store.decide_calls[-1] == {"purchase": "L1", "approve": True}
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)
assert pk["seats"]["total"] == 2 and pk["seats"]["open"] == 2, pk["seats"]
# the boss plays elsewhere on one of them
ea = Ear(A)
call(A, {"op": "host", "game": "ttt"}, PP)
ea.wait(lambda m: m["op"] == "lobby", "boss's own lobby")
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
# yuri has his own copy (from his linked account): he gets in on it, without a seat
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
# a seat is taken only once the game is on your device (Bran, Dec 24): while xena's app
# downloads it, her shared seat goes back; done, she takes one again
open_seats = lambda: next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)["seats"]["open"]
assert open_seats() == 0
assert call(X, {"op": "download", "done": 10, "total": 100}, PP)["ok"]
assert open_seats() == 1, "the seat waits for someone ready to play"
assert call(X, {"op": "ready", "on": True}, PP)["code"] == "downloading"
ex.clear()
assert call(X, {"op": "download"}, PP)["ok"]
ex.wait(lambda m: m["op"] == "seat" and m["state"] == "held", "seat after the download")
assert open_seats() == 0
lob = ex.wait(lambda m: m["op"] == "lobby" and any(x["user"] == XID and not x["waiting"] and x["slot"] is not None for x in m["lobby"]["members"]), "xena seated again")["lobby"]
# spectators hold no seat: xena watches, and wren can get a seat again
call(X, {"op": "spectate", "on": True}, PP)
ew.clear()
call(W, {"op": "join", "id": PL}, PP)
lob = ew.wait(lambda m: m["op"] == "lobby" and any(x["user"] == WID for x in m["lobby"]["members"]), "wren back")["lobby"]
assert not next(m for m in lob["members"] if m["user"] == WID)["waiting"]

# ---- a personal copy sold with 2 seats: you and one guest; a pack lent to the instance
for e in (ew, ex, ey, ez): e.clear()
for t in (W, X, Y): call(t, {"op": "leave"}, PP)
link_account(Z, "zane@example.com")
call(Z, {"op": "host", "game": "ttt"}, PP)
ZL = ez.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == ZID, "zane hosts")["lobby"]["id"]
call(W, {"op": "join", "id": ZL}, PP)
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["id"] == ZL and any(x["user"] == WID for x in m["lobby"]["members"]), "wren in zane's lobby")["lobby"]
# (the instance seat is free again, so zane may be on it; fill it so the guest seat is tested)
call(Y, {"op": "join", "id": ZL}, PP)
lob = ey.wait(lambda m: m["op"] == "lobby" and m["lobby"]["id"] == ZL and len(m["lobby"]["members"]) == 3, "yuri in")["lobby"]
seated = [x for x in lob["members"] if not x["waiting"] and not x["spectator"]]
assert len(seated) == 3, lob["members"]
# (copies come first: zane plays on his own copy, wren on a shared seat, yuri on his copy) xena
# gets the guest seat on zane's copy; vic, after her, waits
call(X, {"op": "join", "id": ZL}, PP)
lob = ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["id"] == ZL and any(x["user"] == XID and not x["waiting"] for x in m["lobby"]["members"]), "xena on the guest seat")["lobby"]
ev = Ear(V)
call(V, {"op": "join", "id": ZL}, PP)
ev.wait(lambda m: m["op"] == "seat" and m["state"] == "waiting", "no seats left for vic")
# a copy for one person isn't a seat pack
assert requests.post(B + "/api/games/licenses/L2", headers=H(Y), json={"action": "offer"}).status_code == 400
# a pack is lent to one Llamble at a time: lent elsewhere, it can't be lent here
fake_store.lend_elsewhere("L3", 25)
ok(requests.post(B + "/api/games/account/refresh", headers=H(Z)))
zl = next(l for l in ok(requests.get(B + "/api/games/licenses", headers=H(Z)))["licenses"] if l["id"] == "L3")
assert zl["lent_elsewhere"] and zl["lent"] is None
r = requests.post(B + "/api/games/licenses/L3", headers=H(Z), json={"action": "offer"})
assert r.status_code == 400 and "another Llamble" in r.text, r.text
del fake_store.lends["L3"]["another-llamble"]
# zane offers his 25-pack; until it's accepted, it's still his (2 seats)
ok(requests.post(B + "/api/games/licenses/L3", headers=H(Z), json={"action": "offer"}))
assert requests.post(B + "/api/games/licenses/L3", headers=H(W), json={"action": "accept"}).status_code == 403
mine = ok(requests.get(B + "/api/games/licenses", headers=H(A)))["licenses"]
assert any(l["id"] == "L3" and l["lent"] == "offered" and l["owner_name"] == "zane" for l in mine)
# a sync keeps the offer (the store says it's lent here)
ok(requests.post(B + "/api/games/account/refresh", headers=H(Z)))
assert next(l for l in ok(requests.get(B + "/api/games/licenses", headers=H(Z)))["licenses"] if l["id"] == "L3")["lent"] == "offered"
ev.clear()
# a named manager approves seat packs only if the Master Admin allows it
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"managers": ["yuri"]}))
assert requests.post(B + "/api/games/licenses/L3", headers=H(Y), json={"action": "accept"}).status_code == 403
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"managers_approve": True}))
ok(requests.post(B + "/api/games/licenses/L3", headers=H(Y), json={"action": "accept"}))
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"managers": [], "managers_approve": False}))
ev.wait(lambda m: m["op"] == "seat" and m["state"] == "held", "accepted pack: seats for everyone")
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)
assert pk["seats"]["total"] == 27, pk["seats"]
# zane takes it back from Llamble: the store forgets the lend, the seats go for new games
# (people on those seats who aren't mid-game lose them now; then the take-back reaches the store)
ok(requests.post(B + "/api/games/licenses/L3", headers=H(Z), json={"action": "take_back"}))
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)
assert pk["seats"]["total"] == 2, pk["seats"]
end = time.time() + 6
while fake_store.lends.get("L3", {}).get(LLID):
    assert time.time() < end, "the take back didn't reach the store"
    time.sleep(0.2)
# lent again, accepted, then taken back on the store's side: the next sync (here: every 2 s) drops the seats
ok(requests.post(B + "/api/games/licenses/L3", headers=H(Z), json={"action": "offer"}))
ok(requests.post(B + "/api/games/licenses/L3", headers=H(A), json={"action": "accept"}))
assert next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)["seats"]["total"] == 27
fake_store.ask_back("L3", 0)
end = time.time() + 8
while next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)["seats"]["total"] != 2:
    assert time.time() < end, "the periodic sync didn't notice the take back"
    time.sleep(0.3)
# nobody plays on them: released to the store, and the lend is gone
end = time.time() + 6
while fake_store.lends.get("L3", {}).get(LLID):
    assert time.time() < end, "the seats weren't released"
    time.sleep(0.2)
assert fake_store.release_calls[-1] == {"purchase": "L3"}
# declining an offer gives it back at the store too
ok(requests.post(B + "/api/games/licenses/L3", headers=H(Z), json={"action": "offer"}))
ok(requests.post(B + "/api/games/licenses/L3", headers=H(A), json={"action": "decline"}))
assert fake_store.lends["L3"][LLID]["status"] == "declined" and fake_store.decide_calls[-1] == {"purchase": "L3", "approve": False}
# the store is told which purchase (someone may own several packs of one game)
assert fake_store.lend_calls[-1] == {"purchase": "L3"}, fake_store.lend_calls[-1]
# kinds from an older store: worked out from the seats
kinds = {l["id"]: l["license_kind"] for l in ok(requests.get(B + "/api/games/licenses", headers=H(Z)))["licenses"] if l["mine"]}
assert kinds == {"L3": "seats"}, kinds
assert next(l for l in ok(requests.get(B + "/api/games/licenses", headers=H(Y)))["licenses"] if l["id"] == "L2")["license_kind"] == "personal"
# unlimited seats (a newer store says the kind): lent and accepted, everyone here can play
fake_store.own("zane@example.com", "test-paid", "L5", seats=0, min_seats=2, kind="unlimited")
ok(requests.post(B + "/api/games/account/refresh", headers=H(Z)))
l5 = next(l for l in ok(requests.get(B + "/api/games/licenses", headers=H(Z)))["licenses"] if l["id"] == "L5")
assert l5["license_kind"] == "unlimited" and l5["unlimited"] and l5["lent"] is None, l5
ok(requests.post(B + "/api/games/licenses/L5", headers=H(Z), json={"action": "offer"}))
ok(requests.post(B + "/api/games/licenses/L5", headers=H(A), json={"action": "accept"}))
assert next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)["seats"]["total"] >= 1_000_000
ok(requests.post(B + "/api/games/licenses/L5", headers=H(Z), json={"action": "take_back"}))
assert next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)["seats"]["total"] == 2
# a personal copy from a newer store can't be lent, even with seats for guests
fake_store.own("yuri@example.com", "test-paid", "L2", seats=2, min_seats=2, kind="personal")
ok(requests.post(B + "/api/games/account/refresh", headers=H(Y)))
assert requests.post(B + "/api/games/licenses/L2", headers=H(Y), json={"action": "offer"}).status_code == 400
# unlinking: the boss's licenses go (and his lent pack goes back to him)
for t in (W, X, Y, Z, A, V): call(t, {"op": "leave"}, PP)
assert fake_store.lends["L1"].get(LLID)
ok(requests.post(B + "/api/games/account/unlink", headers=H(A)))
assert not fake_store.lends["L1"].get(LLID)
assert not ok(requests.get(B + "/api/games/account", headers=H(A)))["linked"]
assert not [l for l in ok(requests.get(B + "/api/games/licenses", headers=H(A)))["licenses"] if l["mine"]]
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PP)
assert pk["seats"]["total"] == 0, pk["seats"]
# unlinked on the store's side (under My account there): the next refresh drops it here too
zt = next(t for t, m in fake_store.members.items() if m["account"] == "zane@example.com")
del fake_store.members[zt]
assert requests.post(B + "/api/games/account/refresh", headers=H(Z)).status_code == 400
assert not ok(requests.get(B + "/api/games/account", headers=H(Z)))["linked"]
assert not [l for l in ok(requests.get(B + "/api/games/licenses", headers=H(Z)))["licenses"] if l["mine"]]
# a paid game: staff can add it once someone here who owns it has linked (yuri still is)
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "test-paid"}))
ea.close()

# ---- teams and roles (referee games): two-person teams, slot = team * 2 + role
TM = "test.teams"
tm, tfiles = package(None, TM, raw=True)
tm["games"] = [{
    "id": "duo", "name": "Duo", "slots": {"min": 1, "max": 4}, "kids_ok": True, "competitive": True,
    "bots": {"fill": True, "levels": [1, 2]}, "spectate": {"allowed": True, "modes": ["feed", "follow"]}, "options": [], "server": "referee",
    "teams": {"size": {"min": 1, "max": 2}, "count": {"min": 1, "max": 2}, "names": "custom", "mixed_sizes": True,
              "roles": [{"id": "driver", "name": "Driver", "required": True, "bot": True},
                        {"id": "codriver", "name": "Co-driver", "required": False, "bot": False, "help": "Reads the notes"}]},
}]
tm["server"]["want_data"] = True
tm.pop("files", None); tm.pop("encrypted", None); tm.pop("format", None)
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(tm, tfiles)))
for e in (ew, ex, ey, ez): e.clear()
call(W, {"op": "host", "game": "duo"}, TM)
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["game"] == "duo", "team lobby")["lobby"]
TL = lob["id"]
assert [t["name"] for t in lob["teams"]] == ["Team 1", "Team 2"] and lob["teams"][1]["slots"] == [2, 3], lob["teams"]
assert [r["id"] for r in lob["roles"]] == ["driver", "codriver"] and lob["team_size"] == {"min": 1, "max": 2}
me_w = next(m for m in lob["members"] if m["user"] == WID)
assert me_w["slot"] == 0 and me_w["team"] == 0 and me_w["role"] == "driver" and lob["teams"][0]["captain"] == WID
call(X, {"op": "join", "id": TL}, TM)
lob = ex.wait(lambda m: m["op"] == "lobby" and len(m["lobby"]["members"]) == 2, "x in")["lobby"]
assert next(m for m in lob["members"] if m["user"] == XID)["role"] == "codriver", "newcomers fill teams in order"
assert call(Y, {"op": "join", "id": TL}, TM)["ok"]
ey.wait(lambda m: m["op"] == "lobby" and len(m["lobby"]["members"]) == 3, "y in")
assert call(Y, {"op": "pick_team", "team": 0, "role": "driver"}, TM)["code"] == "team_full"
assert call(Y, {"op": "pick_team", "team": 5}, TM)["code"] == "bad_team"
assert call(Y, {"op": "pick_team", "team": 1, "role": "pilot"}, TM)["code"] == "bad_role"
assert call(Y, {"op": "pick_team", "team": 1, "role": "codriver"}, TM)["ok"]
call(Z, {"op": "join", "id": TL, "spectate": True}, TM)
assert call(Z, {"op": "pick_team", "team": 1, "role": "codriver"}, TM)["code"] == "role_taken"
assert call(Z, {"op": "move_member", "user": YID, "team": 1, "role": "driver"}, TM)["code"] == "not_host"
assert call(W, {"op": "move_member", "user": YID, "team": 1, "role": "driver"}, TM)["ok"]
lob = ey.wait(lambda m: m["op"] == "lobby" and next(x for x in m["lobby"]["members"] if x["user"] == YID)["slot"] == 2, "y moved")["lobby"]
# team names: the host, or the team's captain (names are "custom" here)
assert call(Y, {"op": "set_team_name", "team": 1, "name": "  Mud Larks  "}, TM)["ok"]
assert call(Y, {"op": "set_team_name", "team": 0, "name": "Nope"}, TM)["code"] == "not_host"
assert ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["teams"][1]["name"] == "Mud Larks", "named")
# computer players by role: only roles the computer can play
call(Z, {"op": "leave"}, TM)
assert call(W, {"op": "add_bot", "team": 1, "role": "codriver", "level": 1}, TM)["code"] == "no_bots"
assert call(W, {"op": "add_bot", "team": 1, "role": "driver", "level": 1}, TM)["code"] == "role_taken"
# balance: everyone playing, in join order, over as few teams as fit (w, x, y -> 2 teams)
time.sleep(0.3); ew.clear()
assert call(W, {"op": "balance_teams"}, TM)["ok"]
lob = ew.wait(lambda m: m["op"] == "lobby" and sorted(x["slot"] for x in m["lobby"]["members"] if x["slot"] is not None) == [0, 1, 2], "balanced")["lobby"]
slots = {x["user"]: x["slot"] for x in lob["members"]}
assert slots[WID] == 0 and slots[XID] == 2 and slots[YID] == 1, slots
# a required role blocks Start: team 2 with only a co-driver
assert call(W, {"op": "move_member", "user": XID, "team": 1, "role": "codriver"}, TM)["ok"]
for t in (X, Y): call(t, {"op": "ready", "on": True}, TM)
r = call(W, {"op": "start"}, TM)
assert r["code"] == "role_required", r
assert call(W, {"op": "add_bot", "team": 1, "role": "driver", "level": 2}, TM)["ok"]
assert call(W, {"op": "tournament_create", "format": "single"}, TM)["code"] == "not_available", "no tournaments with teams yet"
for t in (X, Y): call(t, {"op": "ready", "on": True}, TM)
for e in (ew, ex, ey): e.clear()
assert call(W, {"op": "start"}, TM)["ok"]
sx = ex.wait(lambda m: m["op"] == "start", "x start")
assert sx["slot"] == 3 and sx["team"] == 1 and sx["role"] == "codriver", sx
assert [(t["slot"], t["role"], t.get("bot")) for t in sx["teammates"]] == [(2, "driver", True)], sx["teammates"]
sw = ew.wait(lambda m: m["op"] == "start", "w start")
assert [(t["user"], t["role"]) for t in sw["teammates"]] == [(YID, "codriver")]
vw = ew.wait(lambda m: m["op"] == "view", "w view")["view"]
assert vw["state"]["teams"] == [{"index": 0, "slots": [0, 1]}, {"index": 1, "slots": [2, 3]}], vw["state"]
assert vw["state"]["roles"] == {"0": "driver", "1": "codriver", "2": "driver", "3": "codriver"}
TS = sw["session"]

# ---- session blobs: the referee decides who may read them
def put(t, kind, data, session=TS):
    return call(t, {"op": "blob_put", "session": session, "kind": kind, "data": base64.b64encode(data).decode()}, TM)
assert put(W, "bad kind!", b"x")["code"] == "bad_kind"
assert put(W, "ghost", b"x" * (2 * 1024 * 1024 + 1))["code"] == "too_big"
for e in (ew, ex, ey): e.clear()
assert put(W, "team", b"pace notes")["ok"]
bt = ew.wait(lambda m: m["op"] == "blob", "own blob notice")
assert bt["kind"] == "team" and bt["size"] == 10 and bt["sha256"] == hashlib.sha256(b"pace notes").hexdigest() and bt["slot"] == 0
ey.wait(lambda m: m["op"] == "blob" and m["id"] == bt["id"] and m["share"] == "team", "teammate told")
time.sleep(0.3)
assert not any(m["op"] == "blob" for m in ex.game()), "the other team isn't told"
call(Y, {"op": "blob_get", "id": bt["id"]}, TM)
got = ey.wait(lambda m: m["op"] == "blob_data", "teammate reads")
assert base64.b64decode(got["data"]) == b"pace notes"
assert call(X, {"op": "blob_get", "id": bt["id"]}, TM)["code"] == "not_allowed"
assert put(X, "all", b"ghost run")["ok"]
ba = ew.wait(lambda m: m["op"] == "blob" and m["kind"] == "all", "everyone told")
call(W, {"op": "blob_get", "id": ba["id"]}, TM)
assert base64.b64decode(ew.wait(lambda m: m["op"] == "blob_data" and m["id"] == ba["id"], "read all")["data"]) == b"ghost run"
assert put(X, "mine", b"secret")["ok"]
bm = ex.wait(lambda m: m["op"] == "blob" and m["kind"] == "mine", "own")
assert call(W, {"op": "blob_get", "id": bm["id"]}, TM)["code"] == "not_allowed"
call(X, {"op": "blob_get", "id": bm["id"]}, TM)
ex.wait(lambda m: m["op"] == "blob_data" and m["id"] == bm["id"], "owner reads")
# the referee heard about each, with the bytes (want_data)
call(W, {"op": "action", "action": {"type": "move", "cell": 0}}, TM)
vb = ew.wait(lambda m: m["op"] == "view" and m["view"]["state"].get("blobs") and len(m["view"]["state"]["blobs"]) == 3, "referee's blobs")["view"]["state"]["blobs"]
assert [b["kind"] for b in vb] == ["team", "all", "mine"] and all(b["data"] for b in vb) and vb[0]["seat"] == 0, vb
# limits: 32 per member per session
for i in range(30):
    assert put(X, "n", b"%d" % i)["ok"], i
assert put(X, "n", b"one too many")["code"] == "blob_limit"
assert put(W, "n", b"x", session="old")["code"] == "bad_session"
# spectators can't store blobs
call(Z, {"op": "join", "id": TL, "spectate": True}, TM)
ez.wait(lambda m: m["op"] == "lobby" and any(x["user"] == ZID for x in m["lobby"]["members"]), "z watches")
assert put(Z, "n", b"x")["code"] == "watching"
# blobs go with their session: a new game, and the old ones are gone
call(W, {"op": "action", "action": {"type": "resign"}}, TM)
ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["state"] == "ended", "ended")
for t in (X, Y): call(t, {"op": "ready", "on": True}, TM)
assert call(W, {"op": "rematch"}, TM)["ok"]
assert call(W, {"op": "blob_get", "id": ba["id"]}, TM)["code"] == "not_found"
for t in (W, X, Y, Z): call(t, {"op": "leave"}, TM)

# ---- removing a package closes its lobbies (yuri hosts on his own copy)
call(Y, {"op": "host", "game": "ttt"}, PP)
ey.wait(lambda m: m["op"] == "lobby", "yuri's lobby")
ey.clear()
time.sleep(0.3)
ok(requests.delete(f"{B}/api/games/packages/{PP}", headers=H(A)))
assert ey.wait(lambda m: m["op"] == "kicked", "removed")["reason"].startswith("The game was removed")
assert call(Y, {"op": "hello"}, PP)["code"] == "not_installed"
# ---- unlinking turns games off
ok(requests.post(B + "/api/games/admin/unlink", headers=H(A)))
# members' own links end with it (their lent packs go back)
assert not ok(requests.get(B + "/api/games/account", headers=H(Y)))["linked"]
assert not any(m["account"] == "yuri@example.com" for m in fake_store.members.values())
assert ok(requests.get(B + "/api/games", headers=H(W)))["enabled"] is False
for e in (ew, ex, ey, ez):
    e.close()
store.shutdown()
print("games ok")
