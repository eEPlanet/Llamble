# Party pages (server): the party's picture and who may see it, quick dial hiding a party,
# sign-up links for several people with a party and a server, the 10-waiting rule, cancelling.
import base64, json, sys, time
import requests, websocket

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
n = 0


def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300])
    return r.json() if r.text else None


def check(cond, what):
    global n
    assert cond, what
    n += 1


def refused(r, part=""):
    check(r.status_code >= 400 and part in r.text, (r.status_code, r.text[:300], part))


s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "display_name": "Boss", "server_name": "Home"}))
BOSS, G = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{G}/invites", headers=H(BOSS), json={"max_uses": 5}))["code"]
reg = lambda code, u: requests.post(B + "/api/auth/register", json={"invite": code, "username": u, "display_name": u.title(), "password": "pass-word-123"})
join = lambda code, u: ok(reg(code, u))["token"]
SAM, RIA = join(inv, "sam"), join(inv, "ria")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
sam, ria = me(SAM), me(RIA)

# ---- the picture
P = ok(requests.post(B + "/api/parties", headers=H(SAM), json={"name": "Crew", "user_ids": [ria]}))["id"]
png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhWpU+QAAAABJRU5ErkJggg==")
up = lambda t, name, data, mime: ok(requests.post(B + "/api/files", headers=H(t), files={"file": (name, data, mime)}))["id"]
pic, doc = up(SAM, "us.png", png, "image/png"), up(SAM, "n.txt", b"hi", "text/plain")
patch = lambda t, body: requests.patch(f"{B}/api/parties/{P}", headers=H(t), json=body)
refused(patch(RIA, {"icon_file_id": pic}), "leader")
refused(patch(SAM, {"icon_file_id": doc}), "picture")
refused(patch(SAM, {"icon_file_id": up(RIA, "r.png", png, "image/png")}), "picture")
refused(patch(SAM, {"name": "  "}), "name")
check(ok(patch(SAM, {"icon_file_id": pic}))["icon_file_id"] == pic, "set")
check(ok(patch(SAM, {"name": "The Crew"}))["icon_file_id"] == pic, "a rename leaves the picture")
see = lambda t: requests.get(f"{B}/api/files/{pic}", headers=H(t)).status_code
check(see(RIA) == 200, "a member sees it")
kim_code = ok(requests.post(B + "/api/invites/llamble", headers=H(BOSS), json={}))["code"]
KIM = join(kim_code, "kim")
check(see(KIM) in (403, 404), ("not in the party", see(KIM)))
time.sleep(2.5)  # (the janitor runs every second here)
check(see(RIA) == 200, "the janitor keeps a party's picture")
check(ok(patch(SAM, {"icon_file_id": None}))["icon_file_id"] is None, "taken off")

# ---- quick dial: parties are on it until you take them off
dial = lambda t: {d["id"]: d for d in ok(requests.get(B + "/api/talk", headers=H(t)))["dial"]}
put = lambda t, x, body: ok(requests.put(f"{B}/api/talk/dial/{x}", headers=H(t), json=body))
ok(requests.post(f"{B}/api/talk/dial/{P}/used", headers=H(RIA)))
check(dial(RIA)[P]["off"] is False, "using it doesn't hide it")
put(RIA, P, {"on": False})
check(dial(RIA)[P]["off"] is True and (P not in dial(SAM) or not dial(SAM)[P]["off"]), "only mine")
put(RIA, P, {"on": True})
check(dial(RIA)[P]["off"] is False, "back")

# ---- links for several people, with a party and a server
link = lambda t, body: requests.post(B + "/api/invites/llamble", headers=H(t), json=body)
mine = lambda t: ok(requests.get(B + "/api/invites/llamble", headers=H(t)))
refused(link(SAM, {"people": 11}), "waiting")
refused(link(SAM, {"people": 25}), "1 to 24")
refused(link(SAM, {"people": 2, "party": "  "}), "name")
refused(link(SAM, {"server": {"name": "Nope"}}))  # members can't make servers by default
check(mine(SAM) == [], "a refusal makes nothing")
a = ok(link(SAM, {"people": 3, "party": "Cousins", "add_friend": True}))
C = a["made"]["party"]["id"]
check(a["max_uses"] == 3 and mine(SAM)[0]["party"] == "Cousins", a)
refused(link(SAM, {"people": 8}), "room for 7")
check(ok(requests.get(f"{B}/api/parties/{C}/invites", headers=H(SAM)))[0]["code"] == a["code"], "the party's link")
refused(requests.get(f"{B}/api/parties/{C}/invites", headers=H(RIA)))
u1, u2 = join(a["code"], "ana"), join(a["code"], "ben")
party = lambda t, pid: next((d for d in ready(t) if d["id"] == pid), None)


def ready(t, key="dms"):
    w = websocket.create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t, timeout=10)
    try:
        while True:
            m = json.loads(w.recv())
            if m.get("t") == "READY":
                return m["d"][key]
    finally:
        w.close()


check(len(party(SAM, C)["recipients"]) == 3 and party(u2, C), "both joiners are in the party")
check(mine(SAM)[0]["uses"] == 2, "counted")
check(any(f["user"]["id"] == me(u1) for f in ok(requests.get(B + "/api/friends", headers=H(SAM)))), "friends")
# cancel: someone else can't, its maker can
refused(requests.delete(f"{B}/api/invites/{a['code']}", headers=H(RIA)))
ok(requests.delete(f"{B}/api/invites/{a['code']}", headers=H(SAM)))
refused(reg(a["code"], "cat"), "invite")
check(mine(SAM) == [], "gone")

# a new server and a party, by an admin; more than 10 is fine
b = ok(link(BOSS, {"people": 15, "party": "Big", "server": {"name": "Fri", "spaces": [{"kind": "text", "name": "general"}]}}))
x = join(b["code"], "dee")
check([(g.get("guild") or g).get("name") for g in ready(x, "guilds")] == ["Fri"], "in the server")
check(party(x, b["made"]["party"]["id"]), "and the party")
row = mine(BOSS)[0]
check(row["server"] == "Fri" and row["party"] == "Big" and row["uses"] == 1, row)
# deleting the party leaves the link working
ok(requests.delete(f"{B}/api/parties/{b['made']['party']['id']}", headers=H(BOSS)))
join(b["code"], "eve")

# a restricted link says which party it made
opt = ok(requests.get(B + "/api/admin/restrict", headers=H(BOSS)))
r = ok(requests.post(B + "/api/admin/restrict/invites", headers=H(BOSS), json={"limits": opt["sets"][1]["limits"], "people": 2, "party": "Kids"}))
got = ok(requests.get(f"{B}/api/parties/{r['made']['party']['id']}/invites", headers=H(BOSS)))
check(got[0]["code"] == r["code"] and got[0]["restricted"], got)
print(f"ALL {n} CHECKS PASSED")
