# Lobbies as spaces (Dec 9): who can get in (invited people, or open with a reach the admin
# offers: this Llamble, sister Llambles, the network; kids never on the network), the places a
# game opens to (open lobbies here, your lobbies and invites, its spaces in your servers), the
# settings sheet (presets, the one-line summary, options set in the game's own lobby), series
# (a game played over rounds never goes back to the lobby between them: rotation, the queue and
# rematch wait for the end), keeping a lobby (a private or public space in a server, or a new
# server; it starts like the lobby was, and its people and chat move in), game spaces (the same
# place every time: member access, the staff lock, who usually comes), lobby voice (extra voice
# channels: private ones, invites, gone when everyone hangs up, never for a player holding a
# seat during a match; in_game "none": no talking during a match) and a warm lobby that stops
# keeping the game running after a while with nobody pressing Start.
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188, LLAMBLE_GAME_ROUND_PAUSE_MS=300,
# LLAMBLE_GAME_WARM_MS=1500, LLAMBLE_GAME_IDLE_S=1, LLAMBLE_GAME_VOICE_MS=300, the voice server
# settings (LIVEKIT_URL, key and secret) and LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087
# (run_all.sh sets them).
import json, os, sys, threading, time, requests
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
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

# ---- the voice server's room service (nobody in any room; calls are recorded)
CALLS = []
class LK(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        CALLS.append((self.path.rsplit("/", 1)[1], body))
        out = {"participants": []} if self.path.endswith("ListParticipants") else {}
        b = json.dumps(out).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.end_headers(); self.wfile.write(b)
threading.Thread(target=ThreadingHTTPServer(("127.0.0.1", 8087), LK).serve_forever, daemon=True).start()

# ---- people
s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X, Y, Z = reg("wren"), reg("xena"), reg("yuri"), reg("zane")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
AID, WID, XID, YID, ZID = me(A), me(W), me(X), me(Y), me(Z)

class Ear:
    def __init__(self, t):
        self.ev = []; self.other = []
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
            else: self.other.append((m.get("t"), m.get("d")))
    def wait(self, pred, what, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for m in list(self.ev):
                if pred(m): return m
            time.sleep(0.05)
        raise AssertionError(f"timed out waiting for {what}: {self.ev[-3:]}")
    def lobby(self, pred=lambda l: True, what="lobby"):
        return self.wait(lambda m: m["op"] == "lobby" and m["lobby"] and pred(m["lobby"]), what)["lobby"]
    def got(self, t, pred=lambda d: True, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for (k, d) in list(self.other):
                if k == t and pred(d): return d
            time.sleep(0.05)
        raise AssertionError(f"timed out waiting for {t}")
    def clear(self):
        self.ev.clear(); self.other.clear()

ea, ew, ex, ey, ez = Ear(A), Ear(W), Ear(X), Ear(Y), Ear(Z)
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text

# ---- a referee game with grouped settings, presets and a series; one set up in its own lobby
PK = "lobby.test"
ttt = {
    "id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2, "names": ["X", "O"]}, "kids_ok": True, "server": "referee",
    "spectate": {"allowed": True, "modes": ["feed", "follow"]}, "rotations": ["hold", "everyone_rotates"],
    "options_in": "llamble",
    "option_groups": [{"id": "rules", "label": "Rules", "description": "How a game plays out."}],
    "options": [
        {"key": "rounds", "label": "Rounds", "group": "rules", "type": "choice", "default": 0, "help": "How many rounds.",
         "choices": [{"label": "3 rounds", "value": 3}, {"label": "8 rounds", "value": 8}]},
        {"key": "big", "label": "Big board", "group": "rules", "type": "bool", "default": False, "help": "A bigger board.", "advanced": True},
        {"key": "name", "label": "Table name", "group": "rules", "type": "text", "default": "", "help": "What the table is called.", "ask_each_time": True},
    ],
    "presets": [{"id": "classic", "label": "Classic", "values": {"rounds": 1, "big": False}},
                {"id": "quick", "label": "Quick game", "values": {"rounds": 0}}],
    "series": {"ends": "first_to", "target": 2},
}
own_lobby = {"id": "own", "name": "Own lobby", "slots": {"min": 2, "max": 2}, "kids_ok": True, "server": "referee", "options_in": "game",
             "options": [{"key": "mode", "label": "Mode", "type": "choice", "default": 0, "help": "Which mode.", "choices": [{"label": "A", "value": "a"}]}]}
team = {"id": "team", "name": "Team game", "slots": {"min": 2, "max": 4}, "kids_ok": True, "server": "referee", "options": [],
        "spectate": {"allowed": True, "modes": ["feed"]},
        "teams": {"size": {"min": 1, "max": 2}, "count": {"min": 2, "max": 2}},
        "voice": {"in_game": "team", "spectators": "separate", "lobby": "all"}}
quiet = {"id": "quiet", "name": "Quiet game", "slots": {"min": 2, "max": 2}, "kids_ok": True, "server": "referee", "options": [],
         "spectate": {"allowed": True, "modes": ["feed"]}, "voice": {"in_game": "none"}}
m = {"id": PK, "name": "Lobby Games", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
     "games": [ttt, own_lobby, team, quiet],
     "client": {"web": "client/web/index.html"},
     "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}
files = {"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(), "client/web/index.html": b"<!doctype html><title>ttt</title>"}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, files)))
call = lambda t, msg, pkg=PK: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": pkg, "msg": msg}))
places = lambda t, pkg=PK: ok(requests.get(f"{B}/api/games/places/{pkg}", headers=H(t)))
lib = ok(requests.get(B + "/api/games", headers=H(W)))["packages"][0]["games"]
g0 = next(g for g in lib if g["id"] == "ttt")
assert g0["options_in"] == "llamble" and g0["option_groups"][0]["description"] == "How a game plays out." and [p["id"] for p in g0["presets"]] == ["classic", "quick"], g0
assert g0["series"] == {"ends": "first_to", "target": 2} and next(g for g in lib if g["id"] == "own")["options_in"] == "game"
assert next(g for g in lib if g["id"] == "quiet")["voice"] == "none"

# ---- who can get in: invited people by default from Llamble's lobby page; open with a reach
adm = ok(requests.get(B + "/api/games/admin", headers=H(A)))
assert adm["lobby_reach"] == ["here"] and adm["warm_minutes"] == 10, adm
assert places(W)["reach_allowed"] == ["here"]
assert call(W, {"op": "host", "game": "ttt", "access": "open", "reach": ["here", "network"]})["code"] == "reach_off", "only the reaches the admin offers"
assert call(W, {"op": "host", "game": "ttt", "access": "invited", "preset": "classic", "options": {"name": "Friday"}})["ok"]
L = ew.lobby(lambda l: l["game"] == "ttt")
assert L["access"] == "invited" and L["reach"] == [] and L["join"] == "invite" and L["preset"] == "classic", L
# the summary: the preset, what's asked each time, then Llamble's own
assert L["summary"] == "Classic · Table name Friday · Spectators on", L["summary"]
assert L["options"]["rounds"] == 8, "a preset's choice index becomes its value"
assert L["program"] == "not_running", "nothing runs until Start"
p = places(X)
assert p["open"]["here"] == [] and p["mine"] == [] and p["open"]["sisters"] == [] and p["open"]["network"] == [], p
assert call(X, {"op": "join", "id": L["id"]})["code"] == "invite_only"
ok(requests.post(B + "/api/games/invite", headers=H(W), json={"lobby": L["id"], "users": [XID]}))
p = places(X)
assert [x["id"] for x in p["mine"]] == [L["id"]] and p["mine"][0]["invited"] is True and p["mine"][0]["here"] == ["wren"], p["mine"]
# open it: it shows in Open lobbies here for everyone
assert call(W, {"op": "set_access", "access": "open", "reach": ["sisters"]})["code"] == "reach_off"
assert call(X, {"op": "set_access", "access": "open"})["code"] == "no_lobby"
assert call(W, {"op": "set_access", "access": "open", "reach": ["here"]})["ok"]
L = ew.lobby(lambda l: l["access"] == "open")
assert L["reach"] == ["here"] and L["join"] == "open"
p = places(Y)
assert [x["id"] for x in p["open"]["here"]] == [L["id"]] and p["open"]["here"][0]["access"] == "open", p
assert p["open"]["here"][0]["summary"].startswith("Classic")
# the admin offers sister Llambles too: now they may be picked (nothing connected yet: empty)
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"lobby_reach": ["here", "sisters"]}))
assert requests.put(B + "/api/games/admin", headers=H(A), json={"lobby_reach": ["moon"]}).status_code == 400
assert places(W)["reach_allowed"] == ["here", "sisters"]
assert call(W, {"op": "set_access", "access": "open", "reach": ["sisters", "here"]})["ok"]
L = ew.lobby(lambda l: l["reach"] == ["here", "sisters"])
# reach without "here": not in this Llamble's open lobbies, and people here need an invite
assert call(W, {"op": "set_access", "access": "open", "reach": ["sisters"]})["ok"]
ew.lobby(lambda l: l["reach"] == ["sisters"])
assert places(Z)["open"]["here"] == [] and call(Z, {"op": "join", "id": L["id"]})["code"] == "invite_only"
assert call(W, {"op": "set_access", "access": "open", "reach": []})["code"] == "bad_reach"
assert call(W, {"op": "set_access", "access": "open", "reach": ["here"]})["ok"]
assert call(Y, {"op": "join", "id": L["id"]})["ok"], "open here: anyone here joins"
# a game's own lobby screen saying "open" (privacy) still means this Llamble
assert call(W, {"op": "set_privacy", "privacy": "invite"})["ok"]
ew.lobby(lambda l: l["access"] == "invited" and l["reach"] == [])
assert call(W, {"op": "set_privacy", "privacy": "open"})["ok"]
ew.lobby(lambda l: l["access"] == "open" and l["reach"] == ["here"])

# ---- settings: presets and the summary; a game set up in its own lobby
assert call(W, {"op": "set_preset", "preset": "nope"})["code"] == "bad_preset"
assert call(Y, {"op": "set_preset", "preset": "quick"})["code"] == "not_host"
assert call(W, {"op": "set_preset", "preset": "quick"})["ok"]
L = ew.lobby(lambda l: l["preset"] == "quick")
assert L["options"]["rounds"] == 3 and L["summary"] == "Quick game · Table name Friday · Spectators on", L["summary"]
assert call(W, {"op": "set_option", "key": "big", "value": True})["ok"]
L = ew.lobby(lambda l: l["options"]["big"] is True)
assert L["summary"] == "Quick game · Big board on · Table name Friday · Spectators on", L["summary"]
assert call(W, {"op": "set_option", "key": "rounds", "value": 5})["code"] == "bad_option"
assert call(W, {"op": "set_setting", "key": "spectators", "value": False})["ok"]
assert ew.lobby(lambda l: l["settings"]["spectators"] is False)["summary"].endswith("No spectators")
assert call(W, {"op": "set_setting", "key": "spectators", "value": True})["ok"]
assert call(Z, {"op": "host", "game": "own"})["ok"]
LZ = ez.lobby(lambda l: l["game"] == "own")
assert LZ["options_in"] == "game" and LZ["summary"] == "Set up in the game's own lobby · Spectators on", LZ["summary"]
assert LZ["access"] == "open" and LZ["reach"] == ["here"], "a game's own host call keeps its old default (open here)"
call(Z, {"op": "leave"})

# ---- series: first to 2; nobody goes back to the lobby between rounds
# wren and xena play, yuri is next up; the rotation (everyone rotates) waits for the series' end
call(Y, {"op": "leave"})
assert call(X, {"op": "join", "id": L["id"]})["ok"]
assert call(Y, {"op": "join", "id": L["id"]})["ok"]
assert call(W, {"op": "set_rotation", "rotation": "everyone_rotates"})["ok"]
ew.lobby(lambda l: l["rotation"] == "everyone_rotates" and len(l["members"]) == 3)
call(X, {"op": "ready", "on": True})
ew.lobby(lambda l: any(x["user"] == XID and x["ready"] and x["slot"] == 1 for x in l["members"]))
for e in (ew, ex, ey): e.clear()
assert call(W, {"op": "start"})["ok"]
st = ex.wait(lambda m: m["op"] == "start", "round 1")
assert st["series"]["round"] == 1 and st["series"]["target"] == 2 and st["slot"] == 1, st
def win_round(e_start_count):
    # wren (X) takes the top row
    for (t, c) in ((W, 0), (X, 3), (W, 1), (X, 4), (W, 2)):
        assert call(t, {"op": "action", "action": {"type": "move", "cell": c}})["ok"]
win_round(1)
r1 = ex.wait(lambda m: m["op"] == "round_end", "round 1 over")
assert r1["series"]["wins"] == {"0": 1} and r1["series"]["round"] == 1, r1
time.sleep(0.1)
assert not any(m["op"] == "ended" for m in ex.ev), "a round of a series isn't the end: nobody leaves the game"
lob = ew.ev[-1]["lobby"] if ew.ev[-1]["op"] == "lobby" else ew.lobby()
assert ew.lobby(lambda l: l["series"] and l["series"]["round"] == 1)["state"] == "playing"
assert call(W, {"op": "rematch"})["code"] == "not_ended", "rematch waits for the series"
st2 = ex.wait(lambda m: m["op"] == "start" and m["series"]["round"] == 2, "round 2 starts by itself")
assert st2["slot"] == 1 and st2["session"] != st["session"], "the same players, a new table"
L = ew.lobby(lambda l: l["series"]["round"] == 2)
assert next(x for x in L["members"] if x["user"] == YID)["slot"] is None, "the queue waits for the end of the series"
win_round(2)
end = ex.wait(lambda m: m["op"] == "ended", "the series ends")
assert end["series"]["wins"] == {"0": 2} and end["outcome"]["winners"] == [0], end
L = ew.lobby(lambda l: l["state"] == "ended")
assert next(x for x in L["members"] if x["user"] == YID)["slot"] is not None, "now the rotation acts: yuri plays"
lb = ok(requests.get(f"{B}/api/games/stats/{PK}/leaderboard", headers=H(W), params={"game": "ttt", "stat": "wins"}))
assert any(r["user"] == WID and r["value"] == 2 for r in lb["rows"]), lb

# ---- keeping the lobby as a private space (it was invited people): its people and chat move in
assert call(W, {"op": "set_access", "access": "invited"})["ok"]
for e in (ew, ex): e.clear()
assert call(X, {"op": "chat", "text": "good game"})["ok"]
ew.wait(lambda m: m["op"] == "chat" and m["text"] == "good game", "chat")
assert call(X, {"op": "keep", "as": "space", "guild": gid})["code"] == "not_host"
assert call(W, {"op": "keep", "as": "space", "guild": gid})["code"] == "not_allowed", "adding spaces needs Manage spaces"
# boss (owner) hosts a lobby with wren and keeps it
call(Y, {"op": "leave"}); call(X, {"op": "leave"}); call(W, {"op": "leave"})
assert call(A, {"op": "host", "game": "ttt", "access": "invited"})["ok"]
LA = ea.lobby(lambda l: l["game"] == "ttt")
ok(requests.post(B + "/api/games/invite", headers=H(A), json={"lobby": LA["id"], "users": [WID]}))
assert call(W, {"op": "join", "id": LA["id"]})["ok"]
assert call(W, {"op": "chat", "text": "keep this one"})["ok"]
ea.wait(lambda m: m["op"] == "chat" and m["text"] == "keep this one", "chat")
assert call(A, {"op": "keep", "as": "moon"})["code"] == "bad_keep"
ea.clear()
assert call(A, {"op": "keep", "as": "space", "guild": gid, "name": "Game night"})["ok"]
kept = ea.wait(lambda m: m["op"] == "kept", "kept")["kept"]
cid = kept["channel"]
LA = ea.lobby(lambda l: l["access"] == "space")
assert LA["origin"]["kind"] == "space" and LA["origin"]["channel"] == cid and LA["join"] == "space"
acc = ok(requests.get(f"{B}/api/channels/{cid}/access", headers=H(A)))
assert acc["access"] == "private" and set(acc["members"]) == {AID, WID}, acc
ch = ew.got("CHANNEL_CREATE", lambda d: d["id"] == cid)
assert ch["kind"] == "game" and ch["app_id"] == PK and ch["game"] == "ttt" and ch["access"] == "private"
time.sleep(0.3)
assert not any(t == "CHANNEL_CREATE" and d.get("id") == cid for (t, d) in ex.other), "a private space isn't shown to people outside it"
assert requests.get(f"{B}/api/channels/{cid}/messages", headers=H(X)).status_code in (403, 404), "nor its chat"
msgs = ok(requests.get(f"{B}/api/channels/{cid}/messages", headers=H(W)))
assert [x["content"] for x in sorted(msgs, key=lambda x: x["id"])] == ["keep this one"], msgs
assert not any(c["id"] == cid for g in Ear(X).ready["guilds"] for c in g["channels"]), "not in xena's server list either"
assert any(c["id"] == cid for g in Ear(W).ready["guilds"] for c in g["channels"])
# the space: the same place every time (who's here now, who usually comes)
sp = places(W)["spaces"]
assert len(sp) == 1 and sp[0]["channel"] == cid and sp[0]["here"] == ["boss", "wren"] and sp[0]["access"] == "private" and sp[0]["lobby"] == LA["id"], sp
assert places(X)["spaces"] == []
assert call(X, {"op": "enter", "channel": cid})["code"] == "space_only"
# public: everyone in the server comes in; the staff lock keeps newcomers out
ok(requests.put(f"{B}/api/channels/{cid}/access", headers=H(A), json={"access": "public"}))
assert requests.put(f"{B}/api/channels/{cid}/access", headers=H(W), json={"access": "public"}).status_code == 403
ex.got("CHANNEL_CREATE", lambda d: d["id"] == cid)
ok(requests.post(f"{B}/api/channels/{cid}/lock", headers=H(A), json={"locked": True}))
assert call(X, {"op": "enter", "channel": cid})["code"] == "locked"
ok(requests.post(f"{B}/api/channels/{cid}/lock", headers=H(A), json={"locked": False}))
ex.clear()
assert call(X, {"op": "enter", "channel": cid})["ok"]
ex.lobby(lambda l: l["id"] == LA["id"])
# coming in: the lobby's chat so far
log = ex.wait(lambda m: m["op"] == "chat_log", "chat log on coming in")
assert [c["text"] for c in log["lines"]] == ["keep this one"], log
# everyone leaves; the space stays, and the next person in starts its lobby again
for t in (A, W, X): call(t, {"op": "leave"})
sp = places(X)["spaces"][0]
assert sp["lobby"] is None and sp["here"] == [] and "xena" in sp["usually"], sp
ex.clear()
assert call(X, {"op": "enter", "channel": cid})["ok"]
LX = ex.lobby(lambda l: l["origin"]["kind"] == "space")
assert LX["host"] == XID and LX["game"] == "ttt" and LX["access"] == "space"
assert call(X, {"op": "set_access", "access": "open"})["code"] == "bad_access", "a space's lobby follows the space"
assert call(X, {"op": "keep", "as": "space", "guild": gid})["code"] == "kept"
call(X, {"op": "leave"})

# ---- an open lobby kept as a new server: an open server, everyone a member, the lobby its first space
ey.clear(); ez.clear()
assert call(Y, {"op": "host", "game": "ttt", "access": "open"})["ok"]
LY = ey.lobby(lambda l: l["game"] == "ttt")
assert call(Z, {"op": "join", "id": LY["id"]})["ok"]
ey.clear(); ez.clear()
r = call(Y, {"op": "keep", "as": "server", "server_name": "Tic Club"})
assert r["code"] == "not_allowed", "only people who may make servers here"
ok(requests.put(B + "/api/admin/settings", headers=H(A), json={"guild_create": "all"}))
assert call(Y, {"op": "keep", "as": "server", "server_name": "Tic Club"})["ok"]
kept = ey.wait(lambda m: m["op"] == "kept", "kept as a server")["kept"]
g2 = ez.got("GUILD_CREATE", lambda d: d["guild"]["id"] == kept["guild"])
assert g2["guild"]["name"] == "Tic Club" and g2["guild"]["join_mode"] == "open", g2["guild"]
assert [c["kind"] for c in g2["channels"]] == ["game"] and g2["channels"][0]["access"] == "public" and g2["channels"][0]["id"] == kept["channel"]
assert {mm["user"]["id"] for mm in g2["members"]} == {YID, ZID}
ey.lobby(lambda l: l["origin"]["kind"] == "space" and l["origin"]["guild"] == kept["guild"])
for t in (Y, Z): call(t, {"op": "leave"})
# an invited-people lobby kept as a server: invite only
assert call(Y, {"op": "host", "game": "ttt", "access": "invited"})["ok"]
ey.clear()
assert call(Y, {"op": "keep", "as": "server"})["ok"]
k2 = ey.wait(lambda m: m["op"] == "kept", "kept")["kept"]
assert ey.got("GUILD_CREATE", lambda d: d["guild"]["id"] == k2["guild"])["guild"]["join_mode"] == "invite"
call(Y, {"op": "leave"})

# ---- spaces made directly for a game, and space access on any space type
gs = ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(A), json={"name": "Tic", "kind": "game", "app_id": PK, "game": "ttt"}))
assert gs["kind"] == "game" and gs["access"] == "public"
assert requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(A), json={"name": "x", "kind": "game", "app_id": "nope"}).status_code == 400
priv = ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(A), json={"name": "secret", "kind": "text", "access": "private", "members": [WID]}))
assert priv["access"] == "private"
assert ok(requests.get(f"{B}/api/channels/{priv['id']}/access", headers=H(W)))["members"] != []
assert requests.get(f"{B}/api/channels/{priv['id']}/messages", headers=H(Y)).status_code in (403, 404)
ok(requests.get(f"{B}/api/channels/{priv['id']}/messages", headers=H(W)))
# a role can be let in
role = ok(requests.post(f"{B}/api/guilds/{gid}/roles", headers=H(A), json={"name": "Players"}))
ok(requests.put(f"{B}/api/guilds/{gid}/members/{YID}/roles/{role['id']}", headers=H(A)))
ok(requests.put(f"{B}/api/channels/{priv['id']}/access", headers=H(A), json={"access": "private", "members": [WID], "roles": [role["id"]]}))
ok(requests.get(f"{B}/api/channels/{priv['id']}/messages", headers=H(Y)))

