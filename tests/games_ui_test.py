# Games in the app (browser): an admin turns games on by linking the store (tests/fake_store.py)
# and adds a game from Home → Games → Get games, Host opens the game in its sandboxed frame, the
# game's hello gets its lobby, a guest joins, Start from Llamble's lobby space, the game's
# moves are relayed, the game asks for Llamble's invite picker, the game hub in the server
# list, closing the game keeps the lobby, Leave ends it. Llamble's lobby page is a staging area:
# the session card with the game's status, Playing and Waiting (next up / watching), and the
# Just watch / Join the queue buttons; the hub's list shows the status and Join the queue.
# The "game" is a stand-in page that speaks the lobby protocol over postMessage; the referee
# is tests/fake_referee.py.
import hashlib, io, json, os, sys, zipfile, requests
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization
from playwright.sync_api import sync_playwright
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

GAME_PAGE = b"""<!doctype html><meta charset=utf-8><title>ttt</title><body style="background:#123;color:#fff">
<h1>Fake game</h1><pre id=log></pre><script>
window.got = [];
addEventListener('message', function (e) { if (e.source !== parent) return; var m = JSON.parse(e.data); got.push(m);
  document.getElementById('log').textContent += m.op + ' '; });
window.send = function (m) { parent.postMessage(JSON.stringify(m), '*'); };
var ctx = JSON.parse(new URLSearchParams(location.search).get('llamble') || '{}');
send({op: 'hello', protocol: 'llamble-lobby/1', game: ctx.game, context: ctx});
</script>"""

def package(pid):
    files = {"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(), "client/web/index.html": GAME_PAGE}
    m = {"id": pid, "name": "Test Games", "studio": "Test", "version": "1.0.0", "protocol": 1,
         "games": [{"id": "ttt", "name": "Tic-tac-toe", "blurb": "Three in a row.", "slots": {"min": 2, "max": 2, "names": ["X", "O"]},
                    "bots": {"fill": True, "levels": [1]}, "spectate": {"allowed": True, "free_look": False}, "options": [], "server": "referee"}],
         "client": {"web": "client/web/index.html"},
         "server": {"type": "native", "builds": {"linux-x64": "server/linux/ref"}},
         }
    return m, files

s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "demo-pass-123", "server_name": "Lake House"}))
M, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 5}))["code"]
S = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "sam", "password": "pass-word-123"}))["token"]
K = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "kim", "password": "pass-word-123"}))["token"]
ok(requests.patch(B + "/api/users/@me", headers=H(K), json={"display_name": "Kim"}))
ok(requests.patch(B + "/api/users/@me", headers=H(M), json={"display_name": "Maya"}))
ok(requests.patch(B + "/api/users/@me", headers=H(S), json={"display_name": "Sam"}))
store = fake_store.start(8188)
P = "test.games"
fake_store.add("test-games", "Test Games", *package(P))
call = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": P, "msg": msg}))

