# Games come from the store, not from a Llamble (Bran, Dec 24). A game added from the store
# keeps only its server part here (the signed manifest, its referee or servers): Add asks the
# store for ?parts=server and no client file is written. Playing it, the Llamble vouches for the
# player and hands back a store link for their build (web or desktop) at the version it runs;
# the desktop app checks that build against the signed manifest at base + llamble-game.json.
# A game installed the old way (whole package, client files here) still plays from here.
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188.
import io, json, sys, zipfile, requests
import fake_store

B = sys.argv[1]
S = "http://127.0.0.1:8188"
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

def game(pid):
    return {"id": pid, "name": "Parts " + pid, "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
            "games": [{"id": "g", "name": "G", "slots": {"min": 1, "max": 1}, "kids_ok": True, "options": []}],
            "client": {"web": "client/web/index.html", "windows-x64": "client/windows/Game.exe"}}
FILES = {"client/web/index.html": b"<!doctype html><title>from the store</title>", "client/windows/Game.exe": b"MZ-windows",
         "data/levels.json": b"{}"}
NEW, OLD = "parts.new", "parts.old"
fake_store.products["parts-new"] = {"title": "Parts New", "package": NEW, "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1,
                                    "server_part": True, "bytes": fake_store.signed_package(game(NEW), FILES)}

# Add from the store: only the server part comes down
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "parts-new"}))
lib = {p["id"]: p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"]}
assert NEW in lib and set(lib[NEW]["builds"]) >= {"web", "windows-x64"}, lib.get(NEW)

# the old way (the whole package uploaded): still served from here
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(game(OLD), FILES)))
o = ok(requests.post(f"{B}/api/games/play/{OLD}", headers=H(W)))
assert "server" not in o and o["url"].startswith("/games/play/"), o
assert requests.get(B + o["url"]).content == FILES["client/web/index.html"]

# playing it: a store link for the player's build, at the version this Llamble runs, no name sent
w = ok(requests.post(f"{B}/api/games/play/{NEW}", headers=H(W)))
assert w["server"] == S and w["url"].startswith("/own/") and w["platform"] == "web" and w["from"] == "store", w
assert requests.get(S + w["url"]).content == FILES["client/web/index.html"]
call = fake_store.inst_play_calls[-1]
assert call == {"package": NEW, "version": "1.0.0", "platform": "web"}, call
# nothing of the client is on this Llamble: only the manifest, its signature and data/
import os, glob
here = [os.path.relpath(f, os.path.join(sys.argv[2], "games", NEW, "1.0.0")) for f in glob.glob(os.path.join(sys.argv[2], "games", NEW, "1.0.0", "**"), recursive=True) if os.path.isfile(f)]
assert sorted(here) == ["files/data/levels.json", "llamble-game.json", "llamble-game.sig"], here
old_here = glob.glob(os.path.join(sys.argv[2], "games", OLD, "1.0.0", "files", "client", "**"), recursive=True)
assert any(f.endswith("index.html") for f in old_here), "the old way keeps its files (moving them over is a later step)"

# the desktop app: its build and the signed manifest to check it against, from the store
n = ok(requests.post(f"{B}/api/games/play/{NEW}?platform=windows-x64", headers=H(W)))
assert n["platform"] == "windows-x64" and n["base"].startswith("/own/") and n["entry"] == "client/windows/Game.exe", n
assert requests.get(S + n["base"] + "client/windows/Game.exe").content == b"MZ-windows"
mb = requests.get(S + n["base"] + "llamble-game.json").content
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
fake_store.KEY.public_key().verify(bytes.fromhex(requests.get(S + n["base"] + "llamble-game.sig").text.strip()), mb)
assert json.loads(mb)["files"]["client/windows/Game.exe"]["sha256"]
assert requests.get(S + n["base"] + "client/web/index.html").status_code == 404, "a Windows link reads only the Windows build"

# the store moved on and dropped the version this Llamble runs: a plain answer, not a broken game
fake_store.products["parts-new"]["version"] = "1.1.0"
r = requests.post(f"{B}/api/games/play/{NEW}", headers=H(W))
assert r.status_code == 400 and "update it on this Llamble" in r.json().get("error", r.json().get("message", "")), r.text
# Bran, Dec 24: an admin's OK only when a server or referee goes on this Llamble. A member may
# add a free game with nothing to run here for everyone; one that brings files here, only an admin
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 3}))["code"]
U = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "uma", "password": "pass-word-123"}))["token"]
SOLO = game("parts.solo"); SOLO["server"] = "none"
fake_store.products["parts-solo"] = {"title": "Parts Solo", "package": "parts.solo", "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1,
                                     "server_part": True, "just_for_me": True, "bytes": fake_store.signed_package(SOLO, {k: v for k, v in FILES.items() if k.startswith("client/")})}
