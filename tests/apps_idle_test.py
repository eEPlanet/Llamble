# When an app's program runs (proposal "Spaces and lobbies: access, locks and keeping", When the
# game or app program runs): it stops after the idle time with nobody in it and no work in
# progress, and the next person to open it starts it again (Starting… then Running); open
# screens' heartbeats and phone apps listening keep it running, and so do requests waiting for an
# answer and the app saying it's busy; the admin's idle stop per app (a time, the default, or keep
# it running); always_on apps keep running (and start by themselves), unless the admin set an idle
# stop or it's their quiet hours; an admin's Stop; What's running (apps and games: since when,
# why, Stop; never "server" in its words).
# Needs LLAMBLE_APP_IDLE_S=2 LLAMBLE_APP_IDLE_TICK_MS=300 LLAMBLE_APP_HERE_MS=1500
# LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh).
import base64, datetime, hashlib, io, json, os, sys, threading, time, zipfile
import requests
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
        time.sleep(0.1)


def app_package(pid, **extra):
    m = {
        "id": pid, "kind": "app", "name": "Idle " + pid.split(".")[-1], "version": "1.0.0", "protocol": "llamble-app/1",
        "studio": "Test", "publisher": "Test", "category": "family", "rating": "e",
        "surfaces": ["library", "space"], "permissions": [],
        "storage": [{"kind": "notes", "name": "Notes", "personal": False, "keep": "forever"}],
        "client": {"web": "client/web/index.html"},
        "server": {"builds": {"linux-x64": "server/linux/notes"}},
    }
    m.update(extra)
    files = {"server/linux/notes": open(os.path.join(DIR, "fake_app.py"), "rb").read(), "client/web/index.html": b"<!doctype html><title>idle</title>"}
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


# ---- Mom (Master Admin) and Dad; a Llamble linked to the store; two apps, one always on
s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 5}))["code"]
DAD = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "dad", "display_name": "Dad", "password": "pass-word-123"}))["token"]
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text

APP, ALWAYS = "test.idle", "test.always"
got = ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(APP)))
assert got["running"] is True, got


def status(app):
    return next(a for a in ok(requests.get(B + "/api/apps", headers=H(MOM)))["apps"] if a["id"] == app)["status"]


def call(t, method, params=None, app=APP):
    return ok(requests.post(f"{B}/api/apps/{app}/call", headers=H(t), json={"method": method, "params": params or {}, "door": "home"}))


def here(t, app=APP):
    return ok(requests.post(f"{B}/api/apps/{app}/here", headers=H(t), json={"door": "home"}))["status"]


def running(t=MOM):
    return ok(requests.get(B + "/api/apps/running", headers=H(t)))


def item(app, d=None):
    return next((i for i in (d or running())["items"] if i["kind"] == "app" and i["id"] == app), None)


def admin(**body):
    return ok(requests.put(B + "/api/apps/admin", headers=H(MOM), json=body))


def log(app):
    return "\n".join(ok(requests.get(f"{B}/api/apps/{app}/log", headers=H(MOM)))["lines"])


# ---- nobody in it: it stops after the idle time (2 s here), and says why
assert status(APP)["state"] == "running"
it = item(APP)
assert it and it["since"] and it["idle_s"] == 2 and not it["always_on"], it
assert all("server" not in w["text"].lower() for w in it["why"]), it
st = until(lambda: (lambda x: x if x["state"] == "stopped" else None)(status(APP)), "an idle app stops", 8)
assert "nobody used it for 2 seconds" in st["stopped_why"], st
assert "nobody used it" in log(APP)
assert item(APP) is None
nr = next(a for a in running()["not_running"] if a["id"] == APP)
assert nr["state"] == "stopped" and "nobody used it" in nr["stopped_why"], nr

# ---- the next person to open it starts it again: Starting…, then Running
o = ok(requests.post(f"{B}/api/apps/{APP}/open", headers=H(DAD), json={"door": "home"}))
assert o["status"]["state"] == "stopped", o["status"]
seen = set()
until(lambda: seen.add(here(DAD)["state"]) or "running" in seen, "it starts again", 8)
pid1 = call(DAD, "pid")["result"]["pid"]

# ---- someone in it (the open screens' heartbeat) keeps it running past the idle time
end = time.time() + 4.5
while time.time() < end:
    here(DAD)
    time.sleep(0.4)
