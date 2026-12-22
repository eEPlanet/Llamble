# Apps (add-on kind "app", protocol llamble-app/1, Llamble-SDK docs/APP_PROTOCOL.md; store
# contract apps-store.md): a store-signed app package installed like a game, its server run with
# an empty environment and its own data folder, calls from the frame with who and where added by
# Llamble, uploads, services (people, places, notices, share cards, web lookups) and the
# permissions that gate them, kids only in apps for kids, app spaces and membership events,
# storage (keep times, the erase, purge, usage, export, delete my data), the phone gateway
# (password and code sign-in, per-device per-app tokens, Devices, signed_out, CORS, events),
# crash restarts, removing and restoring an app, paid apps and server seats, the phone QR code.
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188 and LLAMBLE_APP_PLACES_TICK_MS=500 (run_all.sh).
import base64, hashlib, io, json, os, re, sys, threading, time, zipfile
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


def app_manifest(pid, **extra):
    m = {
        "id": pid, "kind": "app", "name": "Notes " + pid.split(".")[-1], "version": "1.0.0", "protocol": "llamble-app/1",
        "studio": "Test", "publisher": "Test", "category": "family", "rating": "e", "icon": "icon.png",
        "surfaces": ["library", "space", "shortcut"], "shortcuts": [{"id": "snap", "name": "Snap", "screen": "snap"}],
        "permissions": ["uploads", "notifications", "share_cards", "kids"],
        "storage": [{"kind": "notes", "name": "Notes", "personal": False, "keep": "forever"},
                    {"kind": "photos", "name": "Photos", "personal": False, "keep": "1y", "media": True}],
        "client": {"web": "client/web/index.html"},
        "server": {"builds": {"linux-x64": "server/linux/notes"}, "needs": {"ram_mb": 64, "disk_mb": 10}},
    }
    m.update(extra)
    files = {"server/linux/notes": open(os.path.join(DIR, "fake_app.py"), "rb").read(), "icon.png": PNG,
             "client/web/index.html": b"<!doctype html><title>notes</title><script type=module src=assets/a.js></script>",
             "client/web/assets/a.js": b"console.log(1)", "client/web/assets/a.css": b"body{}", "secret.txt": b"not for the frame"}
    return m, files


def app_package(m, files):
    """An app package the way the store signs them (apps-store.md: llamble-app.json + .sig, files/)."""
    m = dict(m)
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
        self.ws.recv()
        threading.Thread(target=self.loop, daemon=True).start()

    def loop(self):
        while True:
            try:
                m = json.loads(self.ws.recv())
            except Exception:
                return
            self.ev.append(m)

    def wait(self, pred, what, timeout=10):
        end = time.time() + timeout
        while time.time() < end:
            for e in list(self.ev):
                if pred(e):
                    return e
            time.sleep(0.05)
        raise AssertionError("never got: " + what + " " + json.dumps(self.ev[-4:])[:600])


# ---- a Llamble linked to the store; Mom (Master Admin), Dad, Grandma, Uncle; Sam is Mom's kid
s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 20}))["code"]
reg = lambda n, d: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "display_name": d, "password": "pass-word-123"}))["token"]
DAD, GMA = reg("dad", "Dad"), reg("grandma", "Grandma")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
MOM_ID, DAD_ID, GMA_ID = me(MOM), me(DAD), me(GMA)
ok(requests.post(B + "/api/kids", headers=H(MOM), json={"username": "sam", "display_name": "Sam", "password": "kid-pass-123"}))
SAM = ok(requests.post(B + "/api/auth/login", json={"username": "sam", "password": "kid-pass-123"}))["token"]
SAM_ID = me(SAM)
ok(requests.post(f"{B}/api/kids/{SAM_ID}/guilds", headers=H(MOM), json={"guild_id": gid}))
store = fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text

# ---- installing: refused without storage, as an add-on, or unsigned; then the app
APP = "test.notes"
m, fs = app_manifest(APP)
bad = dict(m); bad.pop("storage")
r = requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(bad, fs))
assert r.status_code == 400 and "storage" in r.text, r.text
r = requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(dict(m, type="addon", **{"for": "x"}), fs))
assert r.status_code == 400 and "Add-ons" in r.text, r.text
forged = app_package(m, fs).replace(b'"Notes notes"', b'"Notes nOtes"')
assert requests.post(B + "/api/games/packages", headers=H(MOM), data=forged).status_code == 400, "the signature covers the manifest"
assert requests.post(B + "/api/games/packages", headers=H(DAD), data=app_package(m, fs)).status_code == 403, "only managers add apps"
got = ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(m, fs)))
assert got["kind"] == "app" and got["running"] is True, got
# not a game
assert all(p["id"] != APP for p in ok(requests.get(B + "/api/games", headers=H(MOM)))["packages"])
lib = ok(requests.get(B + "/api/apps", headers=H(DAD)))
a = next(x for x in lib["apps"] if x["id"] == APP)
assert a["can_use"] and a["kids"] and a["status"]["state"] == "running" and a["phone"]["link"].startswith("notes://connect?llamble="), a
assert not lib["manager"] and ok(requests.get(B + "/api/apps", headers=H(MOM)))["manager"]

