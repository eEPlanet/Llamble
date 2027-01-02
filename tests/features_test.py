# Features: what the Master Admin turns off for the whole instance (Settings, Features). Every
# switch is tried over the API, as an app that doesn't know about it would: off is refused with
# words that say so, for the Master Admin too, whoever is in it is taken out, nothing is deleted
# and it's all back when it's turned on again. Also Bran's case: games on, with DMs, parties and
# voice off (lobbies stay, with their text chat). Args: base_url
# Needs the voice server settings, LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087,
# LLAMBLE_GAME_VOICE_MS=300 and LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets them).
import os, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import base64, json, sys, time
import requests
from websocket import create_connection, WebSocketTimeoutException
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
n_checks = 0


def ok(r):
    global n_checks; n_checks += 1
    assert r.status_code < 300, (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.json() if r.text else None


def no(r, *codes):
    global n_checks; n_checks += 1
    assert r.status_code in (codes or (400, 403, 404)), (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.text


def call(m, t, path, **k):
    return requests.request(m, B + path, headers=H(t), **k)


get, post, put, patch, dele = (lambda m: lambda t, p, **k: call(m, t, p, **k))("GET"), (lambda t, p, j=None, **k: call("POST", t, p, json=j, **k)), (lambda t, p, j=None: call("PUT", t, p, json=j)), (lambda t, p, j=None: call("PATCH", t, p, json=j)), (lambda t, p: call("DELETE", t, p))


class WS:
    def __init__(s, t):
        s.w = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t, timeout=5)
        s.ready = json.loads(s.w.recv())["d"]

    def drain(s, wait=0.7):
        out = []; end = time.time() + wait
        while time.time() < end:
            s.w.settimeout(max(0.05, end - time.time()))
            try:
                m = s.w.recv()
            except WebSocketTimeoutException:
                break
            except Exception:
                out.append({"t": "CLOSED"}); break
            if not m:
                out.append({"t": "CLOSED"}); break
            out.append(json.loads(m))
        return out

    def op(s, **k): s.w.send(json.dumps(k))
    def close(s): s.w.close()


class LK(BaseHTTPRequestHandler):
    calls = []

    def log_message(self, *a): pass

    def do_POST(self):
        b = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        op = self.path.rsplit("/", 1)[1]; LK.calls.append((op, b))
        # everyone in a room is still connected, as far as the voice server can tell
        out = json.dumps({"participants": [{"identity": u, "permission": {"can_publish": True, "can_subscribe": True}} for u in PEOPLE]} if op == "ListParticipants" else {}).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.end_headers(); self.wfile.write(out)


PEOPLE = []
threading.Thread(target=ThreadingHTTPServer(("127.0.0.1", 8087), LK).serve_forever, daemon=True).start()
say = lambda t, c, text, **k: post(t, f"/api/channels/{c}/messages", {"content": text, **k})
voice = lambda t, c: post(t, f"/api/channels/{c}/voice")


def token_sources(tok):
    p = tok.split(".")[1]; return json.loads(base64.urlsafe_b64decode(p + "=" * (-len(p) % 4)))["video"]


def until(f, what, timeout=8):
    end = time.time() + timeout
    while not f():
        assert time.time() < end, what
        time.sleep(0.1)


s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, FAM = s["token"], s["guild_id"]
mom = ok(get(MOM, "/api/users/@me"))["id"]
code = ok(post(MOM, f"/api/guilds/{FAM}/invites", {"max_uses": 9}))["code"]


def join(name):
    j = ok(requests.post(B + "/api/auth/register", json={"invite": code, "username": name, "display_name": name.title(), "password": "pass-word-123"}))
    return j["token"], j["user"]["id"]


SAM, sam = join("sam"); RILEY, riley = join("riley"); ADA, ada = join("ada")
ok(post(MOM, f"/api/admin/users/{ada}/role", {"role": "admin"}))
KID = None
k = ok(post(MOM, "/api/kids", {"username": "kiddo", "password": "kid-pass-123"})); kid = k.get("id") or k["user"]["id"]
KID = ok(requests.post(B + "/api/auth/login", json={"username": "kiddo", "password": "kid-pass-123"}))["token"]
ok(post(MOM, f"/api/kids/{kid}/guilds", {"guild_id": FAM}))
ok(post(MOM, f"/api/kids/{kid}/contacts", {"user": "sam"}))
PEOPLE += [mom, sam, riley, ada, kid]
space = lambda kind, name, **x: ok(post(MOM, f"/api/guilds/{FAM}/channels", {"kind": kind, "name": name, **x}))["id"]
CHAT, ROOM, STAGE, FILMS = space("text", "chat"), space("voice", "Den"), space("stage", "Show"), space("watch", "Films")
SECRET = space("voice", "Office", access="private")

feats = lambda t=None: ok(get(t or MOM, "/api/admin/features"))
turn = lambda **k: ok(put(MOM, "/api/admin/features", k))


def ready(t):
    w = WS(t); r = w.ready; w.close(); return r


chans = lambda t: {c["id"] for g in ready(t)["guilds"] for c in g["channels"]}
dms = lambda t: {d["id"] for d in ready(t)["dms"]}


def off(r, words):
    t = no(r, 403); assert words + " turned off on this instance" in t, t


# ---- everything starts on, and only the Master Admin has the page
f = feats()
assert all(v for k, v in f["on"].items() if k != "games") and f["on"]["games"] is False and f["games_linked"] is False and f["kids"] is True, f
for t in (SAM, ADA):
    no(get(t, "/api/admin/features"), 403); no(put(t, "/api/admin/features", {"dms": False}), 403)
no(put(MOM, "/api/admin/features", {"nonsense": False}), 422, 400)
no(put(MOM, "/api/admin/features", {"games": True}), 400)  # no linked account yet
assert ready(SAM)["config"]["features"]["dms"] is True

# ---- DMs
DM = ok(post(SAM, "/api/users/@me/channels", {"recipient_id": riley}))["id"]
KDM = ok(post(MOM, "/api/users/@me/channels", {"recipient_id": kid}))["id"]
KSAM = ok(post(SAM, "/api/users/@me/channels", {"recipient_id": kid}))["id"]
BOT = ok(post(SAM, "/api/bot/dm"))["id"]
secret = ok(say(SAM, DM, "keep this safe"))["id"]
ok(say(KID, KDM, "hi mom"))
ws, wr = WS(SAM), WS(RILEY)
turn(dms=False)
u = [e for e in ws.drain() if e.get("t") == "CONFIG_UPDATE"]
assert u and u[-1]["d"]["features"]["dms"] is False and u[-1]["d"]["features"]["calls"] is True, u
off(say(SAM, DM, "hello?"), "DMs are")
off(get(SAM, f"/api/channels/{DM}/messages"), "DMs are")
off(post(MOM, "/api/users/@me/channels", {"recipient_id": sam}), "DMs are")  # the Master Admin too
off(post(SAM, "/api/users/@me/channels", {"recipient_id": riley}), "DMs are")
off(post(SAM, "/api/bot/dm"), "DMs are"); off(say(SAM, BOT, "hi"), "DMs are")
off(requests.patch(f"{B}/api/messages/{secret}", headers=H(SAM), json={"content": "x"}), "DMs are")
off(put(SAM, f"/api/messages/{secret}/reactions/%F0%9F%91%8D"), "DMs are")
off(voice(SAM, DM), "DMs are"); off(post(SAM, f"/api/channels/{DM}/ring"), "DMs are")
no(get(ADA, f"/api/channels/{DM}/messages"), 404)  # someone else's DM still doesn't exist
assert not dms(SAM) and not dms(RILEY)
assert not [e for e in wr.drain() if e.get("t", "").startswith("MESSAGE")]
# kids and their parents: messages, not calls; nobody else's
assert dms(KID) == {KDM} and dms(MOM) == {KDM}
ok(say(KID, KDM, "still here")); ok(say(MOM, KDM, "good")); ok(post(KID, "/api/users/@me/channels", {"recipient_id": mom}))
off(voice(KID, KDM), "Calls are"); off(post(MOM, f"/api/channels/{KDM}/ring"), "Calls are")
off(say(SAM, KSAM, "x"), "DMs are"); off(post(SAM, "/api/users/@me/channels", {"recipient_id": kid}), "DMs are")
turn(dms_parents=False)
off(say(KID, KDM, "x"), "DMs are"); assert not dms(KID)
off(post(MOM, "/api/users/@me/channels", {"recipient_id": kid}), "DMs are")
turn(dms_parents=True)
# server invites come as a notification only
G2 = ok(post(MOM, "/api/guilds", {"name": "Book Club"}))["guild"]["id"]
sent = ok(post(MOM, f"/api/guilds/{G2}/invite-people", {"user_ids": [riley]}))["sent"]
card = sent[0]["card_id"]
note = [n for n in ok(get(RILEY, "/api/notifications")) if n["kind"] == "server_invite"][0]
assert note["data"]["card_id"] == card and note["data"]["channel_id"] is None and note["data"]["message_id"] is None, note
assert not dms(RILEY)
ok(get(RILEY, f"/api/invite-cards/{card}")); ok(post(RILEY, f"/api/invite-cards/{card}/join"))
assert G2 in {g["guild"]["id"] for g in ready(RILEY)["guilds"]}
# an older settings page sending back its own copy doesn't turn them on again
old = ok(get(MOM, "/api/admin/settings"))["settings"]; old["features"] = {k: True for k in old["features"]}
ok(put(MOM, "/api/admin/settings", old)); assert feats()["on"]["dms"] is False
# back on: nothing was lost
turn(dms=True)
assert DM in dms(SAM) and [m["content"] for m in ok(get(RILEY, f"/api/channels/{DM}/messages"))] == ["keep this safe"]
ok(say(RILEY, DM, "found it"))

# ---- parties
PARTY = ok(post(SAM, "/api/parties", {"name": "Trip", "user_ids": [riley]}))["id"]
ok(say(SAM, PARTY, "pack snacks")); ok(voice(SAM, PARTY)); ok(voice(RILEY, DM))
assert feats()["in_use"]["parties"] == 1 and feats()["in_use"]["calls"] == 2
turn(parties=False)
until(lambda: feats()["in_use"]["parties"] == 0, "taken out of the party's call")
assert feats()["in_use"]["calls"] == 1, "a DM call goes on"
off(say(SAM, PARTY, "x"), "Parties are"); off(post(SAM, "/api/parties", {"name": "New", "user_ids": [riley]}), "Parties are")
off(voice(SAM, PARTY), "Parties are"); off(patch(SAM, f"/api/parties/{PARTY}", {"name": "x"}), "Parties are")
off(post(RILEY, f"/api/channels/{DM}/call/add", {"user_ids": [sam]}), "Parties are")
off(post(MOM, f"/api/guilds/{FAM}/invite-party", {"party_id": PARTY}), "Parties are")
assert PARTY not in dms(SAM) and DM in dms(SAM)
turn(parties=True); assert PARTY in dms(RILEY); ok(say(RILEY, PARTY, "ok"))

# ---- calls (and voicemail)
ok(get(SAM, "/api/voicemail")); ws.drain(0.2)
ok(post(RILEY, f"/api/channels/{DM}/ring")); assert any(e.get("t") == "CALL_RING" for e in ws.drain())
turn(calls=False)
ev = ws.drain(); assert any(e.get("t") == "CALL_RING_END" for e in ev), ev
assert feats()["in_use"]["calls"] == 0
off(voice(SAM, DM), "Calls are"); off(voice(SAM, PARTY), "Calls are"); off(post(SAM, f"/api/channels/{DM}/ring"), "Calls are")
ok(get(SAM, "/api/voicemail"))  # (missed Walkie messages wait there too)
turn(walkie=False); off(get(SAM, "/api/voicemail"), "Calls are"); off(requests.patch(B + "/api/walkie", headers={"Authorization": "Bearer " + SAM}, json={"mode": "on"}), "Walkie is")
assert ready(SAM)["config"]["features"]["walkie"] is False and ready(SAM)["config"]["walkie"]["on"] is False; turn(walkie=True)
ok(say(SAM, DM, "typing instead")); ok(voice(SAM, ROOM)); ok(post(SAM, "/api/voice/leave"))
turn(calls=True); ok(voice(SAM, DM)); ok(post(SAM, "/api/voice/leave"))
# with DMs and parties both off there's nowhere to call; the switch itself stays as it was
turn(dms=False, parties=False); assert ready(SAM)["config"]["features"]["calls"] is False and feats()["on"]["calls"] is True and ready(SAM)["config"]["walkie"]["on"] is False and feats()["on"]["walkie"] is True
turn(dms=True, parties=True)

# ---- voice rooms, shows, Watch Parties: gone from servers, for the owner too
for key, cid, words, kind in (("voice_rooms", ROOM, "Voice rooms are", "voice"), ("shows", STAGE, "Shows are", "stage"), ("watch", FILMS, "Watch Parties are", "watch")):
    ok(voice(MOM, cid)); assert feats()["in_use"][key] == 1
    ws.drain(0.2); turn(**{key: False}); assert feats()["in_use"][key] == 0
    off(voice(MOM, cid), words); off(voice(SAM, cid), words)
    assert cid not in chans(MOM) and cid not in chans(SAM) and CHAT in chans(SAM)
    off(post(MOM, f"/api/guilds/{FAM}/channels", {"kind": kind, "name": "Another"}), words)
    off(post(MOM, "/api/guilds", {"name": "X", "spaces": [{"kind": kind, "name": "Y"}]}), words)
    if kind == "voice":
        no(voice(SAM, SECRET), 404)  # a private one it never knew about isn't given away
        g3 = ok(post(MOM, "/api/guilds", {"name": "Quiet"})); assert [c["kind"] for c in g3["channels"]] == ["text"], g3
    ok(patch(MOM, f"/api/guilds/{FAM}", {"name": "Family"})); ok(say(SAM, CHAT, "text stays"))
    turn(**{key: True}); assert cid in chans(SAM); ok(voice(MOM, cid)); ok(post(MOM, "/api/voice/leave"))
# the older Watch Party switch is the same one
ok(put(MOM, "/api/admin/settings", {"watch_party": False})); assert feats()["on"]["watch"] is False; assert FILMS not in chans(SAM)
turn(watch=True); assert ok(get(MOM, "/api/admin/settings"))["settings"]["watch_party"] is True

# ---- cameras and screen sharing
ok(voice(SAM, ROOM)); assert ok(patch(SAM, "/api/voice/state", {"video": True, "screen": True}))["video"] is True
assert feats()["in_use"]["cameras"] == 1
LK.calls.clear(); turn(cameras=False)
until(lambda: any(o == "UpdateParticipant" and b["identity"] == sam and "CAMERA" not in b["permission"]["canPublishSources"] and "SCREEN_SHARE" in b["permission"]["canPublishSources"] for o, b in LK.calls), "the voice server stops the camera")
assert feats()["in_use"]["cameras"] == 0 and feats()["in_use"]["voice_rooms"] == 1
assert ok(patch(SAM, "/api/voice/state", {"video": True}))["video"] is False
j = ok(voice(RILEY, ROOM)); assert j["can_camera"] is False and j["can_screen"] is True and j["can_speak"] is True, j
assert set(token_sources(j["token"])["canPublishSources"]) == {"microphone", "screen_share", "screen_share_audio"}
turn(screens=False)
j = ok(voice(RILEY, ROOM)); assert j["can_screen"] is False and token_sources(j["token"])["canPublishSources"] == ["microphone"], j
j = ok(voice(RILEY, FILMS)); assert "screen_share" in token_sources(j["token"])["canPublishSources"], "a film from your own device is not screen sharing"
turn(cameras=True, screens=True); ok(post(RILEY, "/api/voice/leave")); ok(post(SAM, "/api/voice/leave"))

# ---- games and lobbies: the case Bran asked for
fake_store.start(8188)
link = ok(post(MOM, "/api/games/admin/link", {"server": B}))["url"]
assert "Linked" in requests.get(link).text
PK = "rt.race"
m = {"id": PK, "name": "Race", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
     "games": [{"id": "race", "name": "Race", "slots": {"min": 1, "max": 4}, "kids_ok": True, "server": "dedicated", "spectate": {"allowed": True, "modes": ["feed"]}, "options": []}],
     "client": {"web": "client/web/index.html"},
     "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"}, "rt": {"input_hz": 20, "snap_hz": 10}, "warm": "on_start"}}
