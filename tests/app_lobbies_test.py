# App lobbies (APP_PROTOCOL section 2.1; proposal 2026-12-11): an app has one lobby per shared
# thing. The manifest lists the kinds; the app opens one with lobby.open and says who its
# people are. Only those people get its chat, see it listed, can bookmark it, or see its place
# in a server. People taken out lose it at once. An idle lobby closes by itself and its chat
# stays. A lobby kind anyone may be in is listed for everyone and people let themselves in.
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188 and LLAMBLE_APP_LOBBY_IDLE_MS=2000 (run_all.sh).
import base64, hashlib, io, json, os, sys, threading, time, zipfile
import requests
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
DIR = os.path.dirname(os.path.abspath(__file__))
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:400])
    return r.json() if r.text else None


def until(f, what, timeout=10):
    end = time.time() + timeout
    while True:
        v = f()
        if v:
            return v
        assert time.time() < end, what
        time.sleep(0.15)


LOBBIES = [
    {"kind": "list", "name": "List", "people": "access", "shows": "people", "ends": "idle", "server_space": True},
    {"kind": "auction", "name": "Auction", "people": "anyone", "shows": "everyone", "ends": "app", "voice": False},
]


def package(pid, **extra):
    m = {
        "id": pid, "kind": "app", "name": "Gifts", "version": "1.0.0", "protocol": "llamble-app/1",
        "studio": "Test", "publisher": "Test", "category": "family", "rating": "e", "icon": "icon.png",
        "surfaces": ["library", "space"], "permissions": ["share_cards"],
        "storage": [{"kind": "notes", "name": "Notes", "personal": False, "keep": "forever"}],
        "client": {"web": "client/web/index.html"},
        "server": {"builds": {"linux-x64": "server/linux/notes"}, "needs": {"ram_mb": 64, "disk_mb": 10}},
        "lobbies": LOBBIES,
    }
    m.update(extra)
    files = {"server/linux/notes": open(os.path.join(DIR, "fake_app.py"), "rb").read(), "icon.png": PNG,
             "client/web/index.html": b"<!doctype html><title>gifts</title><body style='font:16px sans-serif;color:#fff'>Gifts</body>"}
    m["files"] = {n: {"sha256": hashlib.sha256(d).hexdigest(), "size": len(d)} for n, d in files.items()}
    m["client_builds"] = fake_store.client_builds(m.get("client"), m["files"])
    m.update({"encrypted": False, "format": "llapp/1", "signed_by": "store"})
    mb = json.dumps(m).encode()
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("llamble-app.json", mb)
        z.writestr("llamble-app.sig", fake_store.KEY.sign(mb).hex())
        for n, d in files.items():
            z.writestr("files/" + n, d)
    return buf.getvalue()


class Ear:
    def __init__(self, t):
        self.ev = []
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t)
        self.ready = json.loads(self.ws.recv())["d"]
        threading.Thread(target=self.loop, daemon=True).start()

    def loop(self):
        while True:
            try:
                self.ev.append(json.loads(self.ws.recv()))
            except Exception:
                return

    def got(self, t, pred=lambda d: True):
        return any(e.get("t") == t and pred(e.get("d") or {}) for e in list(self.ev))

    def wait(self, t, pred=lambda d: True, timeout=8):
        until(lambda: self.got(t, pred), f"never got {t}", timeout)


s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 20}))["code"]
reg = lambda n, d: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "display_name": d, "password": "pass-word-123"}))["token"]
DAD, GMA, AMY = reg("dad", "Dad"), reg("grandma", "Grandma"), reg("amy", "Amy")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
MOM_ID, DAD_ID, GMA_ID, AMY_ID = me(MOM), me(DAD), me(GMA), me(AMY)
# a second server only Mom and Grandma are in
g2 = ok(requests.post(B + "/api/guilds", headers=H(MOM), json={"name": "Sisters"}))
g2 = g2.get("id") or g2["guild"]["id"]
inv2 = ok(requests.post(f"{B}/api/guilds/{g2}/invites", headers=H(MOM), json={"max_uses": 5}))["code"]
ok(requests.post(f"{B}/api/invites/{inv2}", headers=H(GMA)))
store = fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text

APP = "test.gifts"
# ---- the manifest: a lobby for chosen people can never be shown to everyone
bad = [dict(LOBBIES[0], shows="everyone")]
r = requests.post(B + "/api/games/packages", headers=H(MOM), data=package(APP, lobbies=bad))
assert r.status_code == 400 and "shown to everyone" in r.text, r.text
r = requests.post(B + "/api/games/packages", headers=H(MOM), data=package(APP, lobbies=[{"kind": "Bad Kind", "name": "x"}]))
assert r.status_code == 400, r.text
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=package(APP)))


def svc(t, service, params, place=None, door="home"):
    r = ok(requests.post(f"{B}/api/apps/{APP}/call", headers=H(t), json={"method": "svc", "params": {"service": service, "params": params}, "place": place, "door": door}))
    assert r.get("ok"), r
    return r["result"]


