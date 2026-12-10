# Space types (server/src/spaces.rs): a store add-on that shows a server in its own way.
# Added to the Llamble from the store, never a game; a server asks, an approver approves every
# install; "Add a Space" then takes it; the space opens its web build; taking it off a server or
# off the Llamble deletes nothing in the server. Args: base_url
import requests, sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:400])
    return r.json() if r.text else None


def manifest(pid="test.town", version="1.0.0", **space):
    sp = {"kind": "town_square", "name": "Town Square", "blurb": "A town you walk around.", "protocol": "llamble-town-square/1", "one_per_server": True, "admin_only_install": True}
    sp.update(space)
    return {"id": pid, "type": "space", "space": sp, "name": "Test Town", "studio": "Test", "publisher": "Test", "version": version, "protocol": 1, "rating": "e", "license": "free",
            "client": {"web": "client/web/index.html"}}


FILES = {"client/web/index.html": b"<!doctype html><title>town</title>", "client/web/town.wasm": b"\0asm", "secret/notes.txt": b"not for the frame"}

s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 20}))["code"]
reg = lambda n, d: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "display_name": d, "password": "pass-word-123"}))["token"]
DAD, GMA = reg("dad", "Dad"), reg("grandma", "Grandma")
# Dad runs his own server; Grandma is only a member of it
ok(requests.put(B + "/api/admin/settings", headers=H(MOM), json={"guild_create": "all"}))
dg = ok(requests.post(B + "/api/guilds", headers=H(DAD), json={"name": "Dad's place"}))["guild"]["id"]
dinv = ok(requests.post(f"{B}/api/guilds/{dg}/invites", headers=H(DAD), json={"max_uses": 5}))["code"]
r = requests.post(f"{B}/api/invites/{dinv}/accept", headers=H(GMA))
if r.status_code >= 300: r = requests.post(f"{B}/api/invites/{dinv}", headers=H(GMA))
assert r.status_code < 300, ("grandma joins dad's server", r.status_code, r.text[:200])

store = fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text
fake_store.add("test-town", "Test Town", manifest(), FILES)
fake_store.products["test-town"]["kind"] = "space"
fake_store.add("some-game", "Some Game", {"id": "test.game", "name": "Some Game", "version": "1.0.0", "publisher": "Test", "license": "free", "client": {"web": "client/web/index.html"},
                                          "games": [{"id": "g", "name": "G", "players": {"min": 1, "max": 2}}]}, {"client/web/index.html": b"<!doctype html>"})

# ---- the store's space types: its own list, never in Get games
shop = ok(requests.get(B + "/api/space-types/store", headers=H(MOM)))
assert [i["slug"] for i in shop["items"]] == ["test-town"] and not shop["items"][0]["installed"], shop
assert "test-town" not in [i["slug"] for i in ok(requests.get(B + "/api/games/store", headers=H(MOM)))["items"]]
assert ok(requests.get(B + "/api/space-types", headers=H(MOM)))["types"] == []

# ---- adding it to the Llamble: the people who manage add-ons, not a member
r = requests.post(B + "/api/games/store/install", headers=H(DAD), json={"slug": "test-town"})
assert r.status_code == 403, r.status_code
info = ok(requests.post(B + "/api/games/store/install", headers=H(MOM), json={"slug": "test-town"}))
assert info["kind"] == "space" and info["id"] == "test.town", info
T = ok(requests.get(B + "/api/space-types", headers=H(DAD)))
t = T["types"][0]
assert t["id"] == "test.town" and t["space_name"] == "Town Square" and t["one_per_server"] and t["free"] and t["web"] and t["seats"] == {"lent": None, "used": 0}, t
assert not T["manager"] and not T["approver"]
assert ok(requests.get(B + "/api/space-types/store", headers=H(MOM)))["items"][0]["installed"]
# never a game: not in the games list, can't be opened as one
assert "test.town" not in [p["id"] for p in ok(requests.get(B + "/api/games", headers=H(MOM)))["packages"]]
assert requests.post(B + "/api/games/play/test.town", headers=H(MOM)).status_code == 400
print("added from the store; its own list; never a game")

