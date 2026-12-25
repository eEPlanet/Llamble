# Llamble Play (LLAMBLE_PLAY=1): a Llamble for people with no Llamble, games and voice only.
# Sign-up with no invite, adults only, filtered names, a few accounts per address a day. For
# players everything but games, lobbies, voice, friends, block and report is closed (servers,
# DMs, chat in lobbies too, files, pictures, the profile's free text). Staff (admins) pass.
# Staff can ban: signed out, out of their lobby, can't sign in, and no new accounts from their
# sign-up address for a while.
# Needs LLAMBLE_PLAY=1 LLAMBLE_PLAY_SIGNUPS_PER_DAY=4 LLAMBLE_STORE_URL=http://127.0.0.1:8188.
import json, os, sys, time, requests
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

assert ok(requests.get(B + "/api/info"))["play"] is True
s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Llamble Play"}))
A = s["token"]
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text

# ---- sign-up: closed by default (testers need an invite from staff); open: no invite.
# Always 18+, filtered names, 5 a day from one address here.
reg = lambda n, **kw: requests.post(B + "/api/auth/register", json={"username": n, "password": "pass-word-123", **kw})
assert ok(requests.get(B + "/api/info"))["play_signups_open"] is False
assert "invite only" in ok(reg("tester", adult=True), 403)["error"]
inv = ok(requests.post(B + "/api/admin/invites", headers=H(A), json={"max_uses": 1}))["code"]
assert "18" in ok(reg("tester", invite=inv), 400)["error"]
T = ok(reg("tester", invite=inv, adult=True))["token"]
ok(reg("tester2", invite=inv, adult=True), 400)  # the invite is used up
assert ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": True}))["signups_open"] is True
assert ok(requests.get(B + "/api/info"))["play_signups_open"] is True
assert "18" in ok(reg("wren"), 400)["error"]
assert "isn't allowed" in ok(reg("n4z1_boy", adult=True), 400)["error"]
assert "isn't allowed" in ok(reg("wren", adult=True, display_name="add me on d1sc0rd"), 400)["error"]
assert "isn't allowed" in ok(reg("LlambleStaff", adult=True), 400)["error"]
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))
# ---- sign in with a Llamble (store) account: a new player, then the same one again
def store_signin(email, **kw):
    fake_store.next_account["email"] = email
    r = ok(requests.post(B + "/api/play/signin/start", json={"server": B, **kw}))
    page = requests.get(r["url"])  # the store sends the browser back to /api/play/signin/done
    return page.text
ok(requests.post(B + "/api/play/signin/start", json={"server": B}), 400)  # 18+
html = store_signin("sam@example.com", adult=True)
assert "llamble.token" in html, html[:300]
tok = html.split('"llamble.token", "')[1].split('"')[0]
sam = me(tok)
assert sam["display_name"].startswith("Player ") and "sam" not in sam["username"], sam
assert "sam@example.com" not in json.dumps(sam)
again = store_signin("sam@example.com", adult=True).split('"llamble.token", "')[1].split('"')[0]
assert me(again)["id"] == sam["id"], "the same account the next time"
assert "password" in ok(requests.post(B + "/api/auth/login", json={"username": sam["username"], "password": "!"}), 401)["error"]
# from the app: it can't read the browser, so it asks with its own secret, and only after "Yes,
# sign in the app" on a page showing the number the app shows
def app_signin(email, **kw):
    fake_store.next_account["email"] = email
    r = ok(requests.post(B + "/api/play/signin/start", json={"server": B, "adult": True, "app": True, **kw}))
    poll = lambda: requests.post(B + "/api/play/signin/poll", json={"poll": r["poll"]})
    assert ok(poll()) == {"waiting": True}
    return r, poll, requests.get(r["url"]).text
