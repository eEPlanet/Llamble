# Licenses lent to a Llamble (the store contract "licenses, lends, seat packs, revokes and
# add-ons", tests/fake_store.py): a seat pack lent to several Llambles at once (seats a total
# across them, part of it here, approved here), moving seats (never seats in use: they're
# released when free), reserved seats only the pack owner names (never in the shared line;
# idle sharing, given back when the borrower's match ends, never mid-game; a personal copy wins
# over a reserved seat: no reserving for copy owners, a notice when one gets a copy), a revoked license
# ending at the end of the match then released, and add-ons (included ones, a member's own
# copy, pooled add-on seats, the host's choice, everyone covered or the start is refused, game
# add-ons, the referee and start told, add-on files only for people covered).
# Needs LLAMBLE_GAME_ACCOUNT_SYNC_S=2, LLAMBLE_GAME_GRACE_MS=1500, LLAMBLE_GAME_BOT_PAUSE_MS=200
# and LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets them).
import hashlib, json, os, sys, threading, time, requests
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
DIR = os.path.dirname(os.path.abspath(__file__))


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None


def manifest(pid, paid=False, **extra):
    files = {"server/linux/ref": open(os.path.join(DIR, "fake_referee.py"), "rb").read(), "client/web/index.html": b"<!doctype html><title>t</title>"}
    m = {"id": pid, "name": pid, "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
         "games": [{"id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2}, "bots": {"fill": True, "levels": [1]}, "kids_ok": True,
                    "options": [{"key": "clock", "label": "Clock", "type": "choice", "default": 0,
                                 "choices": [{"label": "None", "value": None}, {"label": "1 s", "value": {"initial_s": 1}}]}], "server": "referee"}],
         "client": {"web": "client/web/index.html"},
         "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}
    if paid: m["license"] = "paid"
    m.update(extra)
    return m, files


def addon(pid, base, provides, paid=True):
    files = {"client/web/pack.json": json.dumps({"addon": pid}).encode()}
    m = {"id": pid, "name": "Add-on " + pid, "studio": "Test", "publisher": "Test", "version": "1.0.0", "type": "addon", "for": base,
         "base_version": "1.0.0", "provides": provides, "client": {"web": "client/web/pack.json"}}
    if paid: m["license"] = "paid"
    return m, files


def install(m, files):
    return ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, files)))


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
            if m.get("t") == "GAME":
                self.ev.append(m["d"]["msg"])

    def last(self, pred):
        return [e for e in self.ev if pred(e)][-1]

    def clear(self):
        self.ev.clear()

    def wait(self, pred, what, timeout=8):
        end = time.time() + timeout
        while time.time() < end:
            for e in list(self.ev):
                if pred(e):
                    return e
            time.sleep(0.05)
        raise AssertionError("never got: " + what + " " + json.dumps(self.ev[-5:])[:600])


def call(t, msg, pkg):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": pkg, "msg": msg}))


def until(f, what, timeout=8):
    end = time.time() + timeout
    while True:
        v = f()
        if v:
            return v
        assert time.time() < end, what
        time.sleep(0.2)


# ---- a Llamble linked to the store, five people
s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X, Y, Z = reg("wren"), reg("xena"), reg("yuri"), reg("zane")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
AID, WID, XID, YID, ZID = me(A), me(W), me(X), me(Y), me(Z)
store = fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text
LL = fake_store.seen_link["id"]

PP = "test.paid"
m, fs = manifest(PP, paid=True)
fake_store.products["paid"] = {"title": "Paid", "package": PP, "version": "1.0.0", "free": False, "min_seats": 1, "seats": 1, "bytes": b""}
install(m, fs)


def link_account(t, email):
    fake_store.next_account["email"] = email
    url = ok(requests.post(B + "/api/games/account/link", headers=H(t), json={"server": B}))["url"]
    assert "Linked" in requests.get(url).text


def seats(t=W, pkg=PP):
    return next(p for p in ok(requests.get(B + "/api/games", headers=H(t)))["packages"] if p["id"] == pkg)["seats"]


def lic(t, lid):
    return next((l for l in ok(requests.get(B + "/api/games/licenses", headers=H(t)))["licenses"] if l["id"] == lid), None)


def act(t, lid, body, code=200):
    return ok(requests.post(f"{B}/api/games/licenses/{lid}", headers=H(t), json=body), code)


ea, ew, ex, ey, ez = Ear(A), Ear(W), Ear(X), Ear(Y), Ear(Z)