# ---- not on a server yet: "Add a Space" refuses it
r = requests.post(f"{B}/api/guilds/{dg}/channels", headers=H(DAD), json={"name": "Town", "kind": "space_type", "app_id": "test.town"})
assert r.status_code == 403 and "Server Settings" in r.text, (r.status_code, r.text)

# ---- asking: the people who run the server (Grandma doesn't); it waits for an approver
assert requests.post(f"{B}/api/space-types/test.town/servers/{dg}", headers=H(GMA)).status_code == 403
assert requests.post(f"{B}/api/space-types/nope/servers/{dg}", headers=H(DAD)).status_code == 400
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{dg}", headers=H(DAD)))["state"] == "pending"
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{dg}", headers=H(DAD)))["state"] == "pending"
sv = ok(requests.get(f"{B}/api/space-types?guild={dg}", headers=H(DAD)))["types"][0]["server"]
assert sv == {"state": "pending", "can_ask": True, "spaces": 0}, sv
assert ok(requests.get(f"{B}/api/space-types?guild={dg}", headers=H(GMA)))["types"][0]["server"]["can_ask"] is False
assert requests.get(f"{B}/api/space-types?guild={dg}", headers=H(MOM)).status_code in (403, 404), "not a member of Dad's server"
assert requests.get(B + "/api/space-types/requests", headers=H(DAD)).status_code == 403
q = ok(requests.get(B + "/api/space-types/requests", headers=H(MOM)))["requests"]
assert len(q) == 1 and q[0]["package"] == "test.town" and q[0]["guild_id"] == dg and q[0]["guild"] == "Dad's place" and q[0]["by_name"] == "Dad", q
assert requests.post(f"{B}/api/space-types/test.town/servers/{dg}/decide", headers=H(DAD), json={"approve": True}).status_code == 403
r = requests.post(f"{B}/api/guilds/{dg}/channels", headers=H(DAD), json={"name": "Town", "kind": "space_type", "app_id": "test.town"})
assert r.status_code == 403, "still waiting"

# ---- declined, asked again, approved
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{dg}/decide", headers=H(MOM), json={"approve": False}))["state"] == "declined"
assert requests.post(f"{B}/api/space-types/test.town/servers/{dg}/decide", headers=H(MOM), json={"approve": True}).status_code == 400, "nothing waiting"
assert ok(requests.get(f"{B}/api/space-types?guild={dg}", headers=H(DAD)))["types"][0]["server"]["state"] == "declined"
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{dg}", headers=H(DAD)))["state"] == "pending"
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{dg}/decide", headers=H(MOM), json={"approve": True}))["state"] == "approved"
assert ok(requests.get(B + "/api/space-types/requests", headers=H(MOM)))["requests"] == []
assert ok(requests.get(B + "/api/space-types", headers=H(MOM)))["types"][0]["seats"]["used"] == 1
# an approver asking for their own server: asking is approving
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{gid}", headers=H(MOM)))["state"] == "approved"
print("ask, wait, decline, ask again, approve; an approver's own ask is approved")

# ---- "Add a Space": the space, one per server
ch = ok(requests.post(f"{B}/api/guilds/{dg}/channels", headers=H(DAD), json={"name": "Town", "kind": "space_type", "app_id": "test.town"}))
assert ch["kind"] == "space_type" and ch["app_id"] == "test.town", ch
r = requests.post(f"{B}/api/guilds/{dg}/channels", headers=H(DAD), json={"name": "Town 2", "kind": "space_type", "app_id": "test.town"})
assert r.status_code == 400 and "already" in r.text, r.text
assert ok(requests.get(f"{B}/api/space-types?guild={dg}", headers=H(DAD)))["types"][0]["server"]["spaces"] == 1