r, poll, page = app_signin("sam@example.com")
assert r["code"] in page and "llamble.token" not in page and r["poll"] not in page, page[:400]
assert ok(poll()) == {"waiting": True}, "nothing until they say yes"
conf = page.split('name="confirm" value="')[1].split('"')[0]
assert "Go back to the Llamble app" in requests.post(B + "/api/play/signin/confirm", data={"confirm": conf}).text
assert me(ok(poll())["token"])["id"] == sam["id"]
ok(poll(), 400)  # handed over once
assert "already used" in requests.post(B + "/api/play/signin/confirm", data={"confirm": conf}).text
ok(requests.post(B + "/api/play/signin/poll", json={"poll": "nope"}), 400)
print("sign in from the app: the browser shows the app's number, the app is signed in only after a yes, once")
# is an invite code good? asked without an account
code = ok(requests.post(B + "/api/admin/invites", headers=H(A), json={"max_uses": 1}))["code"]
ok(requests.get(B + "/api/invites/" + code)); assert requests.get(B + "/api/invites/nope-nope").status_code in (400, 404)
assert requests.post(B + "/api/invites/" + code, headers=H(T)).status_code == 403
# "Log in" asks for no 18+ tick (the store's accounts are for adults)
fake_store.next_account["email"] = "sam@example.com"
assert "llamble.token" in requests.get(ok(requests.post(B + "/api/play/signin/start", json={"server": B, "login": True}))["url"]).text
# closed sign-ups: a new account needs an invite, someone who signed in before doesn't
ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": False}))
assert "invite only" in store_signin("tia@example.com", adult=True)
r, poll, page = app_signin("uma@example.com")
assert "invite only" in page and "invite only" in ok(poll(), 400)["error"], "the app hears why"
# turned away once doesn't lock them out: with an invite (or open sign-ups) the same account gets in
ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": True}))
token_in = lambda html: html.split('"llamble.token", "')[1].split('"')[0]
uma = me(token_in(store_signin("uma@example.com", adult=True)))
assert me(token_in(store_signin("uma@example.com", adult=True)))["id"] == uma["id"]
ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": False}))
print("someone turned away for want of an invite can sign in once they may")
# a name-and-password player who linked their Llamble account in My Settings is the same person
# when they sign in with it; staff always use their password
def link_account(tok, email):
    fake_store.next_account["email"] = email
    assert "Linked" in requests.get(ok(requests.post(B + "/api/games/account/link", headers=H(tok), json={"server": B}))["url"]).text
link_account(T, "tess@example.com")
assert me(token_in(store_signin("tess@example.com", adult=True)))["id"] == me(T)["id"]
link_account(A, "boss@example.com")
page = store_signin("boss@example.com", adult=True)
assert "llamble.token" not in page and "name and password" in page, page[-300:]
print("a linked Llamble account signs in the player who linked it; staff need their password")
store_signin("sam@example.com", adult=True)
ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": True}))
print("sign in with a Llamble account: 18+, a new player with a plain name (no email shown), the same account next time, invite only while closed")
W = ok(reg("wren", adult=True, display_name="Wren"))["token"]
X = ok(reg("xena", adult=True))["token"]
ok(reg("one_too_many", adult=True), 429)  # tester, sam and uma (through the store), wren, xena
w_id, x_id, z_id = me(W)["id"], me(X)["id"], me(T)["id"]
assert not me(W).get("is_admin")
print("sign-up: closed by default (staff invite), then open with no invite; 18+ only, names filtered, 5 accounts a day from one address")

# ---- closed for players, open for staff
closed = [
    ("post", "/api/guilds", {"name": "Mine"}),
    ("post", "/api/users/@me/channels", {"recipient_id": x_id}),
    ("post", "/api/parties", {}),
    ("post", "/api/files", None),
    ("patch", "/api/users/@me/profile", {"bio": "find me elsewhere"}),
    ("post", "/api/bot/dm", {}),
    ("get", "/api/discover", None),
    ("get", "/api/reports", None),
    ("post", "/api/kids", {"username": "kiddo", "password": "pass-word-123"}),
    ("get", "/api/games/admin", None),
]
for m, p, body in closed:
    r = getattr(requests, m)(B + p, headers=H(W), json=body)
    assert r.status_code == 403 and r.json().get("code") == "play_only", (p, r.status_code, r.text[:200])