# ---- lobby voice: extra voice channels (game lobbies), private ones, gone when everyone hangs up
# a team game: wren and xena on team 1, yuri on team 2, zane watching
assert call(W, {"op": "host", "game": "team", "access": "open"})["ok"]
LT = ew.lobby(lambda l: l["game"] == "team")
for t in (X, Y, Z): assert call(t, {"op": "join", "id": LT["id"]})["ok"]
assert call(Z, {"op": "spectate", "on": True})["ok"]
for t in (X, Y): call(t, {"op": "ready", "on": True})
L = ew.lobby(lambda l: len(l["members"]) == 4 and any(x["user"] == ZID and x["spectator"] for x in l["members"]) and all(x["ready"] for x in l["members"] if x["slot"] is not None))
assert {x["user"]: x["slot"] for x in L["members"]} == {WID: 0, XID: 1, YID: 2, ZID: None}, L["members"]
ok(requests.post(B + "/api/games/voice/join", headers=H(Y), json={"lobby": LT["id"]}))
ey.wait(lambda m: m["op"] == "voice_route" and m["room"] == "lobby", "lobby voice")
assert call(Y, {"op": "voice_channel_new", "name": "Yuri & Zane", "private": True})["ok"]
chid = ey.wait(lambda m: m["op"] == "voice_channel", "made")["id"]
c = ey.lobby(lambda l: l["channels"])["channels"][0]
assert c["name"] == "Yuri & Zane" and c["private"] and c["in"] == [YID] and c["may_join"] and c["by"] == YID, c
ey.wait(lambda m: m["op"] == "voice_route" and m["room"] == "extra", "in the extra channel")
tok = ok(requests.post(B + "/api/games/voice", headers=H(Y), json={"lobby": LT["id"], "room": "extra"}))
assert tok["room"] == f"game-{LT['id']}-x{chid}" and tok["talk"] is True, tok
assert ez.lobby(lambda l: l["channels"])["channels"][0]["may_join"] is False
assert call(Z, {"op": "voice_channel_join", "id": chid})["code"] == "private"
assert call(X, {"op": "voice_channel_invite", "id": chid, "users": [ZID]})["code"] == "not_in_channel"
assert call(Y, {"op": "voice_channel_invite", "id": chid, "users": [ZID]})["ok"]
ez.lobby(lambda l: l["channels"] and l["channels"][0]["may_join"])
ok(requests.post(B + "/api/games/voice/join", headers=H(Z), json={"lobby": LT["id"]}))
assert call(Z, {"op": "voice_channel_join", "id": chid})["ok"]
ez.wait(lambda m: m["op"] == "voice_route" and m["room"] == "extra", "zane in")
assert requests.post(B + "/api/games/voice", headers=H(X), json={"lobby": LT["id"], "room": "extra"}).status_code == 403, "a token only for your own rooms"
# during a match a player holding a seat can't be in one (it could reach the other team)
ey.ev.clear()
r = call(W, {"op": "start"})
assert r["ok"], r
ey.wait(lambda m: m["op"] == "voice_route" and m["room"] == "team" and m["team"] == 1, "yuri moves to his team's voice")
L = ew.lobby(lambda l: l["state"] == "playing" and next(x for x in l["members"] if x["user"] == YID)["channel"] is None, "players out of extra channels")
assert next(x for x in L["members"] if x["user"] == ZID)["channel"] == chid
assert call(Y, {"op": "voice_channel_join", "id": chid})["code"] == "playing"
assert call(Y, {"op": "voice_channel_new"})["code"] == "playing"
assert requests.post(B + "/api/games/voice", headers=H(Y), json={"lobby": LT["id"], "room": "extra"}).status_code == 403
ok(requests.post(B + "/api/games/voice", headers=H(Z), json={"lobby": LT["id"], "room": "extra"}))
# everyone hangs up: they stay in the lobby, and the channel stays while its maker (yuri) is in
# the lobby, so people can step out to Lobby voice and come back to it
ew.clear()
ok(requests.post(B + "/api/games/voice/leave", headers=H(Z), json={"lobby": LT["id"]}))
L = ew.lobby(lambda l: [c["id"] for c in l["channels"]] == [chid] and l["channels"][0]["in"] == [])
assert any(x["user"] == ZID for x in L["members"]), "hanging up keeps you in the lobby"
assert call(Z, {"op": "voice_channel_join", "id": chid})["ok"]
ew.lobby(lambda l: l["channels"] and l["channels"][0]["in"] == [ZID])
assert call(Z, {"op": "voice_channel_join", "id": None})["ok"]
ew.lobby(lambda l: [c["id"] for c in l["channels"]] == [chid] and l["channels"][0]["in"] == [])
# its maker leaves the lobby with nobody in it: gone
ew.clear()
call(Y, {"op": "leave"})
ew.lobby(lambda l: l["channels"] == [])
for t in (W, X, Y, Z): call(t, {"op": "leave"})

