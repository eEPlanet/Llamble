# Game updates (store contract "game updates", tests/fake_store.py): the check finds an
# update, the store's details (rating, description, pictures) refresh without a download, a
# rating above this Llamble's limit hides the game until an admin OKs it, "Update
# automatically" installs between matches (a match keeps the version it started on; a
# same-version update waits for it to end), "Ask first" shows the update and installs on
# Update, a roll back (a lower version) installs like any update, and what the apps cache by
# (the build tag) changes with each install.
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188, LLAMBLE_GAME_UPDATE_SOFT_S=0 and
# LLAMBLE_GAME_UPDATE_TICK_MS=300 (run_all.sh sets them).
import hashlib, json, os, sys, time, requests
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None


def build(version, page):
    """A package with the fake referee and a web page saying which build it is."""
    files = {
        "server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(),
        "client/web/index.html": page.encode(),
    }
    m = {"id": P, "name": "Update Games", "studio": "Test", "publisher": "Test", "version": version, "protocol": 1,
         "games": [{"id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2, "names": ["X", "O"]}, "kids_ok": True, "options": [], "server": "referee"}],
         "client": {"web": "client/web/index.html"},
         "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}
    return m, files


def wait(pred, what, timeout=10):
    end = time.time() + timeout
    while time.time() < end:
        v = pred()
        if v:
            return v
        time.sleep(0.1)
    raise AssertionError("timed out waiting for " + what)


P = "test.upd"
s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X = reg("wren"), reg("xena")

store = fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text
m, fs = build("1.0.0", "build one")
fake_store.add("upd-game", "Update Games", dict(m, release="r1"), fs)
fake_store.products["upd-game"]["details"].update({"title": "Update Games", "tagline": "Three in a row", "description": "First words.", "rating": "e",
                                                   "genres": ["board"], "cover": "http://127.0.0.1:8188/cover/upd?v=1", "pictures": ["http://127.0.0.1:8188/cover/upd?v=1"]})
assert ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "upd-game"}))["version"] == "1.0.0"


def pkg(t=W):
    g = ok(requests.get(B + "/api/games", headers=H(t)))
    return next((p for p in g["packages"] if p["id"] == P), None), g


def page(t=W):
    """The game's web page as the apps get it (a fresh play address)."""
    r = ok(requests.post(f"{B}/api/games/play/{P}", headers=H(t)))
    return requests.get(B + r["url"]).text, r


def check(t=A, code=200):
    return ok(requests.post(B + "/api/games/updates/check", headers=H(t), json={}), code)


def call(t, msg):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": P, "msg": msg}))


# ---- the check: nothing to do while up to date (the store's endpoint isn't on yet: an error, nothing breaks)
r = requests.post(B + "/api/games/updates/check", headers=H(A), json={})
assert r.status_code == 400, r.text
fake_store.updates_on["on"] = True
u = check()
it = {i["package"]: i for i in u["items"]}[P]
assert it["status"] == "" and it["store"]["version"] == "1.0.0" and u["mode"] == "auto", it
assert requests.post(B + "/api/games/updates/check", headers=H(W), json={}).status_code == 403, "Check now is for managers"
assert ok(requests.post(B + "/api/games/updates/check", headers=H(W), json={"soft": True}))["ok"], "the Games page opening checks (anyone)"
assert requests.get(B + "/api/games/updates", headers=H(W)).status_code == 403
p, _ = pkg()
assert p["store"]["description"] == "First words." and p["store"]["tagline"] == "Three in a row" and p["store"]["pictures"] == ["http://127.0.0.1:8188/cover/upd?v=1"], p.get("store")
assert p["games"][0]["rating"] == "e" and p["games"][0]["genres"] == ["board"] and p["update"] is None
build1 = p["build"]
assert build1.startswith("1.0.0.")
print("check: what's current and the store's details, Check now for managers, the Games page for anyone")

# ---- details refresh at once (no download)
fake_store.products["upd-game"]["details"]["description"] = "New words."
fake_store.products["upd-game"]["details"]["pictures"] = ["http://127.0.0.1:8188/cover/upd?v=2"]
check()
p, _ = pkg()
assert p["store"]["description"] == "New words." and p["store"]["pictures"] == ["http://127.0.0.1:8188/cover/upd?v=2"] and p["version"] == "1.0.0" and p["build"] == build1, p
print("details: description and pictures refresh without installing anything")

# ---- a rating above this Llamble's limit hides the game until an admin OKs it
fake_store.products["upd-game"]["details"]["rating"] = "m"
check()
p, g = pkg(W)
assert p is None, "hidden: Mature is above the limit (Teen)"
assert call(W, {"op": "host", "game": "ttt"})["code"] == "rating"
p, g = pkg(A)
assert p is None and [h["id"] for h in g["held"]] == [P] and g["held"][0]["rating"] == "m", g.get("held")
assert ok(requests.get(B + "/api/games/updates", headers=H(A)))["items"][0]["held"] == "m"
assert requests.post(f"{B}/api/games/updates/{P}/rating-ok", headers=H(W)).status_code == 403, "an admin OKs it"
ok(requests.post(f"{B}/api/games/updates/{P}/rating-ok", headers=H(A)))
p, g = pkg(W)
assert p and p["games"][0]["rating"] == "m", "shown again at its new rating"
assert g["held"] == []
# the OK is for that rating: a higher one hides it again
fake_store.products["upd-game"]["details"]["rating"] = "ao"
check()
assert pkg(W)[0] is None
fake_store.products["upd-game"]["details"]["rating"] = "e"
check()
assert pkg(W)[0]["games"][0]["rating"] == "e"
print("rating: above the limit it's hidden until an admin OKs that rating; a higher one hides it again")