# a second app, without kids, web lookups or share cards
APP2 = "test.other"
m2, fs2 = app_manifest(APP2, permissions=["web_lookups"], surfaces=["library"], shortcuts=[])
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(m2, fs2)))
assert {x["id"] for x in ok(requests.get(B + "/api/apps", headers=H(SAM)))["apps"]} == {APP}, "kids only see apps for kids"


def call(t, method, params=None, place=None, door="home", app=APP):
    return ok(requests.post(f"{B}/api/apps/{app}/call", headers=H(t), json={"method": method, "params": params or {}, "place": place, "door": door}))


r = call(SAM, "echo", app=APP2)
assert r == {"ok": False, "error": {"code": "kid_blocked", "message": "This app isn't available for kids."}}, r

# ---- the app's server: empty environment, one argument, its package folder, its own data
env = call(MOM, "env")["result"]
# (Python sets LC_CTYPE for itself: PEP 538)
assert env["env"].get("TMPDIR", "").endswith("/sandbox-tmp/app/test.notes"), env
assert {k: v for k, v in env["env"].items() if k not in ("LC_CTYPE", "TMPDIR")} == {} and env["argv"] == ["--llamble-app"] and env["cwd"].endswith("/apps/test.notes/1.0.0/files"), env
assert env["data"].endswith("/app-data/test.notes"), env
hello = json.load(open(os.path.join(env["data"], "hello.json")))
assert hello["protocol"] == "llamble-app/1" and hello["app"] == APP and hello["version"] == "1.0.0" and hello["settings"] == {"encryption": "none"}, hello
assert hello["storage_keep"] == {"notes": "forever", "photos": "1y"} and hello["llamble"]["id"], hello

# ---- calls: Llamble says who is asking (never the params) and through which door
r = call(DAD, "echo", {"from": "mom", "x": 1})["result"]
assert r["from"]["id"] == DAD_ID and r["from"]["name"] == "Dad" and r["from"]["kid"] is False and r["params"] == {"from": "mom", "x": 1} and r["door"] == "home" and r["place"] is None, r
r = call(SAM, "echo", door="shortcut")["result"]
assert r["from"]["kid"] is True and r["from"]["guardians"] == [MOM_ID] and r["door"] == "shortcut", r
assert call(MOM, "echo")["result"]["from"]["kids"] == [SAM_ID]
r = call(SAM, "fail")
assert r == {"ok": False, "error": {"code": "kid_blocked", "message": "Kids can't do that."}}, r
assert call(MOM, "nope")["error"]["code"] == "bad_request"
assert requests.post(f"{B}/api/apps/test.missing/call", headers=H(MOM), json={"method": "echo"}).json()["error"]["code"] == "not_found"

# ---- uploads: pictures only, attached when a call names them, only the uploader's
up = lambda t, data, mime, app=APP: ok(requests.post(f"{B}/api/apps/{app}/upload?name=x.png&mime={mime}", headers=H(t), data=data))
assert up(MOM, b"hello", "text/plain")["error"]["message"] == "Only pictures can be uploaded."
assert up(MOM, b"not really", "image/png")["error"]["message"] == "That isn't a picture."
assert up(MOM, PNG, "image/png", APP2)["error"]["message"] == "This app can't take uploads."
u = up(MOM, PNG, "image/png")
assert u["ok"] and u["upload"]["upload"].startswith("u_") and u["upload"]["size"] == len(PNG), u
uid = u["upload"]["upload"]
assert call(DAD, "echo", {"photo": uid})["result"]["uploads"] is None, "someone else's upload isn't attached"
r = call(MOM, "echo", {"deep": [{"photo": uid}]})["result"]
assert r["uploads"][0]["id"] == uid and r["uploads"][0]["mime"] == "image/png" and os.path.exists(r["uploads"][0]["path"]), r
assert call(MOM, "echo", {"photo": uid})["result"]["uploads"] is None, "used once, it's gone"
uid = up(MOM, PNG, "image/png")["upload"]["upload"]
assert call(MOM, "keep_upload", {"photo": uid})["result"] == {"size": len(PNG), "mime": "image/png", "name": "x.png"}
assert call(MOM, "echo", {"photo": uid})["result"]["uploads"] is None, "a claimed upload is gone"