fake_store.products["parts-ref"] = {"title": "Parts Ref", "package": "parts.ref", "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1,
                                    "server_part": True, "bytes": fake_store.signed_package(game("parts.ref"), FILES)}
cat = {i["slug"]: i for i in ok(requests.get(B + "/api/games/store", headers=H(U)))["items"]}
assert cat["parts-solo"]["just_for_me"] is True and cat["parts-ref"]["just_for_me"] is False
r = requests.post(B + "/api/games/store/install", headers=H(U), json={"slug": "parts-ref"})
assert r.status_code == 403 and "admin" in r.text, r.text
assert "parts.ref" not in [p["id"] for p in ok(requests.get(B + "/api/games", headers=H(A)))["packages"]]
ok(requests.post(B + "/api/games/store/install", headers=H(U), json={"slug": "parts-solo"}))
assert "parts.solo" in [p["id"] for p in ok(requests.get(B + "/api/games", headers=H(U)))["packages"]]
here = [f for f in glob.glob(os.path.join(sys.argv[2], "games", "parts.solo", "1.0.0", "**"), recursive=True) if os.path.isfile(f)]
assert sorted(os.path.basename(f) for f in here) == ["llamble-game.json", "llamble-game.sig"], here

# "Just for me": into your own Llamble account (linked), nothing added here
r = requests.post(B + "/api/games/store/mine", headers=H(U), json={"slug": "parts-solo"})
assert r.status_code == 400 and "Link your Llamble account" in r.text, r.text
fake_store.next_account["email"] = "uma@example.com"
url = ok(requests.post(B + "/api/games/account/link", headers=H(U), json={"server": B}))["url"]
assert "Linked" in requests.get(url).text
fake_store.products["parts-mine"] = {"title": "Parts Mine", "package": "parts.mine", "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1,
                                     "just_for_me": True, "bytes": fake_store.signed_package({**game("parts.mine"), "server": "none"}, FILES)}
assert ok(requests.post(B + "/api/games/store/mine", headers=H(U), json={"slug": "parts-mine"})) == {"slug": "parts-mine", "owned": True}
assert [i["slug"] for i in ok(requests.get(B + "/api/games/own", headers=H(U)))["items"]] == ["parts-mine"]
assert "parts.mine" not in [p["id"] for p in ok(requests.get(B + "/api/games", headers=H(A)))["packages"]], "nothing added here"
assert not os.path.exists(os.path.join(sys.argv[2], "games", "parts.mine"))
fake_store.products["parts-paid"] = {**fake_store.products["parts-mine"], "free": False}
assert ok(requests.post(B + "/api/games/store/mine", headers=H(U), json={"slug": "parts-paid"}))["buy"].endswith("/p/parts-paid")
assert requests.post(B + "/api/games/store/mine", headers=H(U), json={"slug": "parts-ref"}).status_code == 400

# joining a lobby without the game: it downloads on their device, everyone sees it, they can't be
# Ready until it's done, and the host may start without them (they watch)
DUO = game("parts.duo"); DUO["server"] = "none"; DUO["games"][0]["slots"] = {"min": 1, "max": 2}
fake_store.products["parts-duo"] = {"title": "Parts Duo", "package": "parts.duo", "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1,
                                    "server_part": True, "just_for_me": False, "bytes": fake_store.signed_package(DUO, {k: v for k, v in FILES.items() if k.startswith("client/")})}
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "parts-duo"}))
import threading, time
from websocket import create_connection
class Ear:
    def __init__(self, t):
        self.ev = []
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t); self.ws.recv()
        threading.Thread(target=self.loop, daemon=True).start()
    def loop(self):
        while True:
            try: m = json.loads(self.ws.recv())
            except Exception: return
            if m.get("t") == "GAME": self.ev.append(m["d"]["msg"])
    def lobby(self, pred, what):
        end = time.time() + 8
        while time.time() < end:
            for m in list(self.ev):
                if m.get("op") == "lobby" and m.get("lobby") and pred(m["lobby"]): return m["lobby"]
            time.sleep(0.05)
        raise AssertionError("timed out waiting for " + what)
