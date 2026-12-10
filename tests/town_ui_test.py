# A space type that shows the server live, in the app (browser): the link in client/src/town.ts.
# The "town" is a stand-in page that speaks llamble-town-square/1 over postMessage from the
# space view's sandboxed frame. It gets the server's spaces, people walking around, a text
# channel's messages and a forum's topics and posts (live), posts back through the app's normal
# calls, and follows the space's switches. Args: base_url
import json, os, sys, time, threading, requests
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from websocket import create_connection
from playwright.sync_api import sync_playwright
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

PAGE = b"""<!doctype html><meta charset=utf-8><title>town</title><body style="background:#123;color:#fff"><h1>Fake town</h1><script>
window.got = [];
addEventListener('message', function (e) { if (e.source !== parent || typeof e.data !== 'string') return; got.push(JSON.parse(e.data)); });
window.send = function (m) { parent.postMessage(JSON.stringify(m), '*'); };
window.last = function (op) { for (var i = got.length - 1; i >= 0; i--) if (got[i].op === op) return got[i]; return null; };
window.all = function (op) { return got.filter(function (m) { return m.op === op; }); };
var ctx = JSON.parse(new URLSearchParams(location.search).get('llamble') || '{}');
window.ctx = ctx;
send({op: 'hello', protocol: 'llamble-lobby/1', game: 'test.town', context: ctx});
send({op: 'town_hello', protocol: 'llamble-town-square/1', package: 'test.town', version: '1.0.0', skins: ['base']});
</script>"""
MAN = {"id": "test.town", "type": "space", "name": "Test Town", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "rating": "e", "license": "free",
       "space": {"kind": "town_square", "name": "Town Square", "protocol": "llamble-town-square/1", "one_per_server": True, "capacity": 50,
                 "buildings": [{"id": "hall", "name": "Town Hall", "shows": ["text"], "default": True}, {"id": "library", "name": "Library", "shows": ["forum"], "default": True}]},
       "client": {"web": "client/web/index.html"}}

s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 20}))["code"]
DAD = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "dad", "display_name": "Dad", "password": "pass-word-123"}))["token"]
dad_id = ok(requests.get(B + "/api/users/@me", headers=H(DAD)))["id"]
mom_id = ok(requests.get(B + "/api/users/@me", headers=H(MOM)))["id"]
store = fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]
assert "Linked" in requests.get(link).text
fake_store.add("test-town", "Test Town", MAN, {"client/web/index.html": PAGE})
fake_store.products["test-town"]["kind"] = "space"
ok(requests.post(B + "/api/games/store/install", headers=H(MOM), json={"slug": "test-town"}))
ok(requests.post(f"{B}/api/space-types/test.town/servers/{gid}", headers=H(MOM)))
mk = lambda name, kind, **x: ok(requests.post(f"{B}/api/guilds/{gid}/channels", headers=H(MOM), json={"name": name, "kind": kind, **x}))["id"]
town, hall, forum, lounge = mk("Town", "space_type", app_id="test.town"), mk("cafe", "text"), mk("ideas", "forum"), mk("Lounge", "voice")
say = lambda tok, cid, text, **x: ok(requests.post(f"{B}/api/channels/{cid}/messages", headers=H(tok), json={"content": text, **x}))
first = say(DAD, hall, "Morning everyone!")
say(MOM, hall, "Hi Dad")
book = say(DAD, forum, "The park needs a pool.", title="A pool in the park")

dad = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + DAD)
dad.recv()
dad_evs = []
def rd():
    while True:
        try: m = json.loads(dad.recv())
        except Exception: return
        if m.get("t", "").startswith("TOWN_"): dad_evs.append((m["t"], m["d"]))
threading.Thread(target=rd, daemon=True).start()