# ---- in_game "none": nobody playing talks during a match (the lobby's own voice)
assert call(W, {"op": "host", "game": "quiet", "access": "open"})["ok"]
LQ = ew.lobby(lambda l: l["game"] == "quiet")
assert LQ["voice"]["in_game"] == "none"
assert call(X, {"op": "join", "id": LQ["id"]})["ok"]
assert call(Y, {"op": "join", "id": LQ["id"], "spectate": True})["ok"]
call(X, {"op": "ready", "on": True})
ok(requests.post(B + "/api/games/voice/join", headers=H(X), json={"lobby": LQ["id"]}))
ex.wait(lambda m: m["op"] == "voice_route" and m["room"] == "lobby", "lobby voice before the match")
ew.lobby(lambda l: any(x["user"] == XID and x["ready"] for x in l["members"]))
assert call(W, {"op": "start"})["ok"]
r = ex.wait(lambda m: m["op"] == "voice_route" and m["room"] == "none", "no room during the match")
assert r["game_room"] is False and r["rooms"] == []
assert requests.post(B + "/api/games/voice", headers=H(X), json={"lobby": LQ["id"]}).status_code == 400, "no token to talk with"
ey.wait(lambda m: m["op"] == "voice_route" and m["room"] == "spectators", "spectators still talk among themselves")
for t in (W, X, Y): call(t, {"op": "leave"})