with sync_playwright() as p:
    pg = p.chromium.launch().new_context(viewport={"width": 1280, "height": 860}).new_page()
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{M}')"); pg.goto(B + "/"); pg.wait_for_timeout(2000)
    # off: no Games on Home
    assert pg.locator(".sidebar .channel", has_text="Games").count() == 0
    # the admin turns games on: Settings → Games on this Llamble → Link to your Llamble account
    pg.locator("button[title='User Settings']").first.click()
    pg.get_by_text("Games on this Llamble", exact=True).click()
    with pg.context.expect_page() as popup:
        pg.get_by_role("button", name="Link to your Llamble account").click()
    pop = popup.value
    pop.wait_for_load_state()
    assert "Linked" in pop.content(), pop.content()[:300]
    pop.close()
    pg.get_by_text("Linked to the Llamble account").wait_for(timeout=8000)
    pg.keyboard.press("Escape"); pg.wait_for_timeout(500)
    # Home → Games → Get games → Add
    pg.locator(".sidebar .channel", has_text="Games").click()
    pg.get_by_role("button", name="Get games").click()
    pg.locator(".game-row", has_text="Test Games").get_by_role("button", name="Add").click()
    pg.locator(".game-row", has_text="Test Games").get_by_text("Here").wait_for(timeout=8000)
    pg.get_by_role("button", name="Games here").click()
    # the game, Host
    pg.locator(".sidebar .channel", has_text="Games").click()
    row = pg.locator(".game-row", has_text="Tic-tac-toe")
    row.wait_for()
    row.get_by_role("button", name="Host").click()
    pg.wait_for_selector(".game-frame iframe")
    fr = next(f for f in pg.frames if "/games/play/" in f.url)
    fr.wait_for_function("window.got && window.got.some(m => m.op === 'lobby')", timeout=6000)
    lob = fr.evaluate("window.got.filter(m => m.op === 'lobby').pop().lobby")
    assert lob["game"] == "ttt" and lob["members"][0]["slot"] == 0
    # the game can't reach Llamble's sign-in
    assert fr.evaluate("(() => { try { return parent.localStorage.getItem('llamble.token') } catch (e) { return 'blocked' } })()") == "blocked"
    # the game asks for an invite: Llamble's own picker opens
    fr.evaluate("send({op: 'invite'})")
    pg.get_by_text("Invite to the lobby").wait_for()
    pg.locator(".modal").get_by_role("button", name="Cancel").click()
    # the game asks for full screen: the app decides and answers (the same op as native builds)
    fr.evaluate("send({op: 'fullscreen', on: true})")
    fr.wait_for_function("window.got.some(m => m.op === 'fullscreen' && typeof m.on === 'boolean')", timeout=6000)
    if fr.evaluate("window.got.filter(m => m.op === 'fullscreen').pop().on"):
        fr.evaluate("send({op: 'fullscreen', on: false})")
        fr.wait_for_function("window.got.filter(m => m.op === 'fullscreen').pop().on === false", timeout=6000)
    # sam joins and readies; Start from the lobby space
    call(S, {"op": "join", "id": lob["id"]}); call(S, {"op": "ready", "on": True})
    pg.locator(".game-frame-bar").get_by_role("button", name="Lobby", exact=True).click()
    pg.locator(".lobby-slot", has_text="Sam · ready").wait_for()
    assert pg.locator(".game-hub-btn").count() == 1, "the game's hub is in the server list"
    # the staging page: the game's status on the session card
    fr.evaluate("send({op: 'set_status', line: 'Classic · round 1', fields: {mode: 'classic'}})")
    card = pg.locator(".session-card")
    card.get_by_text("Classic · round 1").wait_for()
    card.get_by_text("mode: classic").wait_for()
    assert "Waiting" in card.inner_text(), card.inner_text()
    # kim joins: both slots are taken, so she's next up
    call(K, {"op": "join", "id": lob["id"]})
    pg.locator(".lobby-wait", has_text="Kim").get_by_text("next up").wait_for()
    # Just watch: maya gives up her slot, kim comes in from the queue
    pg.locator(".lobby-actions").get_by_role("button", name="Just watch").click()
    pg.locator(".lobby-slot", has_text="Kim").wait_for()
    pg.locator(".lobby-wait", has_text="Maya").get_by_text("watching").wait_for()
    # Join the queue: maya is next up
    pg.locator(".lobby-actions").get_by_role("button", name="Join the queue").click()
    pg.locator(".lobby-wait", has_text="Maya").get_by_text("next up").wait_for()
    pg.screenshot(path="/tmp/shots/games-lobby-space.png")
    # kim would rather watch: maya gets her slot back
    call(K, {"op": "queue_leave"})
    pg.locator(".lobby-slot", has_text="Maya").wait_for()
    pg.locator(".lobby-wait", has_text="Kim").get_by_text("watching").wait_for()
    pg.locator(".lobby-actions").get_by_role("button", name="Start").click()
    fr.wait_for_function("window.got.some(m => m.op === 'start') && window.got.some(m => m.op === 'view')", timeout=6000)
    assert fr.evaluate("window.got.filter(m => m.op === 'start').pop().slot") == 0
    card.locator(".session-state", has_text="Playing").wait_for()
    # the game's move goes to the referee; the view comes back to the game
    fr.evaluate("send({op: 'action', action: {type: 'move', cell: 4}})")
    fr.wait_for_function("window.got.some(m => m.op === 'view' && m.view.moves === 1)", timeout=6000)
    # an illegal move: the error goes to the game (not a toast in Llamble)
    fr.evaluate("send({op: 'action', action: {type: 'move', cell: 4}})")
    fr.wait_for_function("window.got.some(m => m.op === 'error')", timeout=6000)
    # closing the game keeps the lobby
    pg.locator(".lobby-head").get_by_role("button", name="Back to the game").click()
    pg.locator(".game-frame-bar button[title^='Close']").click()
    assert pg.locator(".game-frame").count() == 0
    pg.locator(".lobby-head").get_by_role("button", name="Open the game").wait_for()
    # Leave: out of the lobby
    pg.locator(".lobby-actions").get_by_role("button", name="Leave").click()
    pg.get_by_role("button", name="Host a lobby").wait_for()
    # the hub's list: the lobby (sam playing, kim watching) with its status and an open slot
    row = pg.locator(".lobby-row", has_text="Classic · round 1")
    row.wait_for(timeout=20000)
    row.get_by_role("button", name="Join", exact=True).wait_for()
    row.get_by_role("button", name="Watch").wait_for()
    assert "1 of 2 playing" in row.inner_text(), row.inner_text()
    # kim goes back in line: now it's full, so a newcomer would join the queue
    call(K, {"op": "queue_join"})
    pg.wait_for_timeout(300)
    call(M, {"op": "list_lobbies", "filters": {}})
    row.get_by_role("button", name="Join the queue").wait_for()
    pg.screenshot(path="/tmp/shots/games-hub.png")
store.shutdown()
print("games ui ok")
