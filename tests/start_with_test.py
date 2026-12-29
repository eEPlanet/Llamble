# "Start with" when making a server: POST /api/guilds takes the spaces it starts with (chat,
# voice, watch, show, forum, games, apps); left out, it's a chat and a voice room; one that
# can't be made refuses the whole server, so half a server is never left behind. With "ui" as
# the second argument, Create a server's tiles too, in a browser (needs LLAMBLE_WEB_DIR), with
# store add-ons (space types): an approver's comes along, anyone else's is asked for.
# Needs LLAMBLE_STORE_URL. Args: base_url [ui]
import hashlib, io, json, os, sys, zipfile
import requests
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fake_store

B = sys.argv[1]
DIR = os.path.dirname(os.path.abspath(__file__))
H = lambda t: {"Authorization": "Bearer " + t}
WEB = {"client/web/index.html": b"<!doctype html><title>x</title><h1>Test</h1>"}


def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None


def app_package(pid, name):
    files = {"server/linux/notes": open(os.path.join(DIR, "fake_app.py"), "rb").read(), **WEB}
    m = {"id": pid, "kind": "app", "name": name, "version": "1.0.0", "protocol": "llamble-app/1", "studio": "Test", "publisher": "Test",
         "category": "family", "rating": "e", "surfaces": ["library", "space"], "permissions": [],
         "storage": [{"kind": "notes", "name": "Notes", "personal": False, "keep": "forever"}],
         "client": {"web": "client/web/index.html"}, "server": {"builds": {"linux-x64": "server/linux/notes"}, "needs": {"ram_mb": 64, "disk_mb": 10}}}
    m["files"] = {n: {"sha256": hashlib.sha256(d).hexdigest(), "size": len(d)} for n, d in files.items()}
    m["client_builds"] = fake_store.client_builds(m.get("client"), m["files"])
    m.update({"encrypted": False, "format": "llapp/1", "signed_by": "store"})
    mb = json.dumps(m).encode(); buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("llamble-app.json", mb); z.writestr("llamble-app.sig", fake_store.KEY.sign(mb).hex())
        for n, d in files.items():
            z.writestr("files/" + n, d)
    return buf.getvalue()


s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM = s["token"]
inv = ok(requests.post(f"{B}/api/guilds/{s['guild_id']}/invites", headers=H(MOM), json={"max_uses": 5}))["code"]
DAD = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "dad", "display_name": "Dad", "password": "pass-word-123"}))["token"]
ok(requests.put(B + "/api/admin/settings", headers=H(MOM), json={"guild_create": "all"}))
fake_store.start(8188)
assert "Linked" in requests.get(ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]).text
for pid, name in (("test.chess", "Chess"), ("test.golf", "Golf")):
    slug = pid.replace(".", "-")
    fake_store.add(slug, name, {"id": pid, "name": name, "version": "1.0.0", "publisher": "Test", "license": "free", "client": {"web": "client/web/index.html"},
                                "games": [{"id": "g", "name": name, "slots": {"min": 1, "max": 2}}]}, WEB)
    ok(requests.post(B + "/api/games/store/install", headers=H(MOM), json={"slug": slug}))
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=app_package("test.gifts", "Gifts")))
fake_store.add("test-town", "Test Town", {"id": "test.town", "type": "space", "name": "Test Town", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "rating": "e",
                                          "license": "free", "client": {"web": "client/web/index.html"},
                                          "space": {"kind": "town_square", "name": "Town Square", "blurb": "A town you walk around", "protocol": "llamble-town-square/1", "one_per_server": True}}, WEB)
fake_store.products["test-town"]["kind"] = "space"
ok(requests.post(B + "/api/games/store/install", headers=H(MOM), json={"slug": "test-town"}))

make = lambda t, **x: requests.post(B + "/api/guilds", headers=H(t), json={"name": "New", **x})
shape = lambda g: [(c["kind"], c["name"]) for c in g["channels"]]

# ---- left out: as before
assert sorted(shape(ok(make(DAD)))) == [("text", "general"), ("voice", "General")]
# ---- the picked ones, in order, each with what it needs
g = ok(make(DAD, spaces=[{"kind": "forum", "name": "Forum"}, {"kind": "watch", "name": "Watch Party"}, {"kind": "stage", "name": "Show"}, {"kind": "text", "name": "Family Chat"},
                         {"kind": "game", "name": "Chess", "app_id": "test.chess", "game": "g"}, {"kind": "app", "name": "Gifts", "app_id": "test.gifts"}]))
assert shape(g) == [("forum", "Forum"), ("watch", "Watch Party"), ("stage", "Show"), ("text", "family-chat"), ("game", "Chess"), ("app", "Gifts")], shape(g)
c = {x["kind"]: x for x in g["channels"]}
assert c["game"]["app_id"] == "test.chess" and c["game"]["game"] == "g" and c["app"]["app_id"] == "test.gifts", c
# a space added later still lands after them
later = ok(requests.post(f"{B}/api/guilds/{g['guild']['id']}/channels", headers=H(DAD), json={"name": "later", "kind": "text"}))
assert later["position"] == 6, later
# ---- none at all is fine
assert shape(ok(make(DAD, spaces=[]))) == []
# ---- one that can't be made: no server at all
from websocket import create_connection
def count():
    ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + DAD); d = json.loads(ws.recv()); ws.close()
    return len(d["d"]["guilds"])