# ---- a warm lobby stops keeping the game running after a while with nobody pressing Start
RT = "lobby.warm"
rm = {"id": RT, "name": "Warm", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
      "games": [{"id": "race", "name": "Race", "slots": {"min": 1, "max": 2}, "kids_ok": True, "server": "dedicated", "options": []}],
      "client": {"web": "client/web/index.html"},
      "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"},
                 "rt": {"input_hz": 20, "snap_hz": 10}, "warm": "on_lobby", "idle_shutdown_s": 10}}
rf = {"server/linux/dot-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(rm, rf)))
def running():
    return [x for x in ok(requests.get(B + "/api/games/servers", headers=H(A)))["servers"] if x["kind"] == "dedicated" and x["package"] == RT and not x["stopping"]]
assert requests.put(B + "/api/games/admin", headers=H(A), json={"warm_minutes": 0}).status_code == 400
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"warm_minutes": 5}))
assert ok(requests.get(B + "/api/games/admin", headers=H(A)))["warm_minutes"] == 5
ew.clear()
assert call(W, {"op": "host", "game": "race"}, RT)["ok"]
LR = ew.lobby(lambda l: l["game"] == "race")
assert LR["program"] == "running", "warm: the game runs while the lobby waits"
until(lambda: running(), "warm on lobby")
# nobody presses Start: after the warm time the lobby stops keeping it, and it stops when idle
ew.lobby(lambda l: l["program"] == "not_running", "not running any more")
until(lambda: not running(), "the game stopped", 10)
# Start starts it again
assert call(W, {"op": "start"}, RT)["ok"]
ew.wait(lambda m: m["op"] == "start", "started")
until(lambda: running(), "running again")
call(W, {"op": "leave"}, RT)
print("games lobby ok")
