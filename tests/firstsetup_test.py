# The first-time setup of a new instance (server: firstsetup.rs) and the rule under it: games AND
# apps need the instance linked to a Llamble account. Where the setup stopped, who sees it, what's
# left for later, linking with and without games, adding an app while games are off, and unlinking
# (apps go too, with what people keep in them). Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188 and
# LLAMBLE_SKIP_TUTORIAL=0 (run_all.sh). Args: base_url
import hashlib, io, json, os, sys, zipfile
import requests
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
DIR = os.path.dirname(os.path.abspath(__file__))


def ok(r):
    assert r.status_code < 300, (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.json() if r.text else None


def no(r, *codes):
    assert r.status_code in codes, (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.text


get = lambda t, p: requests.get(B + p, headers=H(t))
post = lambda t, p, j=None: requests.post(B + p, headers=H(t), json=j)
put = lambda t, p, j: requests.put(B + p, headers=H(t), json=j)


def ready(t):
    ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t); d = json.loads(ws.recv())["d"]; ws.close(); return d


def app_package(pid):
    files = {"server/linux/notes": open(os.path.join(DIR, "fake_app.py"), "rb").read(), "client/web/index.html": b"<!doctype html><title>notes</title>", "icon.png": b"\x89PNG"}
    m = {"id": pid, "kind": "app", "name": "Notes", "version": "1.0.0", "protocol": "llamble-app/1", "studio": "Test", "publisher": "Test", "category": "family", "rating": "e", "icon": "icon.png",
         "surfaces": ["library", "space"], "permissions": ["kids"], "storage": [{"kind": "notes", "name": "Notes", "personal": False, "keep": "forever"}],
         "client": {"web": "client/web/index.html"}, "server": {"builds": {"linux-x64": "server/linux/notes"}, "needs": {"ram_mb": 64, "disk_mb": 10}}}
    m["files"] = {n: {"sha256": hashlib.sha256(d).hexdigest(), "size": len(d)} for n, d in files.items()}
    m["client_builds"] = fake_store.client_builds(m["client"], m["files"])
    m.update({"encrypted": False, "format": "llapp/1", "signed_by": "store"})
    mb = json.dumps(m).encode(); buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("llamble-app.json", mb); z.writestr("llamble-app.sig", fake_store.KEY.sign(mb).hex())
        for n, d in files.items(): z.writestr("files/" + n, d)
    return buf.getvalue()


s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
code = ok(post(MOM, f"/api/guilds/{gid}/invites", {"max_uses": 5}))["code"]
DAD = ok(requests.post(B + "/api/auth/register", json={"invite": code, "username": "dad", "password": "pass-word-123"}))["token"]
setup = lambda **k: ok(put(MOM, "/api/admin/setup", k)) if k else ok(get(MOM, "/api/admin/setup"))

# ---- a new instance: the walkthrough waits for its owner, and the welcome tour waits for that
r = ready(MOM)
assert r["setup"]["step"] == "choice" and r["setup"]["tour"] is True and r["tutorial_new"] is False and r["setup"]["todo"] == [], r["setup"]
d = ready(DAD); assert d["setup"] is None and d["tutorial_new"] is True, "only the Master Admin sees it"
no(get(DAD, "/api/admin/setup"), 403); no(put(DAD, "/api/admin/setup", {"step": "done"}), 403)
for bad in ({"step": "7"}, {"who": "aliens"}, {"left_at": "router"}, {"away": "moon"}, {"linked": True}):
    no(put(MOM, "/api/admin/setup", bad), 400, 422)
assert setup()["step"] == "choice"

# ---- it stops and carries on where it was
assert setup(step="3")["step"] == "3" and ready(MOM)["setup"]["step"] == "3"
v = setup(step="done", left_at="3", hidden=False)
assert v["todo"] == ["walk"], v
v = setup(left_at="")
assert v["todo"] == ["link"], v
assert ready(MOM)["tutorial_new"] is True, "the tour is offered once the setup is done"
assert setup(away="direct")["todo"] == ["away", "link"] and setup(away="home")["todo"] == ["link"]
ok(post(MOM, "/api/admin/backups/password", {"saved": True})); ok(put(MOM, "/api/admin/backups", {"on": True, "tz": "UTC"}))
assert setup()["todo"] == ["backups", "link"]
assert setup(games=False, apps=False)["todo"] == ["backups"]
assert setup(hidden=True)["todo"] == [] and setup(hidden=False, apps=True)["todo"] == ["backups", "link"]
print("where it stopped, and what's left for later")

# ---- not linked: apps are off whatever their switch says, and the page says why
f = ok(get(MOM, "/api/admin/features"))
assert f["on"]["apps"] is True and f["games_linked"] is False, f
assert r["config"]["features"]["apps"] is False and r["config"]["games"]["on"] is False
assert "linked to a Llamble account" in no(get(DAD, "/api/apps"), 403), "not linked"
fake_store.start(8188)
APP = "test.notes"
pkg = app_package(APP)
no(requests.post(B + "/api/games/packages", headers=H(MOM), data=pkg), 400, 403)
print("without a Llamble account, no apps")

# ---- linked from the setup with games not wanted: apps come on, games stay off
link = lambda **k: requests.get(ok(post(MOM, "/api/games/admin/link", {"server": B, **k}))["url"]).text
page = link(setup=True); assert "Linked" in page and "games are on" not in page, page
c = ready(DAD)["config"]; assert c["features"]["apps"] is True and c["games"]["on"] is False, c
assert setup()["linked"] is True and setup()["todo"] == ["backups"]

# ---- adding an app doesn't need games; a game still does
fake_store.products["notes"] = {"title": "Notes", "kind": "app", "package": APP, "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1, "bytes": pkg}
gm = {"id": "t.game", "name": "Game", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "games": [{"id": "g", "name": "G", "slots": {"min": 1, "max": 1}, "options": []}], "client": {"web": "client/web/index.html"}}
fake_store.products["game"] = {"title": "Game", "package": "t.game", "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1, "bytes": fake_store.signed_package(gm, {"client/web/index.html": b"<!doctype html>"})}
ok(post(MOM, "/api/games/store/install", {"slug": "notes"}))
apps = lambda t: [a["id"] for a in ok(get(t, "/api/apps"))["apps"]]
assert apps(DAD) == [APP]
no(post(MOM, "/api/games/store/install", {"slug": "game"}), 400, 403)
ok(put(MOM, "/api/admin/features", {"apps": False})); assert "turned off" in no(post(MOM, "/api/games/store/install", {"slug": "notes"}), 400, 403)
ok(put(MOM, "/api/admin/features", {"apps": True, "games": True})); ok(post(MOM, "/api/games/store/install", {"slug": "game"}))
print("an app is added with games off; a game isn't")

# ---- unlinked: games and apps both go, nothing of theirs is deleted
ok(post(MOM, "/api/games/admin/unlink"))
c = ready(DAD)["config"]; assert c["features"]["apps"] is False and c["games"]["on"] is False, c
no(get(DAD, "/api/apps"), 403); no(requests.post(B + "/api/games/packages", headers=H(MOM), data=pkg), 400, 403)
# linked again from the Games page: both are back, with the app still there
assert "games are on" in link(); assert apps(DAD) == [APP] and ready(DAD)["config"]["games"]["on"] is True
print("unlinking turns apps off too, and linking again brings them back")

print("first-time setup: all passed")