# ---- the app's server reaches its own data folder, never Llamble's database or environment
# (when this system can lock files in: Linux with Landlock)
locked = a["status"].get("files_locked")
f = call(MOM, "files")["result"]
assert f["own_data"] and (f["db"] or f["environ"]) != bool(locked), (f, locked)
if os.environ.get("LLAMBLE_EXPECT_LOCKS") == "1":
    assert locked and a["status"]["network_blocked"], a["status"]
print("app files locked here:", locked)

# ---- places: DMs, parties and the app's spaces
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(MOM), json={"recipient_id": GMA_ID}))["id"]
party = ok(requests.post(B + "/api/parties", headers=H(MOM), json={"name": "Holiday crew", "user_ids": [DAD_ID]}))["id"]
space = ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "Mom's side", "kind": "app", "app_id": APP}))
assert space["kind"] == "app" and space["app_id"] == APP, space
sp = space["id"]
r = requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "x", "kind": "app", "app_id": APP2})
assert r.status_code == 400 and "no space" in r.text
assert requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(DAD), json={"name": "x", "kind": "app", "app_id": APP}).status_code == 403
places = ok(requests.get(f"{B}/api/apps/{APP}/places", headers=H(MOM)))["places"]
kinds = {p["id"]: p for p in places}
assert kinds[sp] == {"id": sp, "kind": "space", "name": "Mom's side", "server": {"id": gid, "name": "Family"}}, kinds[sp]
assert kinds[dm] == {"id": dm, "kind": "dm", "name": "Mom, Grandma"} and kinds[party]["kind"] == "party" and kinds[party]["name"] == "Holiday crew", places
assert [p["kind"] for p in places][0] == "space"
r = call(DAD, "echo", place=dm)
assert r["error"]["code"] == "forbidden", "Dad isn't in Mom and Grandma's DM"
r = call(GMA, "echo", place=sp, door="space")["result"]
assert r["place"]["id"] == sp and r["door"] == "space"
ctx = ok(requests.post(f"{B}/api/apps/{APP}/context", headers=H(GMA), json={"door": "space", "place": sp}))
assert ctx["op"] == "context" and ctx["door"]["kind"] == "space" and ctx["door"]["place"]["id"] == sp and ctx["me"]["id"] == GMA_ID and "kids" in ctx["permissions"], ctx
ctx = ok(requests.post(f"{B}/api/apps/{APP}/context", headers=H(MOM), json={"door": "shortcut", "screen": "snap"}))
assert ctx["door"] == {"kind": "shortcut", "screen": "snap"}

# ---- services
svc = lambda t, service, params, app=APP: call(t, "svc", {"service": service, "params": params}, app=app)["result"]
r = svc(MOM, "people.get", {"ids": [DAD_ID, SAM_ID, "nobody"]})
assert r["ok"] and [p["name"] for p in r["result"]["people"]] == ["Dad", "Sam"], r
r = svc(MOM, "places.get", {"ids": [sp, dm, "nope"]})["result"]["places"]
assert sorted(r[0]["members"]) == sorted([MOM_ID, DAD_ID, GMA_ID, SAM_ID]) and sorted(r[1]["members"]) == sorted([MOM_ID, GMA_ID]), r
r = svc(MOM, "places.for", {"person": DAD_ID})["result"]["places"]
assert {p["id"] for p in r} == {sp, party}, r
r = svc(MOM, "web.lookup", {"url": "https://example.com"})
assert r["ok"] is False and r["error"]["code"] == "forbidden" and "web_lookups" in r["error"]["message"], r
r = svc(MOM, "share.card", {"place": dm}, app=APP2)
assert r["error"]["code"] == "forbidden", r
ok(requests.put(B + "/api/apps/admin", headers=H(MOM), json={"app": APP2, "web_lookups": False}))
r = svc(MOM, "web.lookup", {"url": "https://example.com"}, app=APP2)
assert r["error"]["code"] == "forbidden" and "turned off" in r["error"]["message"], r
r = svc(MOM, "web.lookup", {"url": "file:///etc/passwd"}, app=APP2)
assert r["ok"] is False
r = svc(MOM, "notify.send", {"to": [GMA_ID, SAM_ID], "title": "Grandma asked", "body": "Would Sam like this?", "open": {"screen": "asks", "params": {"id": "a1"}}})
assert r["ok"] and r["result"]["sent"] == 2, r
n = until(lambda: [x for x in ok(requests.get(B + "/api/notifications", headers=H(GMA))) if x["kind"] == "app"], "the notice")
assert n[0]["data"]["title"] == "Grandma asked" and n[0]["data"]["open"] == {"screen": "asks", "params": {"id": "a1"}} and n[0]["data"]["app"] == APP, n
r = svc(MOM, "share.card", {"place": dm, "title": "Sam's list", "body": "Shared with you", "open": {"screen": "person", "params": {"id": "r1"}}})
assert r["ok"], r
msgs = ok(requests.get(f"{B}/api/channels/{dm}/messages", headers=H(GMA)))
card = next(x for x in msgs if x["embeds"] and x["embeds"][0]["type"] == "app_card")["embeds"][0]
assert card["app"] == APP and card["title"] == "Sam's list" and card["open"]["screen"] == "person" and card["place"] == dm, card
assert svc(MOM, "share.card", {"place": "nope"})["error"]["code"] == "not_found"
assert svc(MOM, "teleport", {})["error"]["code"] == "bad_request"

