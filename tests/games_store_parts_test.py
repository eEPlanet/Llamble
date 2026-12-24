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
print("games from the store: Add keeps only the server part; players get store links for their build (web, Windows) at this Llamble's version; old installs still play from here")
print("STORE PARTS OK")
