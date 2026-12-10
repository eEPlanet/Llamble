# What a space type shows live (server/src/town.rs): who's walking around in a space (gateway op
# `town`: enter, pos, leave; events TOWN_PEOPLE, TOWN_JOINED, TOWN_MOVES, TOWN_LEFT), with blocks,
# copies and clamped positions, and the space's switches (buildings on or off, spaces hidden).
# Args: base_url
import requests, sys, os, json, time, threading
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fake_store
from websocket import create_connection

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:400])
    return r.json() if r.text else None


BUILDINGS = [{"id": "hall", "name": "Town Hall", "shows": ["text"], "default": True}, {"id": "library", "name": "Library", "shows": ["forum"], "default": True},
             {"id": "park", "name": "Park", "shows": [], "default": False}]
MAN = {"id": "test.town", "type": "space", "name": "Test Town", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "rating": "e", "license": "free",
       "space": {"kind": "town_square", "name": "Town Square", "protocol": "llamble-town-square/1", "one_per_server": True, "buildings": BUILDINGS, "capacity": 2},
       "client": {"web": "client/web/index.html"}}

s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 20}))["code"]
reg = lambda n, d: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "display_name": d, "password": "pass-word-123"}))
d, g = reg("dad", "Dad"), reg("grandma", "Grandma")
DAD, GMA = d["token"], g["token"]
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
mom_id, dad_id, gma_id = uid(MOM), uid(DAD), uid(GMA)

store = fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text
fake_store.add("test-town", "Test Town", MAN, {"client/web/index.html": b"<!doctype html>"})
fake_store.products["test-town"]["kind"] = "space"
ok(requests.post(B + "/api/games/store/install", headers=H(MOM), json={"slug": "test-town"}))
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{gid}", headers=H(MOM)))["state"] == "approved"
town = ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "Town", "kind": "space_type", "app_id": "test.town"}))["id"]
chat = ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "chat", "kind": "text"}))["id"]

# ---- the switches: the space type's buildings with their defaults, then what was changed
o = ok(requests.get(f"{B}/api/channels/{town}/space-type", headers=H(DAD)))
assert o["ok"] and o["capacity"] == 2 and [b["id"] for b in o["buildings"]] == ["hall", "library", "park"], o
assert o["settings"] == {"buildings": {"hall": True, "library": True, "park": False}, "hidden": []} and o["can_manage"] is False, o
assert ok(requests.get(f"{B}/api/channels/{town}/space-type", headers=H(MOM)))["can_manage"] is True
assert requests.put(f"{B}/api/channels/{town}/space-type/settings", headers=H(DAD), json={"buildings": {"hall": False}}).status_code == 403, "members can't switch buildings"
assert requests.put(f"{B}/api/channels/{chat}/space-type/settings", headers=H(MOM), json={"buildings": {"hall": False}}).status_code == 404, "only a space of a space type"


class Gw:
    def __init__(self, tok):
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + tok)
        assert json.loads(self.ws.recv())["t"] == "READY"
        self.evs = []
        threading.Thread(target=self.rd, daemon=True).start()

    def rd(self):
        while True:
            try: m = json.loads(self.ws.recv())
            except Exception: return
            if m.get("t", "").startswith(("TOWN_", "SPACE_SETTINGS")): self.evs.append((m["t"], m["d"]))

    def send(self, **m): self.ws.send(json.dumps({"op": "town", **m}))

    def wait(self, t, pred=lambda d: True, secs=3):
        end = time.time() + secs
        while time.time() < end:
            for e in self.evs:
                if e[0] == t and pred(e[1]): return e[1]
            time.sleep(0.03)
        raise AssertionError((t, self.evs))

    def none(self, t, pred=lambda d: True, secs=0.6):
        time.sleep(secs)
        assert not [e for e in self.evs if e[0] == t and pred(e[1])], (t, self.evs)

    def clear(self): self.evs.clear()


mom, dad, gma = Gw(MOM), Gw(DAD), Gw(GMA)
r = ok(requests.put(f"{B}/api/channels/{town}/space-type/settings", headers=H(MOM), json={"buildings": {"library": False, "nope": True}, "hidden": [chat, chat, "not-a-space"]}))
assert r["buildings"] == {"hall": True, "library": False, "park": False} and r["hidden"] == [chat], r
assert dad.wait("SPACE_SETTINGS_UPDATE")["hidden"] == [chat], "everyone in the server gets the change live"
assert ok(requests.get(f"{B}/api/channels/{town}/space-type", headers=H(DAD)))["settings"] == {"buildings": r["buildings"], "hidden": [chat]}
# one switch at a time keeps the rest
r = ok(requests.put(f"{B}/api/channels/{town}/space-type/settings", headers=H(MOM), json={"buildings": {"park": True}}))
assert r["buildings"] == {"hall": True, "library": False, "park": True} and r["hidden"] == [chat], r