# ---- pushes reach open screens (frame: APP_EVENT) of the people in a place who can use the app
eg, ed = Ear(GMA), Ear(DAD)
call(MOM, "push", {"to": {"place": dm}, "event": "item.updated", "data": {"id": 7}})
e = eg.wait(lambda e: e["t"] == "APP_EVENT" and e["d"]["msg"].get("event") == "item.updated", "a push in the DM")
assert e["d"] == {"app": APP, "msg": {"op": "event", "event": "item.updated", "data": {"id": 7}}}, e
time.sleep(0.4)
assert not [e for e in ed.ev if e["t"] == "APP_EVENT"], "Dad isn't in that DM"
call(MOM, "push", {"to": {"people": [DAD_ID]}, "event": "hi"})
ed.wait(lambda e: e["t"] == "APP_EVENT" and e["d"]["msg"].get("event") == "hi", "a push to Dad")

# ---- membership events: joining, leaving (with the time), closing
UNC = reg("uncle", "Uncle Joe")
UNC_ID = me(UNC)
ev = lambda: call(MOM, "events")["result"]["events"]
j = until(lambda: [e for e in ev() if e["op"] == "place_changed" and UNC_ID in e["joined"]], "Uncle joined the space")
assert j[0]["place"]["id"] == sp and re.match(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$", j[0]["at"]), j
ok(requests.delete(f"{B}/api/guilds/{gid}/members/{UNC_ID}", headers=H(MOM)))
until(lambda: [e for e in ev() if e["op"] == "place_changed" and UNC_ID in e["left"]], "Uncle left the space")
ok(requests.delete(f"{B}/api/parties/{party}/members/{DAD_ID}", headers=H(MOM)))
until(lambda: [e for e in ev() if e["op"] == "place_changed" and e["place"]["id"] == party and DAD_ID in e["left"]], "Dad left the party")
sp2 = ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "Swap", "kind": "app", "app_id": APP}))["id"]
ok(requests.get(f"{B}/api/apps/{APP}/places", headers=H(MOM)))
ok(requests.delete(f"{B}/api/channels/{sp2}", headers=H(MOM)))
c = until(lambda: [e for e in ev() if e["op"] == "place_closed" and e["place"]["id"] == sp2], "the removed space closed")
assert c[0]["place"] == {"id": sp2, "kind": "space", "name": "Swap"}, c
# someone leaving the Llamble: their personal data is kept until delete_after
LEO = reg("leo", "Leo")
LEO_ID = me(LEO)
call(LEO, "echo")
ok(requests.delete(f"{B}/api/admin/users/{LEO_ID}", headers=H(MOM)))
pr = until(lambda: [e for e in ev() if e["op"] == "person_removed" and e["person"] == LEO_ID], "person_removed")
assert pr[0]["delete_after"].endswith("Z"), pr