# ---- opening it: members of the server get its web build (only its web files); others nothing
o = ok(requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(GMA)))
assert o["ok"] and o["kind"] == "town_square" and o["protocol"] == "llamble-town-square/1" and o["guild"] == dg and o["space"] == ch["id"] and o["url"].endswith("/client/web/index.html"), o
assert requests.get(B + o["url"]).text.startswith("<!doctype html><title>town")
base = o["url"].rsplit("client/web/index.html", 1)[0]
assert requests.get(B + base + "client/web/town.wasm").status_code == 200
assert requests.get(B + base + "secret/notes.txt").status_code == 404
assert requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(MOM)).status_code in (403, 404)
tc = ok(requests.post(f"{B}/api/guilds/{dg}/channels", headers=H(DAD), json={"name": "chat", "kind": "text"}))
assert requests.get(f"{B}/api/channels/{tc['id']}/space-type", headers=H(DAD)).status_code == 404
print("Add a Space, one per server; the space opens its web build for the server's members only")

# ---- an update from the store: the space opens the new version
fake_store.add("test-town", "Test Town", manifest(version="1.1.0"), FILES)
fake_store.products["test-town"]["kind"] = "space"
ok(requests.post(B + "/api/games/store/install", headers=H(MOM), json={"slug": "test-town"}))
assert ok(requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(DAD)))["version"] == "1.1.0"
assert ok(requests.get(f"{B}/api/space-types?guild={dg}", headers=H(DAD)))["types"][0]["server"]["state"] == "approved", "an update keeps the installs"

# ---- taken off the server: the space stays and says what it needs; asked for again it's back
assert requests.delete(f"{B}/api/space-types/test.town/servers/{dg}", headers=H(GMA)).status_code == 403
ok(requests.delete(f"{B}/api/space-types/test.town/servers/{dg}", headers=H(DAD)))
o = ok(requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(DAD)))
assert o["ok"] is False and o["missing"] == "server" and o["can_ask"] and o["name"] == "Test Town", o
assert ok(requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(GMA)))["can_ask"] is False
chans = lambda t: [c["id"] for c in ok(requests.get(f"{B}/api/guilds/{dg}/channels", headers=H(t)))] if requests.get(f"{B}/api/guilds/{dg}/channels", headers=H(t)).status_code == 200 else None
got = chans(DAD)
assert got is None or (ch["id"] in got and tc["id"] in got), "nothing in the server is deleted"
assert ok(requests.get(B + "/api/space-types", headers=H(MOM)))["types"][0]["seats"]["used"] == 1, "the seat is back (Mom's server still has one)"
assert ok(requests.post(f"{B}/api/space-types/test.town/servers/{dg}", headers=H(DAD)))["state"] == "pending"
ok(requests.post(f"{B}/api/space-types/test.town/servers/{dg}/decide", headers=H(MOM), json={"approve": True}))
assert ok(requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(DAD)))["ok"]

# ---- taken off the Llamble: managers only; spaces stay; it's back when added again
assert requests.delete(B + "/api/space-types/test.town", headers=H(DAD)).status_code == 403
assert requests.delete(B + "/api/space-types/test.game", headers=H(MOM)).status_code == 404, "not a space type"
ok(requests.delete(B + "/api/space-types/test.town", headers=H(MOM)))
assert ok(requests.get(B + "/api/space-types", headers=H(MOM)))["types"] == []
o = ok(requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(DAD)))
assert o == {"ok": False, "missing": "llamble", "package": "test.town"}, o
assert requests.get(B + base + "client/web/index.html").status_code == 404, "its files are gone"
ok(requests.post(B + "/api/games/store/install", headers=H(MOM), json={"slug": "test-town"}))
o = ok(requests.get(f"{B}/api/channels/{ch['id']}/space-type", headers=H(DAD)))
assert o["ok"] is False and o["missing"] == "server", "added again: every server asks again"
print("updates keep installs; taking it off a server or the Llamble deletes nothing in the server")
print("ALL SPACE TYPE TESTS PASSED")