files = {"server/linux/dot-server": open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=fake_store.signed_package(m, files)))
GAME = space("game", "Race Night", app_id=PK, game="race")
gcall = lambda t, msg: ok(post(t, "/api/games/call", {"package": PK, "msg": msg}))


def lobby(w):
    end = time.time() + 6
    while time.time() < end:
        for e in w.drain(0.3):
            if e.get("t") == "GAME" and e["d"]["msg"].get("op") == "lobby":
                return e["d"]["msg"]["lobby"]
    raise AssertionError("no lobby")


ws.drain(0.2); assert gcall(SAM, {"op": "host", "game": "race", "origin": PARTY})["ok"]; L = lobby(ws)["id"]
ok(voice(SAM, PARTY))
until(lambda: post(SAM, "/api/games/voice", {"lobby": L}).status_code == 400, "only the call's people: the party's call is their voice")
assert gcall(RILEY, {"op": "join", "id": L})["ok"]
until(lambda: post(SAM, "/api/games/voice", {"lobby": L}).status_code == 200, "someone not on the call joined: the lobby's channel")
assert token_sources(ok(post(SAM, "/api/games/voice", {"lobby": L}))["token"])["room"] == f"game-{L}"
turn(dms=False, parties=False, voice_rooms=False)
until(lambda: feats()["in_use"]["calls"] == 0, "out of the call")
assert feats()["in_use"]["games"] == 2, "the lobby stays"
lob = lambda t, tok: post(t, "/api/games/voice", {"lobby": tok})
until(lambda: lob(SAM, L).status_code == 200, "the lobby has a voice of its own now")
assert token_sources(ok(lob(SAM, L))["token"])["room"] == f"game-{L}"
ok(post(SAM, "/api/games/voice/join", {"lobby": L})); assert feats()["in_use"]["lobby_voice"] == 1
ws.drain(0.2); wr.drain(0.2); assert gcall(SAM, {"op": "chat", "text": "ready?"})["ok"]
assert any("ready?" in json.dumps(e) for e in wr.drain()), "lobby text chat works"
turn(lobby_voice=False)
assert feats()["in_use"]["lobby_voice"] == 0
ev = ws.drain(); assert any(e.get("t") == "GAME" and e["d"]["msg"].get("op") == "lobby_voice" and e["d"]["msg"]["on"] is False for e in ev), ev
off(lob(SAM, L), "Voice in game lobbies is"); off(post(RILEY, "/api/games/voice/join", {"lobby": L}), "Voice in game lobbies is")
wr.drain(0.2); assert gcall(SAM, {"op": "chat", "text": "typing then"})["ok"]; assert any("typing then" in json.dumps(e) for e in wr.drain())
until(lambda: any(o == "RemoveParticipant" and b["room"] == f"game-{L}" for o, b in LK.calls), "taken off the lobby's voice room")
# games off: lobbies close, game spaces go, and back on they return
assert GAME in chans(SAM); turn(games=False)
assert feats()["in_use"]["games"] == 0 and GAME not in chans(SAM) and ready(SAM)["config"]["games"]["on"] is False
off(post(SAM, "/api/games/call", {"package": PK, "msg": {"op": "host", "game": "race"}}), "Games are")
turn(games=True, dms=True, parties=True, voice_rooms=True, lobby_voice=True); assert GAME in chans(SAM) and PARTY in dms(SAM)