# ---- a 2-Llamble, 10-seat pack: 7 seats at another Llamble, part of the rest lent here
fake_store.own("zane@example.com", "paid", "Q1", seats=10, kind="seats", instances=2)
fake_store.lend_elsewhere("Q1", 7)
fake_store.own("boss@example.com", "paid", "Q2", seats=4, kind="seats", instances=1)
fake_store.lend_elsewhere("Q2", 4, llamble="third-llamble")
fake_store.own("yuri@example.com", "paid", "Q9", kind="personal", package="test.none")
for t, e in ((Z, "zane@example.com"), (A, "boss@example.com"), (Y, "yuri@example.com")):
    link_account(t, e)
q1 = lic(Z, "Q1")
assert q1["license_kind"] == "seats" and q1["instances"] == "2" and q1["seats"] == 10 and q1["lent_elsewhere"] and q1["lent"] is None, q1
r = requests.post(B + "/api/games/licenses/Q1", headers=H(Z), json={"action": "offer", "seats": 5})
assert r.status_code == 400 and "3 seats" in r.text, ("seats are a total across Llambles", r.text)
r = requests.post(B + "/api/games/licenses/Q2", headers=H(A), json={"action": "offer"})
assert r.status_code == 400 and "another Llamble" in r.text, ("one Llamble at a time for a 1-Llamble pack", r.text)
assert requests.post(B + "/api/games/licenses/Q9", headers=H(Y), json={"action": "offer"}).status_code == 400, "a personal copy isn't lent"
assert act(Z, "Q1", {"action": "offer", "seats": 3})["lent"] == "offered"
assert fake_store.lends["Q1"][LL] == {"seats": 0, "requested": 3, "status": "pending", "want": None, "state": "pending"}
# the lend waits for this Llamble's approver; the seats aren't here yet
assert seats()["total"] == 0
pend = lic(A, "Q1")
assert pend["lent"] == "offered" and pend["seats_here"] == 3 and pend["owner_name"] == "zane" and pend["status"] == "pending", pend
assert requests.post(B + "/api/games/licenses/Q1", headers=H(W), json={"action": "accept"}).status_code == 403
act(A, "Q1", {"action": "accept"})
assert fake_store.decide_calls[-1] == {"purchase": "Q1", "approve": True}
st = seats()
assert st["total"] == 3 and st["lends"][0]["owner_name"] == "zane" and st["lends"][0]["seats"] == 3, st
assert lic(Z, "Q1")["seats_here"] == 3 and lic(Z, "Q1")["lent"] == "instance"

# ---- reserved seats: only the pack's owner names them, on this Llamble
r = requests.post(B + "/api/games/licenses/Q1", headers=H(A), json={"action": "reserve", "users": ["wren"]})
assert r.status_code == 403 and "owns the seat pack" in r.text, "not even the Master Admin"
assert requests.post(B + "/api/games/licenses/Q1", headers=H(Z), json={"action": "reserve", "users": ["wren", "zane", "xena", "yuri"]}).status_code == 400, "at most the seats lent here"
assert requests.post(B + "/api/games/licenses/Q1", headers=H(Z), json={"action": "reserve", "users": ["nobody"]}).status_code == 400
act(Z, "Q1", {"action": "reserve", "users": ["zane", "wren"], "share_idle": False})
q1 = lic(Z, "Q1")
assert [x["username"] for x in q1["reserved"]] == ["zane", "wren"] and q1["share_idle"] is False, q1
assert lic(A, "Q1")["reserved"] == 2, "others see how many, not who"
st = seats()
assert st["total"] == 1 and st["reserved"] == 2 and st["my_reserved"] is True and seats(X)["my_reserved"] is False, st
# xena takes the one shared seat; yuri waits in line (reserved seats aren't in it)
call(X, {"op": "host", "game": "ttt"}, PP)
XL = ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == XID, "xena's lobby")["lobby"]["id"]
assert call(Y, {"op": "host", "game": "ttt"}, PP)["code"] == "no_seat"
ey.wait(lambda m: m["op"] == "seat" and m["state"] == "waiting", "yuri in line")
call(Y, {"op": "leave"}, PP)
# wren has a seat that's always hers
call(W, {"op": "host", "game": "ttt"}, PP)
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == WID, "wren's lobby")["lobby"]
assert not lob["members"][0]["waiting"] and lob["members"][0]["slot"] == 0
call(W, {"op": "leave"}, PP)