# ---- people: Mom walks in alone, then Dad
mom.send(do="enter", space=town)
p = mom.wait("TOWN_PEOPLE")
assert p["space"] == town and p["people"] == [] and p["copy"] == 1 and p["capacity"] == 2, p
dad.send(do="enter", space=town)
p = dad.wait("TOWN_PEOPLE")
assert [x["user"] for x in p["people"]] == [mom_id] and p["people"][0]["name"] == "Mom" and p["people"][0]["look"]["color"].startswith("#"), p
j = mom.wait("TOWN_JOINED")
assert j["person"]["user"] == dad_id and j["person"]["name"] == "Dad", j
# not a space of a space type, or one you can't see: nothing
gma.send(do="enter", space=chat)
gma.none("TOWN_PEOPLE")

# ---- moving: passed on to the others (not back to you), clamped
dad.send(do="pos", x=3.14159, y=0.1, z=-2, yaw=1.5, moving=True)
mv = mom.wait("TOWN_MOVES")
assert mv["space"] == town and mv["moves"] == [{"user": dad_id, "x": 3.14, "y": 0.1, "z": -2.0, "yaw": 1.5, "moving": True}], mv
dad.none("TOWN_MOVES")
mom.clear(); time.sleep(0.15)
dad.send(do="pos", x=1e12, y="up", z=-1e12, yaw=0, moving=False)
mv = mom.wait("TOWN_MOVES")["moves"][0]
assert mv["x"] == 500.0 and mv["z"] == -500.0 and mv["y"] == 0.0 and mv["moving"] is False, mv
# a flood is rate-limited: far fewer positions passed on than sent
mom.clear(); time.sleep(0.15)
for i in range(200): dad.send(do="pos", x=i * 0.1, y=0, z=0, yaw=0, moving=True)
time.sleep(0.6)
n = sum(len(e[1]["moves"]) for e in mom.evs if e[0] == "TOWN_MOVES")
assert 1 <= n <= 12, n

# ---- the copy is full (capacity 2): Grandma is in the next one, and sees nobody from the first
gma.send(do="enter", space=town)
p = gma.wait("TOWN_PEOPLE")
assert p["copy"] == 2 and p["people"] == [], p
mom.none("TOWN_JOINED", lambda d: d["person"]["user"] == gma_id)
mom.clear(); time.sleep(0.15)
gma.send(do="pos", x=1, y=0, z=1, yaw=0, moving=True)
mom.none("TOWN_MOVES")

# ---- leaving: said or by closing the app; the next person takes the free place in copy 1
dad.send(do="leave")
assert mom.wait("TOWN_LEFT")["user"] == dad_id
gma.send(do="enter", space=town)   # (walks in again)
time.sleep(0.3); gma.clear()
gma.send(do="leave"); time.sleep(0.2)
gma.send(do="enter", space=town)
p = gma.wait("TOWN_PEOPLE")
assert p["copy"] == 1 and [x["user"] for x in p["people"]] == [mom_id], p
assert mom.wait("TOWN_JOINED", lambda d: d["person"]["user"] == gma_id)
mom.clear()
gma.ws.close()
assert mom.wait("TOWN_LEFT", lambda d: d["user"] == gma_id), "closing the app leaves the space"

# ---- a block either way: neither sees the other, from that moment and for whoever comes in later
dad.clear(); mom.clear()
dad.send(do="enter", space=town)
dad.wait("TOWN_PEOPLE"); mom.wait("TOWN_JOINED")
dad.clear(); mom.clear()
ok(requests.put(f"{B}/api/blocks/{mom_id}", headers=H(DAD)))
assert mom.wait("TOWN_LEFT")["user"] == dad_id and dad.wait("TOWN_LEFT")["user"] == mom_id
mom.clear(); time.sleep(0.15)
dad.send(do="pos", x=5, y=0, z=5, yaw=0, moving=True)
mom.none("TOWN_MOVES")
dad.send(do="leave"); mom.none("TOWN_LEFT", lambda d: d["user"] == dad_id, 0.4)
dad.clear(); mom.clear()
dad.send(do="enter", space=town)
assert dad.wait("TOWN_PEOPLE")["people"] == [], "the person you blocked isn't there for you"
mom.none("TOWN_JOINED")

# ---- the space is deleted: its switches go with it
ok(requests.delete(f"{B}/api/channels/{town}", headers=H(MOM)))
town2 = ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": "Town", "kind": "space_type", "app_id": "test.town"}))["id"]
assert ok(requests.get(f"{B}/api/channels/{town2}/space-type", headers=H(MOM)))["settings"] == {"buildings": {"hall": True, "library": True, "park": False}, "hidden": []}
print("TOWN OK")