turn(parties=False); r = gcall(SAM, {"op": "host", "game": "race", "origin": PARTY}); assert not r.get("ok") and "turned off on this instance" in json.dumps(r), r
turn(parties=True)

# ---- apps
def app_package():
    import hashlib, io, zipfile
    fs = {"server/linux/notes": open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "fake_app.py"), "rb").read(), "icon.png": base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="), "client/web/index.html": b"<!doctype html>"}
    m = {"id": "test.notes", "kind": "app", "name": "Notes", "version": "1.0.0", "protocol": "llamble-app/1", "studio": "Test", "publisher": "Test", "category": "family", "rating": "e", "icon": "icon.png",
         "surfaces": ["library", "space"], "permissions": [], "storage": [{"kind": "notes", "name": "Notes", "personal": False, "keep": "forever"}], "client": {"web": "client/web/index.html"},
         "server": {"builds": {"linux-x64": "server/linux/notes"}, "needs": {"ram_mb": 64, "disk_mb": 10}}, "always_on": True}
    m["files"] = {n: {"sha256": hashlib.sha256(d).hexdigest(), "size": len(d)} for n, d in fs.items()}
    m["client_builds"] = fake_store.client_builds(m["client"], m["files"]); m.update({"encrypted": False, "format": "llapp/1", "signed_by": "store"})
    mb = json.dumps(m).encode(); buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("llamble-app.json", mb); z.writestr("llamble-app.sig", fake_store.KEY.sign(mb).hex())
        for n, d in fs.items(): z.writestr("files/" + n, d)
    return buf.getvalue()


ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package()))
APP = space("app", "Our Notes", app_id="test.notes")
use = lambda t: post(t, "/api/apps/test.notes/open", {"door": "space", "place": APP})
ok(use(SAM))
running = lambda: [a for a in ok(get(MOM, "/api/apps/running")).get("programs", ok(get(MOM, "/api/apps/running")).get("running", []))]
turn(apps=False)
off(use(SAM), "Apps are"); off(use(MOM), "Apps are"); off(get(SAM, "/api/apps"), "Apps are"); assert APP not in chans(SAM)
ok(get(MOM, "/api/apps/admin")); ok(get(MOM, "/api/apps/running"))  # still looked after
until(lambda: "test.notes" not in [str(p.get("id") or p.get("app")) for p in running()], "its program stops", 12)
turn(apps=True); assert APP in chans(SAM); until(lambda: use(SAM).status_code == 200, "it starts again", 12)

# ---- a restricted member never gets back what the instance has off, and what's on stays limited
opts = ok(get(MOM, "/api/admin/restrict")); lim = dict(opts["defaults"]) if "defaults" in opts else dict(opts["sets"][0]["limits"])
lim.update(servers={FAM: None}, voice="talk", dms="servers", parties="any", text="write"); ok(put(MOM, f"/api/admin/users/{sam}/restrict", {"limits": lim}))
turn(voice_rooms=False); assert ROOM not in chans(SAM); off(voice(SAM, ROOM), "Voice rooms are"); turn(voice_rooms=True); assert ROOM in chans(SAM)

# ---- kept over a restart: it's in the saved settings
turn(shows=False); assert ok(get(MOM, "/api/admin/settings"))["settings"]["features"]["shows"] is False
print(f"features: all {n_checks} checks passed")