# ---- the screens' files: a signed address, only the web build, CORS for the sandboxed frame
o = ok(requests.post(f"{B}/api/apps/{APP}/open", headers=H(DAD), json={"door": "home"}))
assert o["url"].endswith("/client/web/index.html") and o["url"].startswith("/apps/files/"), o
r = requests.get(B + o["url"])
assert r.status_code == 200 and r.headers["access-control-allow-origin"] == "*" and r.headers["content-type"].startswith("text/html"), r.headers
r = requests.get(B + o["base"] + "client/web/assets/a.css")
assert r.headers["content-type"].startswith("text/css") and r.headers["x-content-type-options"] == "nosniff"
assert requests.get(B + o["base"] + "secret.txt").status_code == 404
assert requests.get(B + o["base"] + "server/linux/notes").status_code == 404, "never the server build"
assert requests.get(B + o["base"].replace("/apps/files/", "/apps/files/x") + "client/web/index.html").status_code == 404
assert requests.post(f"{B}/api/apps/{APP2}/open", headers=H(SAM), json={}).status_code == 403
assert requests.get(f"{B}/api/apps/{APP}/icon", headers=H(DAD)).content == PNG
# the phone link as a QR code that reads back
svg = requests.get(f"{B}/api/apps/{APP}/phone-qr.svg", headers=H(DAD)).text
try:
    import cv2, numpy as np
    n = int(re.search(r'viewBox="0 0 (\d+) ', svg).group(1))
    img = np.full((n * 8, n * 8), 255, np.uint8)
    for x, y in re.findall(r"M(\d+),(\d+)h1v1h-1z", svg):
        img[int(y) * 8:int(y) * 8 + 8, int(x) * 8:int(x) * 8 + 8] = 0
    text, _, _ = cv2.QRCodeDetector().detectAndDecode(img)
    assert text == a["phone"]["link"], (text, a["phone"]["link"])
except ImportError:
    print("(no OpenCV: QR code not read back)")

# ---- storage: usage, keep times, the erase, purge, export, delete my data
u = ok(requests.get(f"{B}/api/apps/{APP}/storage", headers=H(MOM)))
assert u["usage"]["kinds"]["photos"] == {"bytes": 10, "items": 1} and [k["keep"] for k in u["kinds"]] == ["forever", "1y"], u
assert requests.get(f"{B}/api/apps/{APP}/storage", headers=H(DAD)).status_code == 403
assert requests.put(f"{B}/api/apps/{APP}/storage/keep", headers=H(MOM), json={"photos": "a while"}).status_code == 400
assert requests.put(f"{B}/api/apps/{APP}/storage/keep", headers=H(MOM), json={"letters": "1y"}).status_code == 400
u = ok(requests.put(f"{B}/api/apps/{APP}/storage/keep", headers=H(MOM), json={"photos": "30d", "_kept": "2y"}))
assert [k["keep"] for k in u["kinds"]] == ["forever", "30d"] and u["kept"] == "2y", u
t0 = time.time()
seen = len(call(MOM, "events")["result"]["storage"])
ok(requests.post(f"{B}/api/apps/{APP}/storage/erase-now", headers=H(MOM)))
st = call(MOM, "events")["result"]["storage"][seen:]
er = [x for x in st if x["op"] == "storage.erase"]
photos = next(x for x in er if x["kind"] == "photos" and x["kept"] is False)
import calendar
before = calendar.timegm(time.strptime(photos["before"][:19], "%Y-%m-%dT%H:%M:%S"))
assert abs((t0 - before) - 30 * 86400) < 120, photos
assert not [x for x in er if x["kind"] == "notes" and x["kept"] is False], "forever kinds aren't erased"
assert {x["kind"] for x in er if x["kept"] is True} == {"notes", "photos"}, "Kept items only with a Kept time"
ok(requests.put(f"{B}/api/apps/{APP}/storage/keep", headers=H(MOM), json={"photos": None, "_kept": None}))
r = ok(requests.post(f"{B}/api/apps/{APP}/storage/purge", headers=H(MOM), json={"person": DAD_ID}))
assert r["ok"] and r["result"] == {"purged": 1}
assert requests.post(f"{B}/api/apps/{APP}/storage/purge", headers=H(MOM), json={}).status_code == 400
p = call(MOM, "events")["result"]["storage"][-1]
assert p["op"] == "storage.purge" and p["person"] == DAD_ID and "kept" not in p, p
my = ok(requests.get(B + "/api/apps/my-data", headers=H(DAD)))
assert next(x for x in my["apps"] if x["id"] == APP)["used"] is True
assert requests.get(B + f"/api/apps/my-data?for={SAM_ID}", headers=H(DAD)).status_code == 403, "only Sam's guardians"
ok(requests.get(B + f"/api/apps/my-data?for={SAM_ID}", headers=H(MOM)))
x = ok(requests.post(f"{B}/api/apps/{APP}/my-data/export", headers=H(DAD)))
r = requests.get(B + x["url"], headers=H(DAD))
assert r.json() == {"person": DAD_ID, "notes": ["hi"]} and x["name"] == DAD_ID + ".json", r.text
assert requests.get(B + x["url"], headers=H(GMA)).status_code == 404, "only who asked"
ok(requests.post(f"{B}/api/apps/{APP}/my-data/delete?for={SAM_ID}", headers=H(MOM)))
p = call(MOM, "events")["result"]["storage"][-1]
assert p == {"op": "storage.purge", "id": p["id"], "person": SAM_ID, "kept": True}, p
assert requests.post(f"{B}/api/apps/{APP}/my-data/delete?for={SAM_ID}", headers=H(DAD)).status_code == 403