# ---- idle sharing: yuri borrows zane's idle reserved seat; zane gets it back when yuri's
# match ends, never mid-game
act(Z, "Q1", {"action": "reserve", "users": ["zane", "wren"], "share_idle": True})
assert seats()["idle_shared"] == 2
ey.clear()
call(Y, {"op": "host", "game": "ttt"}, PP)
YL = ey.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == YID and not m["lobby"]["members"][0]["waiting"], "yuri on a borrowed seat")["lobby"]["id"]
call(Y, {"op": "add_bot", "slot": 1, "level": 1}, PP)
assert call(Y, {"op": "start"}, PP)["ok"]
ey.wait(lambda m: m["op"] == "start", "yuri's match")
# wren is back on her own reserved seat; zane's own is mid-game (yuri's): he waits
call(W, {"op": "host", "game": "ttt"}, PP)
ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == WID and not m["lobby"]["members"][0]["waiting"], "wren on her seat")
ez.clear()
assert call(Z, {"op": "host", "game": "ttt"}, PP)["code"] == "no_seat", "his seat is mid-game: he waits"
time.sleep(1.5)
lob = ey.last(lambda m: m["op"] == "lobby" and m["lobby"]["id"] == YL)["lobby"]
assert lob["state"] == "playing" and not next(x for x in lob["members"] if x["user"] == YID)["waiting"], "never taken mid-game"
# yuri resigns: the match ends; the seat goes back to zane, yuri goes into line
ey.clear()
call(Y, {"op": "action", "action": {"type": "resign"}}, PP)
ey.wait(lambda m: m["op"] == "notice" and m.get("code") == "seat_ended", "yuri told his borrowed seat ended")
ez.wait(lambda m: m["op"] == "seat" and m["state"] == "offered", "zane's reserved seat is back for him")
call(Z, {"op": "host", "game": "ttt"}, PP)
ez.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == ZID and not m["lobby"]["members"][0]["waiting"], "zane on his seat")
for t in (Y, Z, X, W):
    call(t, {"op": "leave"}, PP)

# ---- moving seats: never seats in use. Down to 2 here: the store asks for 1 back; the 2 left
# still cover xena (on the shared seat) and zane's reserved one, so it's released at once
act(Z, "Q1", {"action": "reserve", "users": ["zane"], "share_idle": False})
call(X, {"op": "host", "game": "ttt"}, PP)
ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == XID and not m["lobby"]["members"][0]["waiting"], "xena on a shared seat")
assert requests.post(B + "/api/games/licenses/Q1", headers=H(Z), json={"action": "seats", "seats": 11}).status_code == 400
assert requests.post(B + "/api/games/licenses/Q1", headers=H(A), json={"action": "seats", "seats": 2}).status_code == 403
act(Z, "Q1", {"action": "seats", "seats": 2})
assert fake_store.lends["Q1"][LL]["want"] == 2
until(lambda: fake_store.lends["Q1"][LL]["seats"] == 2 and fake_store.lends["Q1"][LL]["want"] is None, "released once free")
assert {"purchase": "Q1"} in fake_store.release_calls
assert seats()["total"] == 1 and lic(Z, "Q1")["seats_here"] == 2
# moving seats up again is the store's call (free seats only)
assert requests.post(B + "/api/games/licenses/Q1", headers=H(Z), json={"action": "seats", "seats": 4}).status_code == 400, "7 are at the other Llamble"
call(X, {"op": "leave"}, PP)
# the reservations are trimmed first when the seats go down (the store keeps none)
act(Z, "Q1", {"action": "reserve", "users": ["zane", "wren"]})
fake_store.ask_back("Q1", 1)
until(lambda: fake_store.lends["Q1"][LL]["seats"] == 1, "released")
until(lambda: [x["username"] for x in lic(Z, "Q1")["reserved"]] == ["zane"], "trimmed to the seats")