assert status(APP)["state"] == "running" and call(DAD, "pid")["result"]["pid"] == pid1, "the heartbeat kept it running"
it = item(APP)
assert any(w["code"] == "people" and "Dad" in w["text"] for w in it["why"]), it
assert it["stops_at"] is None, it
# the heartbeat stops (the screens closed): it stops after the heartbeat's time and the idle time
until(lambda: status(APP)["state"] == "stopped", "stops once nobody is in it", 8)

# ---- work in progress: a request waiting for its answer keeps it running
res = {}
th = threading.Thread(target=lambda: res.update(call(DAD, "slow", {"seconds": 4.5})))
th.start()
time.sleep(3.5)
it = item(APP)
assert it and any(w["code"] == "work" and "Work in progress" in w["text"] for w in it["why"]), it
th.join()
assert res["ok"] and res["result"]["slept"] == 4.5, res
pid2 = res["result"]["pid"]
# the app says it's busy (work Llamble can't see): kept running until it says it's done
assert call(DAD, "busy", {"busy": True})["ok"]
time.sleep(4.5)
assert call(DAD, "pid")["result"]["pid"] == pid2, "busy kept it running"
it = item(APP)
assert any(w["code"] == "work" and "busy" in w["text"] for w in it["why"]), it
assert call(DAD, "busy", {"busy": False})["ok"]
until(lambda: status(APP)["state"] == "stopped", "stops once the work is done", 8)

# ---- the admin's idle stop: keep it running, a time of its own, back to the default
for bad in (0, -5, "soon", 999_999_999):
    r = requests.put(B + "/api/apps/admin", headers=H(MOM), json={"app": APP, "idle_stop": bad})
    assert r.status_code == 400, (bad, r.text)
assert requests.put(B + "/api/apps/admin", headers=H(DAD), json={"app": APP, "idle_stop": "never"}).status_code == 403
a = next(x for x in admin(app=APP, idle_stop="never")["apps"] if x["id"] == APP)
assert a["settings"]["idle_stop_s"] == 0 and a["idle"]["kept"] and a["idle"]["default_s"] == 2, a
call(DAD, "pid")
time.sleep(4)
assert status(APP)["state"] == "running", "kept running"
assert any(w["code"] == "kept" for w in item(APP)["why"]), item(APP)
a = next(x for x in admin(app=APP, idle_stop=1)["apps"] if x["id"] == APP)
assert a["settings"]["idle_stop_s"] == 1 and a["idle"]["idle_s"] == 1, a
until(lambda: status(APP)["state"] == "stopped", "its own idle time", 6)
assert "nobody used it for 1 seconds" in status(APP)["stopped_why"] or "nobody used it for 1 second" in status(APP)["stopped_why"]
a = next(x for x in admin(app=APP, idle_stop="default")["apps"] if x["id"] == APP)
assert a["settings"]["idle_stop_s"] is None and a["idle"]["idle_s"] == 2, a

# ---- an admin's Stop (What's running); it starts again on the next call
call(DAD, "pid")
assert requests.post(B + "/api/apps/running/stop", headers=H(DAD), json={"kind": "app", "id": APP}).status_code == 403
assert requests.get(B + "/api/apps/running", headers=H(DAD)).status_code == 403
d = ok(requests.post(B + "/api/apps/running/stop", headers=H(MOM), json={"kind": "app", "id": APP}))
assert item(APP, d) is None and status(APP)["stopped_why"] == "stopped by an admin", status(APP)
assert call(DAD, "pid")["ok"], "the next call starts it again"
assert requests.post(B + "/api/apps/running/stop", headers=H(MOM), json={"kind": "app", "id": "no.such"}).status_code == 404