# ---- the phone gateway
GW = f"{B}/apps/{APP}/gw"
r = requests.options(GW + "/hello", headers={"Origin": "https://appassets.androidplatform.net", "Access-Control-Request-Method": "POST", "Access-Control-Request-Headers": "authorization,content-type"})
assert r.status_code < 300 and r.headers["access-control-allow-origin"] == "*" and "authorization" in r.headers["access-control-allow-headers"].lower(), r.headers
r = requests.post(GW + "/signin/password", json={"username": "dad", "password": "wrong", "device": "Pixel"})
assert r.status_code == 200 and r.json() == {"ok": False, "error": {"code": "refused", "message": "Wrong username or password."}} and r.headers["access-control-allow-origin"] == "*"
r = requests.post(GW + "/signin/password", json={"username": "sam", "password": "kid-pass-123", "device": "Tablet"})
assert r.json()["error"]["message"] == "Kids sign in with a code that a grown-up approves.", r.text
r = ok(requests.post(GW + "/signin/password", json={"username": "dad", "password": "pass-word-123", "device": "Pixel 11"}))
DT = r["token"]
assert r["ok"] and r["me"]["id"] == DAD_ID
h = ok(requests.post(GW + "/hello", headers=H(DT), json={}))
assert h["ok"] and h["op"] == "context" and h["door"] == {"kind": "standalone"} and h["me"]["id"] == DAD_ID and h["llamble"]["name"] and h["permissions"], h
r = ok(requests.post(GW + "/call", headers=H(DT), json={"method": "echo", "params": {"a": 1}, "place": sp}))
assert r["ok"] and r["result"]["door"] == "standalone" and r["result"]["from"]["id"] == DAD_ID and r["result"]["place"]["id"] == sp, r
assert ok(requests.post(GW + "/call", headers=H(DT), json={"method": "echo", "place": dm}))["error"]["code"] == "forbidden"
u = ok(requests.post(GW + "/upload?name=p.png&mime=image/png", headers=H(DT), data=PNG))
assert u["ok"] and u["upload"]["upload"].startswith("u_")
# a device token works only on its app's gateway: never Llamble's own API, never another app
assert requests.get(B + "/api/users/@me", headers=H(DT)).status_code == 401
assert requests.post(f"{B}/apps/{APP2}/gw/hello", headers=H(DT), json={}).status_code == 401
assert requests.post(GW + "/hello", headers=H("lla_nope"), json={}).json()["error"]["code"] == "signed_out"
# events (server-sent): pushes and place lists
lines = []
def listen():
    with requests.get(GW + "/events?token=" + DT, stream=True, timeout=30) as r:
        lines.append(r.headers.get("access-control-allow-origin"))
        for l in r.iter_lines(decode_unicode=True):
            if l and l.startswith("data:"):
                lines.append(json.loads(l[5:]))
            elif l and l.startswith("retry:"):
                lines.append(("retry", int(l[6:])))