# ---- personal copies win: someone with their own copy plays on it, never on a reserved seat
fake_store.own("xena@example.com", "paid", "Q8", kind="personal")
link_account(X, "xena@example.com")
r = requests.post(B + "/api/games/licenses/Q1", headers=H(Z), json={"action": "reserve", "users": ["xena"]})
assert r.status_code == 400 and "xena has a personal copy. No need to reserve a seat" in r.text, r.text
# wren is reserved, then gets her own copy: zane (only him) sees a notice with a one-click give-back
act(Z, "Q1", {"action": "reserve", "users": ["wren"]})
fake_store.own("wren@example.com", "paid", "Q6", kind="personal")
link_account(W, "wren@example.com")
res = lic(Z, "Q1")["reserved"]
assert res[0]["has_copy"] and res[0]["notice"] == "wren has a personal copy now; this seat can go back to the shared seats", res
assert lic(A, "Q1")["reserved"] == 1, "nobody else sees anything about her purchases"
# she plays on her copy; her reserved seat stays free
ew.clear()
call(W, {"op": "host", "game": "ttt"}, PP)
ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == WID and not m["lobby"]["members"][0]["waiting"], "wren on her own copy")
st = seats()
assert st["reserved"] == 1 and st["reserved_used"] == 0, ("her reserved seat stays free", st)
call(W, {"op": "leave"}, PP)
act(Z, "Q1", {"action": "unreserve", "users": ["wren"]})
assert lic(Z, "Q1")["reserved"] == [] and seats()["total"] == 1, "the seat is shared again"

# ---- a revoked license: the match on it finishes, then it's released
PR = "test.rev"
m2, fs2 = manifest(PR, paid=True)
fake_store.products["rev"] = {"title": "Rev", "package": PR, "version": "1.0.0", "free": False, "min_seats": 1, "seats": 1, "bytes": b""}
install(m2, fs2)
fake_store.own("boss@example.com", "rev", "R1", seats=2, kind="seats")
ok(requests.post(B + "/api/games/account/refresh", headers=H(A)))
act(A, "R1", {"action": "offer"})
act(A, "R1", {"action": "accept"})
assert seats(pkg=PR)["total"] == 2
ex.clear()
call(X, {"op": "host", "game": "ttt"}, PR)
RL = ex.wait(lambda m: m["op"] == "lobby" and m["lobby"]["package"] == PR, "xena's lobby")["lobby"]["id"]
call(X, {"op": "add_bot", "slot": 1, "level": 1}, PR)
assert call(X, {"op": "start"}, PR)["ok"]
ex.wait(lambda m: m["op"] == "start", "xena's match")
fake_store.revoke("R1")
until(lambda: seats(pkg=PR)["total"] == 0, "no new matches on a revoked license (the next sync)")
assert not lic(A, "R1") or lic(A, "R1").get("revoking"), "gone from the owner's list"
assert call(Y, {"op": "host", "game": "ttt"}, PR)["code"] == "no_seat"
call(Y, {"op": "leave"}, PR)
time.sleep(1.5)
assert "R1" in fake_store.lends and fake_store.lends["R1"].get(LL), "not released while xena plays"
lob = ex.last(lambda m: m["op"] == "lobby" and m["lobby"]["id"] == RL)["lobby"]
assert lob["state"] == "playing" and not lob["members"][0]["waiting"]
ex.clear()
call(X, {"op": "action", "action": {"type": "resign"}}, PR)
ex.wait(lambda m: m["op"] == "notice" and m.get("code") == "seat_ended", "xena's seat ends with the match")
until(lambda: "R1" not in fake_store.lends, "released, and the revoke finished")
assert {"purchase": "R1"} in fake_store.release_calls
call(X, {"op": "leave"}, PR)

