# Games: native builds for the desktop apps. A package lists a client build per platform (web,
# windows-x64, macos, linux-x64); the store hashes each build's files into the signed manifest.
# This server hands each platform only its own build (a token per platform), plus the store's
# signed manifest and key so the app can check every file itself before running anything.
# Packages from before (no client_builds) keep their web build and offer no native one.
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets it).
import hashlib, json, os, sys, requests
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300])
    return r.json() if r.text else None


def manifest(pid, client, version="1.0.0"):
    return {"id": pid, "name": "Native", "studio": "Test", "publisher": "Test", "version": version, "protocol": 1,
            "games": [{"id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2}, "kids_ok": True, "options": [], "server": "referee"}],
            "client": client, "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}


FILES = {
    "server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(),
    "client/web/index.html": b"<!doctype html><title>web</title>",
    "client/web/index.wasm": os.urandom(3000),
    "client/windows/Native.exe": os.urandom(5000),
    "client/windows/Native.pck": os.urandom(4000),
    "client/macos/Native.zip": os.urandom(2000),
    "client/linux/native": os.urandom(4500),
    "client/linux/native.pck": os.urandom(3500),
}
BUILDS = {"web": "client/web/index.html", "windows-x64": "client/windows/Native.exe", "macos": "client/macos/Native.zip", "linux-x64": "client/linux/native"}

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
W = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "wren", "password": "pass-word-123"}))["token"]

assert requests.get(B + "/api/games/store-key").status_code == 403, "games off: no key"
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text

# ---- a package with every build, and one from before native builds
P, OLD = "test.native", "test.old"
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(manifest(P, BUILDS), FILES)))
old_files = {k: v for k, v in FILES.items() if k.startswith(("server/", "client/web/"))}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(manifest(OLD, {"web": "client/web/index.html"}), old_files, builds=False)))
pk = {p["id"]: p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"]}
assert pk[P]["builds"] == ["web", "windows-x64", "macos", "linux-x64"] and pk[P]["web"] is True, pk[P]
assert pk[OLD]["builds"] == ["web"] and pk[OLD]["web"] is True
print("the games list says which builds each package has")

# ---- the store's key, for the app's own check
key = Ed25519PublicKey.from_public_bytes(bytes.fromhex(ok(requests.get(B + "/api/games/store-key"))["key"]))

# ---- the web build: the frame's address, only web files
w = ok(requests.post(f"{B}/api/games/play/{P}", headers=H(W)))
assert w["platform"] == "web" and w["url"] == w["base"] + "client/web/index.html"
assert requests.get(B + w["url"]).content == FILES["client/web/index.html"]
assert requests.get(B + w["base"] + "client/web/index.wasm").content == FILES["client/web/index.wasm"]
for other in ["client/windows/Native.exe", "client/linux/native", "client/macos/Native.zip", "server/linux/ref", "llamble-game.json"]:
    assert requests.get(B + w["base"] + other).status_code == 404, other
print("web: the frame gets the web build only")

# ---- each native platform: only its own files, plus the signed manifest
for plat, entry in BUILDS.items():
    if plat == "web":
        continue
    n = ok(requests.post(f"{B}/api/games/play/{P}?platform={plat}", headers=H(W)))
    assert n["platform"] == plat and n["entry"] == entry and n["version"] == "1.0.0" and n["url"] == n["base"] + entry
    mb = requests.get(B + n["base"] + "llamble-game.json").content
    sig = bytes.fromhex(requests.get(B + n["base"] + "llamble-game.sig").text)
    key.verify(sig, mb)  # raises if it isn't the store's signature
    m = json.loads(mb)
    b = m["client_builds"][plat]
    assert m["id"] == P and b["entry"] == entry
    mine = {f for f in FILES if f.startswith(b["dir"])}
    assert set(b["files"]) == mine
    for f in FILES:
        r = requests.get(B + n["base"] + f)
        if f in mine:
            assert r.status_code == 200 and hashlib.sha256(r.content).hexdigest() == b["files"][f]["sha256"] and int(r.headers["content-length"]) == len(FILES[f]), f
        else:
            assert r.status_code == 404, (plat, f)
    tok = n["base"].split("/")[3]
    assert requests.get(B + n["base"].replace(tok, tok[:-2] + "xx") + entry).status_code == 404
print("native: each platform gets its own build and the store's signed manifest, nothing else")

# ---- refused: unknown platform, a build the package lacks, a package from before, signed out
assert requests.post(f"{B}/api/games/play/{P}?platform=playstation", headers=H(W)).status_code == 400
r = requests.post(f"{B}/api/games/play/{OLD}?platform=windows-x64", headers=H(W))
assert r.status_code == 400 and "no build for this computer" in r.text
o = ok(requests.post(f"{B}/api/games/play/{OLD}", headers=H(W)))
assert requests.get(B + o["url"]).status_code == 200, "older packages keep their web build"
assert requests.post(f"{B}/api/games/play/{P}?platform=windows-x64").status_code == 401
web_only = {k: v for k, v in FILES.items() if k.startswith(("server/", "client/web/"))}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(manifest("test.webonly", {"web": "client/web/index.html"}), web_only)))
assert requests.post(f"{B}/api/games/play/test.webonly?platform=linux-x64", headers=H(W)).status_code == 400
print("refused: unknown platforms, builds a package doesn't have, native builds of older packages, signed-out people")
print("GAMES NATIVE OK")