lobbies = lambda t: ok(requests.get(B + "/api/apps/lobbies", headers=H(t)))["lobbies"]
ears = {n: Ear(t) for n, t in (("mom", MOM), ("dad", DAD), ("gma", GMA), ("amy", AMY))}

# ---- Mom starts working on the list of gifts for Amy: a lobby for Mom, Dad and Grandma. Not Amy.
r = svc(MOM, "lobby.open", {"kind": "list", "thing": "list-amy", "name": "Shopping for Amy", "people": [MOM_ID, DAD_ID, GMA_ID], "by": MOM_ID})
assert r["ok"], r
place = r["result"]["place"]
L = place["id"]
assert place["kind"] == "lobby" and place["name"] == "Shopping for Amy" and place["lobby"] == {"kind": "list", "thing": "list-amy", "open": True}, place
assert set(place["members"]) == {MOM_ID, DAD_ID, GMA_ID}
for n in ("mom", "dad", "gma"):
    ears[n].wait("CHANNEL_CREATE", lambda d: d.get("id") == L and d.get("kind") == "applobby")
    ears[n].wait("APP_LOBBIES")
time.sleep(0.5)
assert not ears["amy"].got("CHANNEL_CREATE") and not ears["amy"].got("APP_LOBBIES"), "Amy hears nothing about her own list"
mine = lobbies(DAD)
assert len(mine) == 1 and mine[0]["id"] == L and mine[0]["open"] and mine[0]["mine"] and mine[0]["people"] == 3 and mine[0]["can"]["server_space"] and mine[0]["can"]["voice"], mine
assert lobbies(AMY) == [], "and sees nothing"
# an unknown kind, or opened by someone who isn't one of its people: refused
bad = ok(requests.post(f"{B}/api/apps/{APP}/call", headers=H(MOM), json={"method": "svc", "params": {"service": "lobby.open", "params": {"kind": "nope", "thing": "x", "name": "x", "people": [MOM_ID], "by": MOM_ID}}}))["result"]
assert not bad["ok"] and bad["error"]["code"] == "bad_request", bad
bad = ok(requests.post(f"{B}/api/apps/{APP}/call", headers=H(MOM), json={"method": "svc", "params": {"service": "lobby.open", "params": {"kind": "list", "thing": "y", "name": "y", "people": [DAD_ID], "by": AMY_ID}}}))["result"]
assert not bad["ok"] and bad["error"]["code"] == "forbidden", bad
# opening it again gives the same lobby
again = svc(DAD, "lobby.open", {"kind": "list", "thing": "list-amy", "people": [MOM_ID, DAD_ID, GMA_ID], "by": DAD_ID})["result"]["place"]
assert again["id"] == L

# ---- its chat and its voice are for its people only
msg = ok(requests.post(f"{B}/api/channels/{L}/messages", headers=H(DAD), json={"content": "the blue bike?"}))
ears["gma"].wait("MESSAGE_CREATE", lambda d: d.get("channel_id") == L)
assert requests.get(f"{B}/api/channels/{L}/messages", headers=H(AMY)).status_code in (403, 404)
assert requests.post(f"{B}/api/channels/{L}/messages", headers=H(AMY), json={"content": "hi"}).status_code in (403, 404)
assert requests.post(f"{B}/api/channels/{L}/voice", headers=H(AMY)).status_code in (403, 404)
assert requests.post(f"{B}/api/apps/lobbies/{L}/join", headers=H(AMY)).status_code == 404, "a lobby for chosen people looks like it isn't there"
# the app's screens open in the lobby (door "lobby"), for its people only
got = ok(requests.post(f"{B}/api/apps/{APP}/call", headers=H(GMA), json={"method": "echo", "place": L, "door": "lobby"}))
assert got["ok"] and got["result"]["door"] == "lobby" and got["result"]["place"]["id"] == L, got
assert requests.post(f"{B}/api/apps/{APP}/open", headers=H(AMY), json={"door": "lobby", "place": L}).status_code == 404
ok(requests.post(f"{B}/api/apps/{APP}/open", headers=H(GMA), json={"door": "lobby", "place": L}))