# ---- always on: shown before it's used, keeps running, starts by itself
got = ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package(ALWAYS, always_on=True)))
assert got["running"] is True
lib = next(a for a in ok(requests.get(B + "/api/apps", headers=H(DAD)))["apps"] if a["id"] == ALWAYS)
assert lib["always_on"] is True and lib["status"]["state"] == "running", lib
adm = next(x for x in ok(requests.get(B + "/api/apps/admin", headers=H(MOM)))["apps"] if x["id"] == ALWAYS)
assert adm["always_on"] and adm["idle"]["kept"] and adm["idle"]["idle_s"] is None, adm
time.sleep(4)
assert status(ALWAYS)["state"] == "running", "always on keeps running with nobody in it"
it = item(ALWAYS)
assert it["always_on"] and any(w["code"] == "always_on" for w in it["why"]) and it["stops_at"] is None, it
# an admin's Stop holds it stopped until someone opens it
ok(requests.post(B + "/api/apps/running/stop", headers=H(MOM), json={"kind": "app", "id": ALWAYS}))
time.sleep(2)
assert status(ALWAYS)["state"] == "stopped", "stays stopped after an admin's Stop"
ok(requests.post(f"{B}/api/apps/{ALWAYS}/open", headers=H(DAD), json={"door": "home"}))
until(lambda: status(ALWAYS)["state"] == "running", "opening it starts it again", 8)
time.sleep(4)
assert status(ALWAYS)["state"] == "running", "and it's always on again"
# the admin's idle stop applies to it too
admin(app=ALWAYS, idle_stop=1)
until(lambda: status(ALWAYS)["state"] == "stopped", "an always-on app with an idle stop", 8)
# back to the default: it starts by itself (nobody opened it)
admin(app=ALWAYS, idle_stop="default")
until(lambda: status(ALWAYS)["state"] == "running", "always on starts by itself", 8)
# quiet hours (now): it isn't kept running, and stops with nobody in it
for bad in ({"start": "25:00", "end": "07:00"}, {"start": "07:00", "end": "07:00"}, {"start": "x"}, "night"):
    r = requests.put(B + "/api/apps/admin", headers=H(MOM), json={"app": ALWAYS, "quiet_hours": bad})
    assert r.status_code == 400, (bad, r.text)
now = datetime.datetime.now(datetime.timezone.utc)
q = {"start": (now - datetime.timedelta(hours=1)).strftime("%H:%M"), "end": (now + datetime.timedelta(hours=1)).strftime("%H:%M"), "utc_offset_min": 0}
a = next(x for x in admin(app=ALWAYS, quiet_hours=q)["apps"] if x["id"] == ALWAYS)
assert a["settings"]["quiet_hours"]["start"] == q["start"] and a["idle"]["quiet_now"] and not a["idle"]["kept"], a
until(lambda: status(ALWAYS)["state"] == "stopped", "quiet hours: stops with nobody in it", 8)
# quiet hours over (later in the day): kept running again, by itself
later = {"start": (now + datetime.timedelta(hours=2)).strftime("%H:%M"), "end": (now + datetime.timedelta(hours=3)).strftime("%H:%M"), "utc_offset_min": 0}
a = next(x for x in admin(app=ALWAYS, quiet_hours=later)["apps"] if x["id"] == ALWAYS)
assert not a["idle"]["quiet_now"] and a["idle"]["kept"], a
until(lambda: status(ALWAYS)["state"] == "running", "after quiet hours it runs again", 8)
a = next(x for x in admin(app=ALWAYS, quiet_hours=False)["apps"] if x["id"] == ALWAYS)
assert a["settings"]["quiet_hours"] is None, a

# ---- games in What's running: a lobby keeping a game ready, its program's Stop
HERE = DIR
GM = "idle.race"
gm = {
    "id": GM, "name": "Dot Race", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
    "games": [{"id": "race", "name": "Dot race", "slots": {"min": 1, "max": 2}, "kids_ok": True, "server": "dedicated", "options": []}],
    "client": {"web": "client/web/index.html"},
    "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"},
               "rt": {"input_hz": 10, "snap_hz": 15}, "warm": "on_lobby", "idle_shutdown_s": 10},
}
gfiles = {"server/linux/dot-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=fake_store.signed_package(gm, gfiles)))
r = ok(requests.post(B + "/api/games/call", headers=H(DAD), json={"package": GM, "msg": {"op": "host", "game": "race"}}))
assert r["ok"], r


def game_item():
    return next((i for i in running()["items"] if i["kind"] == "game" and i["id"] == GM), None)


g = until(game_item, "the game's program shows", 10)
assert g["name"] == "Dot Race" and g["since"] and g["state"] == "running" and g["hosted_by"] is None, g
assert any(w["code"] == "lobby" and "keeping it ready" in w["text"] for w in g["why"]), g
assert all("server" not in w["text"].lower() for w in g["why"]), g
assert requests.post(B + "/api/apps/running/stop", headers=H(MOM), json={"kind": "game", "id": "other.game", "process": g["stop"]["process"]}).status_code == 404
ok(requests.post(B + "/api/apps/running/stop", headers=H(MOM), json=g["stop"]))
until(lambda: game_item() is None, "the game's program stopped", 10)

print("apps idle OK")