threading.Thread(target=listen, daemon=True).start()
time.sleep(0.6)
call(MOM, "push", {"to": {"people": [DAD_ID]}, "event": "phone.hi", "data": 3})
until(lambda: [x for x in lines if isinstance(x, dict) and x.get("event") == "phone.hi"], "a push on the phone")
assert lines[0] == "*"
assert {"op": "event", "event": "phone.hi", "data": 3} in lines
# the stream starts with when to try again if it drops: a random 1-5 s (not every phone at once)
assert isinstance(lines[1], tuple) and 1000 <= lines[1][1] < 5000, lines[:3]
# code sign-in: Sam's tablet, approved by Mom for Sam
c = ok(requests.post(GW + "/signin/code/start", json={"device": "Sam's tablet"}))
assert len(c["code"]) == 6 and c["expires_in"] == 600 and c["poll"], c
assert ok(requests.post(GW + "/signin/code/poll", json={"poll": c["poll"]}))["status"] == "waiting"
assert requests.post(B + "/api/apps/devices/approve", headers=H(DAD), json={"code": c["code"], "for": GMA_ID}).status_code == 403, "only for yourself or your kids"
assert requests.post(B + "/api/apps/devices/approve", headers=H(SAM), json={"code": c["code"]}).status_code == 403, "kids don't approve"
a = ok(requests.post(B + "/api/apps/devices/approve", headers=H(MOM), json={"code": c["code"].lower()[:3] + "-" + c["code"][3:], "for": SAM_ID}))
assert a["for"]["id"] == SAM_ID and a["device"] == "Sam's tablet" and a["app"] == APP, a
assert requests.post(B + "/api/apps/devices/approve", headers=H(MOM), json={"code": c["code"]}).status_code == 400, "approved once"
r = ok(requests.post(GW + "/signin/code/poll", json={"poll": c["poll"]}))
assert r["status"] == "approved" and r["me"]["id"] == SAM_ID and r["me"]["kid"] is True, r
ST = r["token"]
assert ok(requests.post(GW + "/signin/code/poll", json={"poll": c["poll"]}))["status"] == "expired", "single use"
assert ok(requests.post(GW + "/hello", headers=H(ST), json={}))["me"]["id"] == SAM_ID
# a kid's code for an app that isn't for kids
c2 = ok(requests.post(f"{B}/apps/{APP2}/gw/signin/code/start", json={"device": "x"}))
r = requests.post(B + "/api/apps/devices/approve", headers=H(MOM), json={"code": c2["code"], "for": SAM_ID})
assert r.status_code == 403 and "kids" in r.text, r.text
# Devices: yours, and your kids' for guardians
d = ok(requests.get(B + "/api/apps/devices", headers=H(MOM)))["devices"]
sams = [x for x in d if x["user"]["id"] == SAM_ID]
assert len(sams) == 1 and sams[0]["device"] == "Sam's tablet" and sams[0]["app_name"] == "Notes notes" and sams[0]["mine"] is False, d
assert [x["device"] for x in ok(requests.get(B + "/api/apps/devices", headers=H(DAD)))["devices"]] == ["Pixel 11"]
assert requests.delete(B + "/api/apps/devices/" + sams[0]["id"], headers=H(DAD)).status_code == 404
ok(requests.delete(B + "/api/apps/devices/" + sams[0]["id"], headers=H(MOM)))
r = requests.post(GW + "/hello", headers=H(ST), json={})
assert r.status_code == 401 and r.json()["error"]["code"] == "signed_out"
ok(requests.post(GW + "/signout", headers=H(DT), json={}))
assert requests.post(GW + "/call", headers=H(DT), json={"method": "echo"}).status_code == 401
# wrong codes are limited
for i in range(10):
    assert requests.post(B + "/api/apps/devices/approve", headers=H(GMA), json={"code": "ZZZZZ" + str(i)}).status_code == 400
assert requests.post(B + "/api/apps/devices/approve", headers=H(GMA), json={"code": "ZZZZZZ"}).status_code == 429
# wrong passwords are limited (the same guard as Llamble's own sign-in)
codes = [requests.post(GW + "/signin/password", json={"username": "grandma", "password": "nope"}).status_code for _ in range(9)]
assert codes[-1] == 429, codes

# ---- a crash: the app's server starts again by itself
r = requests.post(f"{B}/api/apps/{APP}/call", headers=H(MOM), json={"method": "crash"}).json()
assert r["ok"] is False
until(lambda: call(MOM, "echo").get("ok"), "the app came back", 15)
assert "stopped on its own" in "\n".join(ok(requests.get(f"{B}/api/apps/{APP}/log", headers=H(MOM)))["lines"])

# ---- paid apps: a personal copy to use it privately; each space in a server uses a server seat
PAID = "test.paid"
mp, fp = app_manifest(PAID, license="paid")
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(mp, fp)))
assert call(DAD, "echo", app=PAID)["error"]["code"] == "forbidden"
r = requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "Paid", "kind": "app", "app_id": PAID})
assert r.status_code == 403 and "server seats" in r.text, r.text