assert requests.get(B + "/apps/x/gw/y", headers=H(W)).status_code == 403
assert ok(requests.patch(B + "/api/users/@me", headers=H(W), json={"avatar_file_id": "abc"}), 403)["error"] == "Llamble Play has no profile pictures"
assert "isn't allowed" in ok(requests.patch(B + "/api/users/@me", headers=H(W), json={"display_name": "s.e.x"}), 400)["error"]
assert ok(requests.patch(B + "/api/users/@me", headers=H(W), json={"display_name": "Wren B"}))["display_name"] == "Wren B"
ok(requests.get(B + "/api/games/admin", headers=H(A)))
ok(requests.get(B + "/api/reports", headers=H(A)))
# friends (invites only) and block stay open
ok(requests.post(B + "/api/friends", headers=H(W), json={"user_id": x_id}))
ok(requests.put(f"{B}/api/friends/{w_id}", headers=H(X)))
ok(requests.put(f"{B}/api/blocks/{z_id}", headers=H(W))); ok(requests.delete(f"{B}/api/blocks/{z_id}", headers=H(W)))
print("closed for players: servers, DMs, parties, files, profile text, AI, discover, family, game admin; friends and block open")

# ---- a game: lobbies and quick match work, lobby chat doesn't
PK = "play.test"
ttt = {"id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2}, "kids_ok": True, "server": "referee", "options": []}
m = {"id": PK, "name": "Play Games", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "games": [ttt],
     "client": {"web": "client/web/index.html"},
     "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}
files = {"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(), "client/web/index.html": b"<!doctype html><title>ttt</title>"}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, files)))
call = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": PK, "msg": msg}))
assert ok(requests.get(B + "/api/games", headers=H(W)))["packages"][0]["games"][0]["id"] == "ttt"
r = call(W, {"op": "host", "game": "ttt", "access": "open", "reach": ["here"]})
assert r.get("ok"), r
r = call(X, {"op": "quick_match", "game": "ttt"})
assert r.get("ok"), r
lob = lambda t: ok(requests.get(f"{B}/api/games/places/{PK}", headers=H(t)))
r = call(W, {"op": "chat", "text": "hello"})
assert r.get("code") == "play_only", r
print("games: host and quick match work; lobby chat is refused")

# ---- report a player, then staff ban them
rid = ok(requests.post(B + "/api/reports", headers=H(W), json={"user_id": x_id, "reason": "harassment", "note": "In a Tic-tac-toe lobby: shouting at me"}))["id"]
reps = ok(requests.get(B + "/api/reports", headers=H(A)))
assert any(x["id"] == rid for x in reps), reps
ok(requests.post(f"{B}/api/play/bans/{x_id}", headers=H(W), json={"reason": "x"}), 403)
ok(requests.post(f"{B}/api/play/bans/{x_id}", headers=H(A), json={"reason": "Harassment in a lobby"}))
assert requests.get(B + "/api/users/@me", headers=H(X)).status_code == 401, "signed out everywhere"
assert "banned" in ok(requests.post(B + "/api/auth/login", json={"username": "xena", "password": "pass-word-123"}), 403)["error"]
assert ok(reg("xena_again", adult=True), 403)["error"].startswith("New accounts can't be made")
bans = ok(requests.get(B + "/api/play/bans", headers=H(A)))["bans"]
assert bans[0]["user_id"] == x_id and bans[0]["reason"] == "Harassment in a lobby"
ok(requests.get(B + "/api/play/bans", headers=H(W)), 403)
ok(requests.delete(f"{B}/api/play/bans/{x_id}", headers=H(A)))
ok(requests.post(B + "/api/auth/login", json={"username": "xena", "password": "pass-word-123"}))
print("report reaches staff; ban signs them out, stops sign-in and new accounts from their address; unban lets them back in")
print("PLAY OK")