# ---- a bookmark is yours alone; a place in a server is for the lobby's people in that server
bm = [{"kind": "lobby", "app": APP, "target": L}]
got = ok(requests.put(B + "/api/apps/bookmarks", headers=H(DAD), json={"bookmarks": bm}))["bookmarks"]
assert got[0]["lobby"]["name"] == "Shopping for Amy", got
assert requests.put(B + "/api/apps/bookmarks", headers=H(AMY), json={"bookmarks": bm}).status_code == 400
assert requests.post(f"{B}/api/apps/lobbies/{L}/pin", headers=H(AMY), json={"guild_id": gid}).status_code == 404
assert requests.post(f"{B}/api/apps/lobbies/{L}/pin", headers=H(DAD), json={"guild_id": g2}).status_code == 404, "Dad isn't in that server"
ok(requests.post(f"{B}/api/apps/lobbies/{L}/pin", headers=H(MOM), json={"guild_id": gid}))
ok(requests.post(f"{B}/api/apps/lobbies/{L}/pin", headers=H(MOM), json={"guild_id": g2}))
assert set(lobbies(MOM)[0]["guilds"]) == {gid, g2} and lobbies(DAD)[0]["guilds"] == [gid] and set(lobbies(GMA)[0]["guilds"]) == {gid, g2}
assert lobbies(AMY) == []
# nothing about it in what Amy's app is sent when it starts
amy_ready = Ear(AMY).ready
assert L not in json.dumps(amy_ready) and "Shopping for Amy" not in json.dumps(amy_ready)
assert any(c["id"] == L for c in Ear(DAD).ready["dms"])
ok(requests.delete(f"{B}/api/apps/lobbies/{L}/pin/{g2}", headers=H(GMA)))
assert lobbies(MOM)[0]["guilds"] == [gid]

# ---- nobody on it: it closes by itself; the chat and the bookmark stay; going in opens it again
until(lambda: lobbies(MOM)[0]["open"] is False, "the idle lobby never closed", 12)
assert lobbies(DAD)[0]["guilds"] == [gid] and ok(requests.get(B + "/api/apps/bookmarks", headers=H(DAD)))["bookmarks"][0]["lobby"]["open"] is False
assert ok(requests.get(f"{B}/api/channels/{L}/messages", headers=H(MOM)))[0]["content"] == "the blue bike?"
ok(requests.post(f"{B}/api/apps/{APP}/open", headers=H(GMA), json={"door": "lobby", "place": L}))
assert lobbies(MOM)[0]["open"] is True
# while someone has it open, it stays open
ears["gma"].ws.send(json.dumps({"op": "viewing", "channel_id": L}))
time.sleep(4)
assert lobbies(MOM)[0]["open"] is True, "someone is on it"

# ---- Dad is taken off the list: he loses the lobby, its chat, his bookmark and its place in the server at once
ok(requests.post(f"{B}/api/channels/{L}/voice", headers=H(DAD)))
r = svc(MOM, "lobby.people", {"place": L, "people": [MOM_ID, GMA_ID]})
assert r["ok"] and set(r["result"]["place"]["members"]) == {MOM_ID, GMA_ID}, r
ears["dad"].wait("CHANNEL_DELETE", lambda d: d.get("id") == L)
assert lobbies(DAD) == [] and ok(requests.get(B + "/api/apps/bookmarks", headers=H(DAD)))["bookmarks"] == []
assert requests.get(f"{B}/api/channels/{L}/messages", headers=H(DAD)).status_code in (403, 404)
assert requests.post(f"{B}/api/channels/{L}/voice", headers=H(DAD)).status_code in (403, 404)
assert all(v["user_id"] != DAD_ID for v in Ear(MOM).ready["voice_states"] if v["channel_id"] == L), "and he is off its voice"

# ---- the list is deleted: the lobby goes
r = svc(MOM, "lobby.remove", {"kind": "list", "thing": "list-amy"})
assert r["ok"], r
ears["gma"].wait("CHANNEL_DELETE", lambda d: d.get("id") == L)
assert lobbies(MOM) == [] and requests.get(f"{B}/api/channels/{L}/messages", headers=H(MOM)).status_code in (403, 404)
assert svc(MOM, "lobby.get", {"kind": "list", "thing": "list-amy"})["result"]["place"] is None

# ---- a kind anyone may be in (an auction): listed for everyone, people let themselves in, no voice
r = svc(DAD, "lobby.open", {"kind": "auction", "thing": "lot-7", "name": "Lot 7: a lamp", "people": [], "by": DAD_ID})
A = r["result"]["place"]["id"]
seen = lobbies(AMY)
assert len(seen) == 1 and seen[0]["id"] == A and not seen[0]["mine"] and seen[0]["can"]["join"] and not seen[0]["can"]["voice"] and not seen[0]["can"]["server_space"], seen
assert requests.get(f"{B}/api/channels/{A}/messages", headers=H(AMY)).status_code in (403, 404), "not in it yet"
ok(requests.post(f"{B}/api/apps/lobbies/{A}/join", headers=H(AMY)))
assert lobbies(AMY)[0]["mine"] and ok(requests.get(f"{B}/api/channels/{A}/messages", headers=H(AMY))) == []
assert requests.post(f"{B}/api/channels/{A}/voice", headers=H(AMY)).status_code == 400, "this kind has no voice"
assert requests.post(f"{B}/api/apps/lobbies/{A}/pin", headers=H(AMY), json={"guild_id": gid}).status_code == 400
time.sleep(4)
assert lobbies(GMA)[0]["open"] is True, "it ends when the app says so, not when it's quiet"
assert svc(DAD, "lobby.close", {"place": A})["ok"]
assert lobbies(GMA) == [] and lobbies(AMY)[0]["open"] is False
print("app lobbies ok")