# ---- update automatically: a match keeps its version; the lobby moves on between matches
assert call(W, {"op": "host", "game": "ttt"})["ok"]
LID = pkg(W)[1]["my_lobby"]["id"]
assert call(X, {"op": "join", "id": LID})["ok"]
call(X, {"op": "ready", "on": True})
assert call(W, {"op": "start"})["ok"]
assert pkg(W)[1]["my_lobby"]["state"] == "playing"
call(W, {"op": "action", "action": {"type": "move", "cell": 0}})
m2, fs2 = build("1.1.0", "build two")
fake_store.publish("upd-game", m2, fs2, "r2")
check()
wait(lambda: pkg(A)[0]["version"] == "1.1.0", "1.1.0 installed (a new version: the match keeps 1.0.0's files)")
p, g = pkg(W)
assert p["build"] != build1 and p["build"].startswith("1.1.0."), "the build tag the apps cache by changed"
assert g["my_lobby"]["version"] == "1.0.0" and g["my_lobby"]["state"] == "playing", g["my_lobby"]
txt, pr = page(W)
assert txt == "build one" and pr["version"] == "1.0.0", "players in the match keep the version it started on"
txt, pr = page(A)
assert txt == "build two" and pr["version"] == "1.1.0" and pr["build"] == p["build"], "everyone else gets the new one"
call(X, {"op": "action", "action": {"type": "move", "cell": 3}})
assert call(W, {"op": "action", "action": {"type": "move", "cell": 1}})["ok"], "the match goes on, on 1.0.0"
# a same-version update (signed again, new files) waits while a match uses that version
call(X, {"op": "action", "action": {"type": "move", "cell": 4}})
call(W, {"op": "action", "action": {"type": "move", "cell": 2}})
wait(lambda: pkg(W)[1]["my_lobby"]["state"] == "ended", "the match ends")
call(X, {"op": "ready", "on": True})
assert call(W, {"op": "start"})["ok"]
g = pkg(W)[1]
assert g["my_lobby"]["version"] == "1.1.0" and g["my_lobby"]["state"] == "playing", ("the next match plays the new version", g["my_lobby"])
assert page(W)[0] == "build two"
m3, fs3 = build("1.1.0", "build two, fixed")
fake_store.publish("upd-game", m3, fs3, "r3")
check()
time.sleep(1.2)
it = {i["package"]: i for i in ok(requests.get(B + "/api/games/updates", headers=H(A)))["items"]}[P]
assert it["status"] == "queued" and it["release"] == "r2", ("waits for the match on 1.1.0", it)
assert pkg(A)[0]["update"]["status"] == "queued"
assert call(W, {"op": "action", "action": {"type": "move", "cell": 0}})["ok"]
assert call(W, {"op": "leave"})["ok"]  # the match ends (a player left)
assert call(X, {"op": "leave"})["ok"]
wait(lambda: {i["package"]: i for i in ok(requests.get(B + "/api/games/updates", headers=H(A)))["items"]}[P]["release"] == "r3", "installed once no match uses 1.1.0")
assert page(W)[0] == "build two, fixed" and pkg(A)[0]["update"] is None
print("automatic: installs between matches; a match keeps its version and the lobby moves on before its next match; a same-version update waits for the match")

# ---- ask first: "Update available", then Update
assert requests.put(B + "/api/games/admin", headers=H(W), json={"updates": "ask"}).status_code == 403
assert requests.put(B + "/api/games/admin", headers=H(A), json={"updates": "sometimes"}).status_code == 400
assert ok(requests.put(B + "/api/games/admin", headers=H(A), json={"updates": "ask"}))["updates"] == "ask"
m4, fs4 = build("1.2.0", "build three")
fake_store.publish("upd-game", m4, fs4, "r4")
check()
time.sleep(1)
p = pkg(A)[0]
assert p["version"] == "1.1.0" and p["update"]["status"] == "available" and p["update"]["version"] == "1.2.0", p["update"]
assert pkg(W)[0]["update"] is None, "only managers see it"
assert requests.post(f"{B}/api/games/updates/{P}/apply", headers=H(W)).status_code == 403
r = ok(requests.post(f"{B}/api/games/updates/{P}/apply", headers=H(A)))
assert r["updated"] is True, r
assert pkg(A)[0]["version"] == "1.2.0" and page(A)[0] == "build three"
assert requests.post(f"{B}/api/games/updates/{P}/apply", headers=H(A)).status_code == 400, "nothing left to update"
print("ask first: managers see Update available and press Update")

# ---- a roll back at the store arrives as an update, even at a lower version
ok(requests.put(B + "/api/games/admin", headers=H(A), json={"updates": "auto"}))
fake_store.publish("upd-game", m3, fs3, "r5")
b_before = pkg(A)[0]["build"]
check()
wait(lambda: pkg(A)[0]["version"] == "1.1.0", "the lower version installed")
p = pkg(A)[0]
assert page(A)[0] == "build two, fixed" and p["build"] != b_before and p["update"] is None
it = {i["package"]: i for i in ok(requests.get(B + "/api/games/updates", headers=H(A)))["items"]}[P]
assert it["release"] == "r5" and it["status"] == "", it
print("roll back: the store's lower version installs like any update")

# ---- a package the store doesn't list (installed from a file) is left alone
fake_store.products["upd-game"]["installable"] = False
fake_store.publish("upd-game", m4, fs4, "r6")
check()
time.sleep(1)
assert pkg(A)[0]["version"] == "1.1.0", "not installable here: kept"
print("GAME UPDATES OK")