n = count()
ONE = {"kind": "text", "name": "a"}
for bad in ({"kind": "game", "name": "X", "app_id": "test.nope"}, {"kind": "game", "name": "X", "app_id": "test.chess", "game": "nope"}, {"kind": "app", "name": "X", "app_id": "test.nope"},
            {"kind": "app", "name": "X"}, {"kind": "category", "name": "X"}, {"kind": "space_type", "name": "X", "app_id": "test.town"}, {"kind": "text", "name": "  "}):
    r = make(DAD, spaces=[ONE, bad]); assert r.status_code == 400, (bad, r.status_code, r.text)
assert make(DAD, spaces=[{"kind": "app", "name": "G", "app_id": "test.gifts"}] * 2).status_code == 400
assert make(DAD, spaces=[ONE] * 31).status_code == 400
ok(requests.put(B + "/api/admin/settings", headers=H(MOM), json={"watch_party": False}))
assert make(DAD, spaces=[{"kind": "watch", "name": "W"}]).status_code == 403
ok(requests.put(B + "/api/admin/settings", headers=H(MOM), json={"watch_party": True}))
assert count() == n, "a refused server leaves nothing behind"

if sys.argv[2:] == ["ui"]:
    from playwright.sync_api import sync_playwright
    OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)

    def page(b, tok, **kw):
        pg = b.new_context(**kw).new_page()
        pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/")
        pg.wait_for_selector("[title='Create a server']", state="attached", timeout=15000); pg.wait_for_timeout(1000)
        return pg

    tile = lambda pg, name: pg.locator(".start-tile").filter(has=pg.locator("b", has_text=name))
    ticked = lambda pg: [t.locator("b").inner_text() for t in pg.locator(".start-tile").all() if t.locator("input").is_checked()]
    rows = lambda pg: [t for t in pg.locator(".channel .ellipsis").all_inner_texts() if t not in ("Board", "Notes", "Highlights", "News")]

    def create(pg, name):
        pg.fill(".modal input[maxlength='100']", name); pg.click(".modal button:has-text('Create')")
        pg.wait_for_selector(".modal", state="detached", timeout=8000); pg.wait_for_selector(f".guild-btn[title='{name}']", state="attached"); pg.wait_for_timeout(1000)

    with sync_playwright() as p:
        b = p.chromium.launch()
        mom = page(b, MOM, viewport={"width": 1280, "height": 900})
        # in a hurry: a name and Create is a chat and a voice room, as always
        mom.click("[title='Create a server']"); mom.wait_for_selector(".start-tile:has-text('Town Square')")
        assert ticked(mom) == ["Chat", "Voice & Video"], ticked(mom)
        assert mom.locator(".start-tile b").all_inner_texts() == ["Chat", "Voice & Video", "Watch Party", "Show", "Forum", "Game lobby", "App", "Town Square"]
        mom.wait_for_timeout(500); mom.screenshot(path=f"{OUT}/1-create-a-server.png")
        create(mom, "Quick one"); assert sorted(rows(mom)) == ["General", "general"], rows(mom)
        # many at once: two games, the app, and the add-on (Mom approves add-ons, so it comes along)
        mom.click("[title='Create a server']"); mom.wait_for_selector(".start-tile:has-text('Town Square')")
        for t in ("Watch Party", "Forum", "Game lobby", "App", "Town Square"): tile(mom, t).click()
        mom.click(".start-chip:has-text('Golf')"); assert mom.locator(".start-chip.on").count() == 2
        mom.fill(".modal input[maxlength='100']", "Game Night"); mom.screenshot(path=f"{OUT}/2-picked.png")
        create(mom, "Game Night")
        assert sorted(rows(mom)) == sorted(["general", "General", "Watch Party", "Forum", "Chess", "Golf", "Gifts", "Town Square"]), rows(mom)
        mom.screenshot(path=f"{OUT}/3-new-server.png")
        # taking the last game off unticks its tile
        mom.click("[title='Create a server']"); tile(mom, "Game lobby").click(); mom.click(".start-chip.on"); assert "Game lobby" not in ticked(mom)
        # only a forum: the server opens on it
        for t in ("Chat", "Voice & Video", "Forum"): tile(mom, t).click()
        create(mom, "Only posts"); assert rows(mom) == ["Forum"], rows(mom); assert mom.locator(".channel.active, .channel.selected").count() == 1
        # nothing at all still makes a server
        mom.click("[title='Create a server']")
        for t in ("Chat", "Voice & Video"): tile(mom, t).click()
        create(mom, "Empty"); assert rows(mom) == [], rows(mom); mom.screenshot(path=f"{OUT}/5-empty.png")
        # Dad can't approve add-ons: it's asked for, and he's told
        dad = page(b, DAD, viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)
        if not dad.locator("[title='Create a server']").is_visible(): dad.click(".m-menu"); dad.wait_for_timeout(300)
        dad.locator("[title='Create a server']").click(); dad.wait_for_selector(".start-tile:has-text(\"Needs an admin's OK\")")
        dad.wait_for_timeout(500); dad.screenshot(path=f"{OUT}/4-phone.png")
        assert dad.evaluate("(() => { const m = document.querySelector('.modal'); return m.scrollWidth <= m.clientWidth })()"), "nothing sticks out sideways"
        tile(dad, "Town Square").click()
        dad.fill(".modal input[maxlength='100']", "Dads"); dad.click(".modal button:has-text('Create')"); dad.wait_for_selector("text=Asked for Town Square", timeout=8000)
        q = ok(requests.get(B + "/api/space-types/requests", headers=H(MOM)))["requests"]
        assert [(x["guild"], x["package"]) for x in q] == [("Dads", "test.town")], q
        b.close()
print("start_with OK")