# ---- add-ons
PB = "test.base"
mb, fb = manifest(PB, accepts={"kinds": ["pack"], "games": True}, includes=["test.inc"])
install(mb, fb)
install(*addon("test.pack", PB, {"kind": "pack"}))
install(*addon("test.inc", PB, {"kind": "pack"}))
install(*addon("test.extra", PB, {"games": [{"id": "bonus", "name": "Bonus", "slots": {"min": 2, "max": 2}, "bots": {"fill": True, "levels": [1]}, "kids_ok": True, "options": [], "server": "referee"}]}))
install(*addon("test.other", "some.other.game", {"kind": "pack"}))
fake_store.own("wren@example.com", "paid", "AP1", kind="personal", addon_of=PB, package="test.pack")
fake_store.own("boss@example.com", "paid", "AP2", seats=1, kind="seats", addon_of=PB, package="test.pack")
link_account(W, "wren@example.com")
ok(requests.post(B + "/api/games/account/refresh", headers=H(A)))
act(A, "AP2", {"action": "offer"})
act(A, "AP2", {"action": "accept"})
pk = next(p for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"] if p["id"] == PB)
assert not any(p["id"].startswith("test.pack") for p in ok(requests.get(B + "/api/games", headers=H(W)))["packages"]), "add-ons show inside their base"
ad = {a["id"]: a for a in pk["addons"]}
assert set(ad) == {"test.pack", "test.inc", "test.extra"}, ad
assert ad["test.inc"]["included"] and ad["test.pack"]["mine"] and ad["test.pack"]["pool"] == 1 and ad["test.extra"]["kind"] == "games", ad
assert any(g["id"] == "bonus" and g["addon"] == "test.extra" for g in pk["games"]), "a game add-on's game is in the list"
assert lic(W, "AP1")["addon_of"] == PB
# wren hosts: the included add-on starts on
ew.clear()
call(W, {"op": "host", "game": "ttt"}, PB)
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["package"] == PB, "base lobby")["lobby"]
WL = lob["id"]
la = {a["id"]: a for a in lob["addons"]}
assert la["test.inc"]["on"] and not la["test.pack"]["on"] and "test.other" not in la, la
assert call(W, {"op": "set_addon", "id": "test.other", "on": True}, PB)["code"] == "no_addon"
call(X, {"op": "join", "id": WL}, PB)
assert call(X, {"op": "set_addon", "id": "test.pack", "on": True}, PB)["code"] == "not_host"
assert call(W, {"op": "set_addon", "id": "test.pack", "on": True}, PB)["ok"]
lob = ew.wait(lambda m: m["op"] == "lobby" and any(a["id"] == "test.pack" and a["on"] for a in m["lobby"]["addons"]) and len(m["lobby"]["members"]) == 2, "pack on")["lobby"]
pa = next(a for a in lob["addons"] if a["id"] == "test.pack")
assert pa["need"] == 1 and pa["pool_free"] == 1 and pa["ready"] and pa["owners"] == [WID], pa
call(X, {"op": "ready", "on": True}, PB)
ex.clear()
assert call(W, {"op": "start"}, PB)["ok"]
stt = ex.wait(lambda m: m["op"] == "start", "start")
assert sorted(stt["addons"]) == ["test.inc", "test.pack"], stt
v = ex.wait(lambda m: m["op"] == "view", "view")
assert sorted(v["view"]["state"]["addons"]) == ["test.inc", "test.pack"], ("the referee got the add-ons", v)
# another match can't have the pack while the pool's one seat is in use
call(Y, {"op": "host", "game": "ttt"}, PB)
call(Z, {"op": "join", "id": ey.wait(lambda m: m["op"] == "lobby" and m["lobby"]["host"] == YID and m["lobby"]["package"] == PB, "yuri's lobby")["lobby"]["id"]}, PB)
call(Y, {"op": "set_addon", "id": "test.pack", "on": True}, PB)
call(Z, {"op": "ready", "on": True}, PB)
r = call(Y, {"op": "start"}, PB)
assert r["code"] == "addon_seats" and "2 more" in r["message"], r
# add-on files: only for people covered (or in a lobby with it on)
for t, code in ((W, 200), (X, 200), (A, 404)):
    base = ok(requests.post(f"{B}/api/games/play/{PB}", headers=H(t), json={}))["base"]
    assert requests.get(B + base + "addons/test.pack/client/web/pack.json").status_code == code, t
base = ok(requests.post(f"{B}/api/games/play/{PB}", headers=H(A), json={}))["base"]
assert requests.get(B + base + "addons/test.inc/client/web/pack.json").status_code == 200, "included: everyone"
# the match ends: its pool seat goes back (yuri still needs 2, zane and him)
call(W, {"op": "action", "action": {"type": "resign"}}, PB)
time.sleep(0.6)
fake_store.own("zane@example.com", "paid", "AP3", kind="personal", addon_of=PB, package="test.pack")
ok(requests.post(B + "/api/games/account/refresh", headers=H(Z)))
assert call(Y, {"op": "start"}, PB)["ok"], "zane owns it, yuri takes the pool's seat"
for t in (W, X, Y, Z):
    call(t, {"op": "leave"}, PB)
# a game an add-on brings: its lobby has that add-on on; nobody here covered: refused
ew.clear()
call(W, {"op": "host", "game": "bonus"}, PB)
lob = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["game"] == "bonus", "bonus lobby")["lobby"]
assert next(a for a in lob["addons"] if a["id"] == "test.extra")["on"]
assert call(W, {"op": "set_addon", "id": "test.extra", "on": False}, PB)["code"] == "addon_game"
call(W, {"op": "add_bot", "slot": 1, "level": 1}, PB)
assert call(W, {"op": "start"}, PB)["code"] == "addon_seats"
print("licenses ok")