# ---- a paid app that counts people ("counts": "people"): each person using it holds one of the
# seats lent here (first come; their own copy needs none); its spaces use no seats
PPL = "test.people"
mq, fq = app_manifest(PPL, license="paid", counts="people")
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(mq, fq)))
r = call(DAD, "echo", app=PPL)
assert r["error"]["code"] == "no_seats" and "people pack" in r["error"]["message"], r
ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "Lists", "kind": "app", "app_id": PPL}))
assert call(DAD, "echo", app=PPL)["error"]["code"] == "no_seats", "being in its space isn't a seat"
fake_store.products["people"] = {"title": "People", "package": PPL, "version": "1.0.0", "free": False, "min_seats": 1, "seats": 1, "bytes": b""}
fake_store.own("mom@example.com", "people", "PL1", seats=2, kind="seats")
fake_store.next_account["email"] = "mom@example.com"
assert "Linked" in requests.get(ok(requests.post(B + "/api/games/account/link", headers=H(MOM), json={"server": B}))["url"]).text
ok(requests.post(B + "/api/games/licenses/PL1", headers=H(MOM), json={"action": "offer", "seats": 2}))
ok(requests.post(B + "/api/games/licenses/PL1", headers=H(MOM), json={"action": "accept"}))
can = lambda t: next(x for x in ok(requests.get(B + "/api/apps", headers=H(t)))["apps"] if x["id"] == PPL)
assert can(SAM)["can_use"] and can(DAD)["can_use"], "seats are free: looking at the library takes none"
assert call(DAD, "echo", app=PPL)["ok"] and call(GMA, "echo", app=PPL)["ok"], "two seats, two people"
r = call(SAM, "echo", app=PPL)
assert r["error"]["code"] == "no_seats", ("the third person waits", r)
assert not can(SAM)["can_use"] and "in use" in can(SAM)["why"], can(SAM)
assert call(DAD, "echo", app=PPL)["ok"] and call(GMA, "echo", app=PPL)["ok"], "who has a seat keeps it"
# the admin sets how long an unused seat stays held (a "day" is 1.5 s in this test)
adm = lambda: next(x for x in ok(requests.get(B + "/api/apps/admin", headers=H(MOM)))["apps"] if x["id"] == PPL)
assert adm()["settings"]["seat_keep_days"] == 30 and adm()["people_seats"] == {"held": 2, "lent": 2}, adm()
assert next(x for x in ok(requests.get(B + "/api/apps/admin", headers=H(MOM)))["apps"] if x["id"] == APP)["people_seats"] is None
assert requests.put(B + "/api/apps/admin", headers=H(MOM), json={"app": PPL, "seat_keep_days": 0}).status_code == 400
assert requests.put(B + "/api/apps/admin", headers=H(DAD), json={"app": PPL, "seat_keep_days": 1}).status_code == 403
ok(requests.put(B + "/api/apps/admin", headers=H(MOM), json={"app": PPL, "seat_keep_days": 1}))
time.sleep(0.9)
call(DAD, "echo", app=PPL)
time.sleep(0.9)
assert call(SAM, "echo", app=PPL)["ok"], "grandma's seat went unused for a day: Sam gets it"
assert call(DAD, "echo", app=PPL)["ok"] and call(GMA, "echo", app=PPL)["error"]["code"] == "no_seats"
assert adm()["people_seats"]["held"] == 2

# ---- removing an app: shut down, its spaces go, its data kept 30 days (Restore)
data = env["data"]
assert requests.delete(f"{B}/api/apps/{APP}", headers=H(DAD)).status_code == 403
rm = ok(requests.delete(f"{B}/api/apps/{APP}", headers=H(MOM)))
assert rm["delete_after"] > time.time() * 1000 + 29 * 86400 * 1000
assert open(os.path.join(data, "shutdown.txt")).read().startswith("bye"), "shutdown before it stopped"
assert all(x["id"] != APP for x in ok(requests.get(B + "/api/apps", headers=H(DAD)))["apps"])
assert ok(requests.get(B + "/api/apps", headers=H(MOM)))["removed"][0]["id"] == APP
assert requests.post(f"{B}/api/apps/{APP}/call", headers=H(MOM), json={"method": "echo"}).json()["error"]["code"] == "not_found"
assert requests.post(GW + "/hello", headers=H(DT), json={}).status_code == 404
assert os.path.exists(os.path.join(data, "hello.json")), "the data is kept"
ok(requests.post(f"{B}/api/apps/{APP}/restore", headers=H(MOM)))
assert call(MOM, "echo")["ok"]
ok(requests.delete(f"{B}/api/apps/{APP2}", headers=H(MOM)))
ok(requests.post(f"{B}/api/apps/{APP2}/forget", headers=H(MOM)))
assert not os.path.exists(data.replace("test.notes", "test.other"))
assert all(x["id"] != APP2 for x in ok(requests.get(B + "/api/apps", headers=H(MOM)))["removed"])

# ---- bookmarks on the rail
b = ok(requests.put(B + "/api/apps/bookmarks", headers=H(GMA), json={"bookmarks": [{"kind": "app", "app": APP}, {"kind": "shortcut", "app": APP, "target": "snap"}, {"kind": "shortcut", "app": APP, "target": "nope"}]}))["bookmarks"]
assert [x["kind"] for x in b] == ["app", "shortcut"] and b[1]["shortcut"]["screen"] == "snap", b
print("apps ok")