with sync_playwright() as p:
    pg = p.chromium.launch().new_context(viewport={"width": 1280, "height": 860}).new_page()
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{MOM}')"); pg.goto(B + "/"); pg.wait_for_timeout(2000)
    pg.locator(".guildbar button:has(.guild-initials)").first.click()
    pg.locator(".sidebar .channel", has_text="Town").click()
    pg.wait_for_selector("iframe.space-type-frame", timeout=10000)
    fr = None
    for _ in range(100):
        fr = next((f for f in pg.frames if "/games/play/" in f.url), None)
        if fr and fr.evaluate("typeof window.last === 'function' && !!last('town_state')"): break
        pg.wait_for_timeout(100)
    def wait(expr, secs=6):
        end = time.time() + secs
        while time.time() < end:
            v = fr.evaluate(expr)
            if v: return v
            pg.wait_for_timeout(80)
        raise AssertionError((expr, fr.evaluate("got.slice(-6)")))

    # ---- the frame is sandboxed, and its hello got the whole picture
    assert fr.evaluate("(() => { try { return parent.localStorage.getItem('llamble.token') } catch (e) { return 'blocked' } })()") == "blocked"
    ctx = fr.evaluate("ctx")
    assert ctx["space"] == town and ctx["guild"] == gid and ctx["town_square"] is True, ctx
    st = fr.evaluate("last('town_state')")
    assert st["town"]["id"] == town and st["town"]["guild"] == gid and st["town"]["name"] == "Family" and st["town"]["capacity"] == 50, st["town"]
    assert st["me"]["user"] == mom_id and st["me"]["name"] == "Mom" and st["me"]["can_manage"] is True and st["me"]["kid"] is False, st["me"]
    by = {x["id"]: x for x in st["spaces"]}
    assert by[hall]["kind"] == "text" and by[hall]["can_post"] is True and by[forum]["kind"] == "forum" and by[lounge]["kind"] == "voice" and by[lounge]["people"] == 0, by
    assert town not in by, "the town isn't a building in itself"
    assert st["buildings"] == {"hall": True, "library": True} and st["hidden"] == [] and st["people"] == [] and st["doors"] == [], st

    # ---- people: Dad walks in and moves; Mom's steps reach Dad
    wait("!!last('town_people')")
    dad.send(json.dumps({"op": "town", "do": "enter", "space": town}))
    j = wait("last('town_joined')")
    assert j["person"]["user"] == dad_id and j["person"]["name"] == "Dad", j
    time.sleep(0.2)
    dad.send(json.dumps({"op": "town", "do": "pos", "x": 4, "y": 0.1, "z": -2, "yaw": 1, "moving": True}))
    mv = wait("last('town_moves')")
    assert mv["moves"] == [{"user": dad_id, "x": 4.0, "y": 0.1, "z": -2.0, "yaw": 1.0, "moving": True}], mv
    fr.evaluate("send({op: 'town_pos', x: 1.5, y: 0.1, z: 2, yaw: 0.5, moving: true})")
    end = time.time() + 3
    while time.time() < end and not [e for e in dad_evs if e[0] == "TOWN_MOVES"]: time.sleep(0.05)
    assert [e for e in dad_evs if e[0] == "TOWN_MOVES"][0][1]["moves"][0]["x"] == 1.5, dad_evs

    # ---- a text channel: the newest page oldest first, new messages live, posting, deleting
    fr.evaluate(f"send({{op: 'town_watch', space: '{hall}', what: 'messages'}})")
    f = wait("last('town_feed')")
    assert f["space"] == hall and f["what"] == "messages" and [i["text"] for i in f["items"]] == ["Morning everyone!", "Hi Dad"] and f["more"] is False, f
    assert f["items"][0]["author"] == {"user": dad_id, "name": "Dad"} and f["items"][0]["id"] == first["id"] and f["items"][0]["at"] > 1_700_000_000, f["items"][0]
    m2 = say(DAD, hall, "Who's up for chess later?")
    it = wait("all('town_item').find(m => m.item.text === \"Who's up for chess later?\")")
    assert it["space"] == hall and it["what"] == "messages" and it["item"]["id"] == m2["id"], it
    fr.evaluate(f"send({{op: 'town_post', space: '{hall}', text: 'Me, after lunch', nonce: 'n1'}})")
    po = wait("last('town_posted')")
    assert po["nonce"] == "n1" and po["ok"] is True, po
    msgs = ok(requests.get(f"{B}/api/channels/{hall}/messages?limit=5", headers=H(DAD)))
    assert msgs[0]["content"] == "Me, after lunch" and msgs[0]["author"]["id"] == mom_id and msgs[0]["id"] == po["id"], msgs[0]
    wait("all('town_item').find(m => m.item.text === 'Me, after lunch')")
    ok(requests.delete(f"{B}/api/messages/{m2['id']}", headers=H(DAD)))
    gone = wait("last('town_item_gone')")
    assert gone["space"] == hall and gone["id"] == m2["id"], gone
    # older messages: the page before one
    fr.evaluate(f"got.length = 0; send({{op: 'town_history', space: '{hall}', what: 'messages', before: '{msgs[0]['id']}'}})")
    f = wait("last('town_feed')")
    assert f["older"] is True and [i["text"] for i in f["items"]] == ["Morning everyone!", "Hi Dad"], f
    # after walking out, nothing more arrives for that room
    fr.evaluate(f"got.length = 0; send({{op: 'town_unwatch', space: '{hall}', what: 'messages'}})")
    pg.wait_for_timeout(200)
    say(DAD, hall, "Anyone?")
    pg.wait_for_timeout(700)
    assert fr.evaluate("all('town_item').length") == 0

    # ---- a forum: topics are books, posts are pages; a new book, a reply, both live
    fr.evaluate(f"send({{op: 'town_watch', space: '{forum}', what: 'topics'}})")
    f = wait("last('town_feed')")
    assert f["what"] == "topics" and len(f["items"]) == 1 and f["items"][0]["title"] == "A pool in the park" and f["items"][0]["replies"] == 0 and f["items"][0]["id"] == book["id"], f
    fr.evaluate(f"got.length = 0; send({{op: 'town_watch', space: '{forum}', what: 'posts', topic: '{book['id']}'}})")
    f = wait("last('town_feed')")
    assert f["what"] == "posts" and f["topic"] == book["id"] and [i["text"] for i in f["items"]] == ["The park needs a pool."], f
    fr.evaluate(f"got.length = 0; send({{op: 'town_post', space: '{forum}', topic: '{book['id']}', text: 'A pond with ducks.', nonce: 'n2'}})")
    assert wait("last('town_posted')")["ok"] is True
    pi = wait("all('town_item').find(m => m.what === 'posts')")
    assert pi["topic"] == book["id"] and pi["item"]["text"] == "A pond with ducks." and pi["item"]["author"]["name"] == "Mom", pi
    ti = wait("all('town_item').find(m => m.what === 'topics')")
    assert ti["item"]["id"] == book["id"] and ti["item"]["replies"] == 1, ti
    fr.evaluate(f"got.length = 0; send({{op: 'town_post', space: '{forum}', title: 'Weekly game night', text: 'Fridays?', nonce: 'n3'}})")
    po = wait("last('town_posted')")
    assert po["ok"] is True, po
    ti = wait("all('town_item').find(m => m.what === 'topics')")
    assert ti["item"]["title"] == "Weekly game night" and ti["item"]["id"] == po["id"], ti
    # a forum post with neither a book nor a title, and a space that isn't there
    fr.evaluate(f"got.length = 0; send({{op: 'town_post', space: '{forum}', text: 'lost', nonce: 'n4'}})")
    assert wait("last('town_posted')")["ok"] is False
    fr.evaluate("got.length = 0; send({op: 'town_post', space: 'nope', text: 'x', nonce: 'n5'})")
    po = wait("last('town_posted')")
    assert po["ok"] is False and po["code"] == "no_permission", po

    # ---- the server changes: a new space, a rename, the switches, a hidden space
    fr.evaluate("got.length = 0")
    news = mk("news", "text")
    sp = wait(f"all('town_spaces').find(m => m.spaces.some(s => s.id === '{news}'))")
    assert next(x for x in sp["spaces"] if x["id"] == news)["name"] == "news", sp
    ok(requests.put(f"{B}/api/channels/{town}/space-type/settings", headers=H(MOM), json={"buildings": {"library": False}, "hidden": [news]}))
    sp = wait("all('town_spaces').find(m => m.buildings.library === false)")
    assert sp["hidden"] == [news] and next(x for x in sp["spaces"] if x["id"] == news).get("hidden") is True, sp
    # a hidden space gives nothing and takes nothing
    fr.evaluate(f"got.length = 0; send({{op: 'town_watch', space: '{news}', what: 'messages'}})")
    assert wait("last('town_feed')")["items"] == []
    fr.evaluate(f"send({{op: 'town_post', space: '{news}', text: 'x', nonce: 'n6'}})")
    assert wait("last('town_posted')")["ok"] is False

    # ---- the town's open areas have no voice yet: said plainly
    fr.evaluate("got.length = 0; send({op: 'town_where', area: 'town:plaza', space: null, building: null})")
    v = wait("last('town_voice')")
    assert v["state"] == "off" and v["area"] == "town:plaza", v

    # ---- Dad leaves; then Mom leaves the space and Dad (back in) is told
    dad.send(json.dumps({"op": "town", "do": "leave"}))
    assert wait("last('town_left')")["user"] == dad_id
    dad.send(json.dumps({"op": "town", "do": "enter", "space": town}))
    time.sleep(0.4); dad_evs.clear()
    pg.locator(".sidebar .channel", has_text="cafe").click()
    end = time.time() + 4
    while time.time() < end and not [e for e in dad_evs if e[0] == "TOWN_LEFT"]: time.sleep(0.05)
    assert [e for e in dad_evs if e[0] == "TOWN_LEFT" and e[1]["user"] == mom_id], dad_evs
print("TOWN UI OK")