ea = Ear(A)
def other(l): return next(m for m in l["members"] if m["user"] != l["host"])
def gcall(t, msg):
    r = requests.post(B + "/api/games/call", headers=H(t), json={"package": "parts.duo", "msg": msg}); return r.json()
assert gcall(A, {"op": "host", "game": "g", "access": "open", "reach": ["here"]})["ok"]
L = ea.lobby(lambda l: l["package"] == "parts.duo", "the lobby")
assert gcall(U, {"op": "join", "id": L["id"]})["ok"]
assert gcall(U, {"op": "download", "done": 460, "total": 1000})["ok"]
um = other(ea.lobby(lambda l: len(l["members"]) == 2 and other(l).get("download"), "their download"))
assert um["download"] == {"done": 460, "total": 1000} and not um["ready"] and um["slot"] is not None, um
assert gcall(U, {"op": "ready", "on": True})["code"] == "downloading"
assert gcall(A, {"op": "start"})["ok"], "the host starts without them"
um = other(ea.lobby(lambda l: l["state"] == "playing", "playing"))
assert um["slot"] is None and um["spectator"], um
assert gcall(U, {"op": "download"})["ok"]
ea.lobby(lambda l: l["state"] == "playing" and not other(l).get("download"), "their download done")

# Free up space: player files an older install left here go (only for games the store knows),
# after a manager presses it; the game then plays from the store
fake_store.products["parts-full"] = {"title": "Parts Full", "package": "parts.full", "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1,
                                     "details": {}, "bytes": fake_store.signed_package(game("parts.full"), FILES)}
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "parts-full"}))
assert os.path.exists(os.path.join(sys.argv[2], "games", "parts.full", "1.0.0", "files", "client", "web", "index.html")), "an old-style store (whole package)"
assert requests.get(B + "/api/games/admin/space", headers=H(U)).status_code == 403
for p_ in fake_store.products.values(): p_.setdefault("details", {})
fake_store.updates_on["on"] = True
ok(requests.post(B + "/api/games/updates/check", headers=H(A), json={}))
fake_store.updates_on["on"] = False
sp = ok(requests.get(B + "/api/games/admin/space", headers=H(A)))
ids = [g["id"] for g in sp["games"]]
assert "parts.full" in ids and OLD not in ids, sp  # (OLD was uploaded by hand: the store doesn't know it)
assert sp["bytes"] == sum(g["bytes"] for g in sp["games"]) and sp["bytes"] >= len(FILES["client/web/index.html"]) + len(FILES["client/windows/Game.exe"])
fr = ok(requests.post(B + "/api/games/admin/space/free", headers=H(A)))
assert "parts.full" in fr["games"] and fr["freed"] == sp["bytes"], fr
assert not os.path.exists(os.path.join(sys.argv[2], "games", "parts.full", "1.0.0", "files", "client"))
assert os.path.exists(os.path.join(sys.argv[2], "games", "parts.full", "1.0.0", "files", "data", "levels.json")), "what it runs stays"
assert os.path.exists(os.path.join(sys.argv[2], "games", OLD, "1.0.0", "files", "client", "web", "index.html"))
pf = ok(requests.post(B + "/api/games/play/parts.full", headers=H(W)))
assert pf.get("from") == "store" and requests.get(S + pf["url"]).content == FILES["client/web/index.html"], pf
assert ok(requests.get(B + "/api/games/admin/space", headers=H(A)))["bytes"] == 0

# Bran, Jan 2: a game that isn't free for every Llamble, which the person owns (their own copy):
# Get games says so, and an admin can add it here
PAID = "parts.paid"
fake_store.products["parts-paid"] = {"title": "Parts Paid", "package": PAID, "version": "1.0.0", "free": False, "min_seats": 1, "seats": 1,
                                     "server_part": True, "bytes": fake_store.signed_package(game(PAID), FILES)}
def listed():
    return {i["slug"]: i for i in ok(requests.get(B + "/api/games/store", headers=H(A)))["items"]}["parts-paid"]
fake_store.next_account["email"] = "boss@example.com"
link = ok(requests.post(B + "/api/games/account/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text
assert listed()["mine"] is False
assert requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "parts-paid"}).status_code == 400, "nobody owns it"
fake_store.own("boss@example.com", "parts-paid", "PARTS-P1", kind="personal")
ok(requests.post(B + "/api/games/account/refresh", headers=H(A)))
assert listed()["mine"] is True and listed()["installed"] is False, listed()
# someone else here owns another: the admin sees that too
fake_store.products["parts-theirs"] = dict(fake_store.products["parts-paid"], title="Parts Theirs", package="parts.theirs",
                                           bytes=fake_store.signed_package(game("parts.theirs"), FILES))
fake_store.next_account["email"] = "uma@example.com"
link = ok(requests.post(B + "/api/games/account/link", headers=H(U), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text
fake_store.own("uma@example.com", "parts-theirs", "PARTS-P2", kind="personal")
ok(requests.post(B + "/api/games/account/refresh", headers=H(U)))
theirs = {i["slug"]: i for i in ok(requests.get(B + "/api/games/store", headers=H(A)))["items"]}["parts-theirs"]
assert theirs["owned_here"] is True and theirs["mine"] is False, theirs
# the owner asks: the admin gets a notice that stays until it's dealt with
def notes(who, kind):
    return [n for n in ok(requests.get(B + "/api/notifications", headers=H(who))) if n["kind"] == kind]
ok(requests.post(B + "/api/games/suggest", headers=H(U), json={"slug": "parts-theirs", "title": "Parts Theirs"}))
assert len(notes(A, "game_request")) == 1 and not notes(U, "game_added"), notes(A, "game_request")
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "parts-theirs"}))
assert not notes(A, "game_request") and len(notes(U, "game_added")) == 1
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "parts-paid"}))
# a game with a server someone owns: they host it on their PC before an admin adds it
def hostable(pid):
    m = game(pid)
    m["hosting"] = ["dedicated", "player_hosted"]
    m["server"] = {"type": "dedicated", "protocol": "llamble-rt/1",
                   "builds": {"linux-x64": "server/linux/s", "windows-x64": "server/windows/s.exe"}}
    m["games"][0]["server"] = "dedicated"
    return m
SERVER = {"server/linux/s": b"linux-server", "server/windows/s.exe": b"windows-server", **FILES}
fake_store.products["parts-host"] = dict(fake_store.products["parts-paid"], title="Parts Host", package="parts.host",
                                         bytes=fake_store.signed_package(hostable("parts.host"), SERVER))
fake_store.own("uma@example.com", "parts-host", "PARTS-P3", kind="personal")
ok(requests.post(B + "/api/games/account/refresh", headers=H(U)))
assert requests.post(B + "/api/games/store/install", headers=H(W), json={"slug": "parts-host", "host": True}).status_code == 403
ok(requests.post(B + "/api/games/store/install", headers=H(U), json={"slug": "parts-host", "host": True}))
item = {i["slug"]: i for i in ok(requests.get(B + "/api/games/store", headers=H(U)))["items"]}["parts-host"]
assert item["hosted_only"] is True and item["installed"] is True, item
assert notes(A, "game_request"), "the admin is flagged when an owner hosts it"
# turned down: the asker is told, the notice goes, and asking again brings it back
ok(requests.delete(B + "/api/games/suggestions/parts-host", headers=H(A)))
assert not notes(A, "game_request") and notes(U, "game_declined")
ok(requests.post(B + "/api/games/play/parts.host", headers=H(U)))
assert not notes(A, "game_request"), "playing doesn't nag after a no"
ok(requests.post(B + "/api/games/suggest", headers=H(U), json={"slug": "parts-host", "title": "Parts Host", "package": "parts.host"}))
assert notes(A, "game_request")[0]["data"]["owners"] == 1
# the admin adds the server: no longer hosted-only, notice gone, asker told
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "parts-host"}))
item = {i["slug"]: i for i in ok(requests.get(B + "/api/games/store", headers=H(U)))["items"]}["parts-host"]
assert item["hosted_only"] is False and not notes(A, "game_request"), item
assert listed()["installed"] is True
assert PAID in {p["id"] for p in ok(requests.get(B + "/api/games", headers=H(A)))["packages"]}

print("games from the store: Add keeps only the server part; members add games with nothing to run, admins the rest; Just for me goes to your own account; a lobby shows who is still downloading, they are Ready only after, the host starts without them; Free up space removes player files old installs left (store games only), and they play from the store; players get store links for their build (web, Windows) at this Llamble's version; old installs still play from here")
print("STORE PARTS OK")
