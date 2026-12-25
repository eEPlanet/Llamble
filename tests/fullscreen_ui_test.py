# Full-screen games and the way back to Llamble (browser): the middle of the game bar's Lobby
# takes the click; "Full screen" really goes full screen, says how to get back, and hides the bar; the top edge shows a "Llamble" tab that opens the Llamble panel (back
# to the game, Llamble, the lobby, leave full screen, mute/deafen, close the game); Esc closes the
# panel; the game's own "Exit to Llamble" (op exit) closes it and keeps the lobby. The desktop app's side (the window's own full screen, the Shift+F1 key) is in
# client/electron (hotkeys.test.cjs) and was checked by hand in Electron.
import hashlib, io, json, os, sys, time, zipfile, requests
from websocket import create_connection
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
window.bins = [];
addEventListener('message', function (e) { if (e.source !== parent) return;
  if (e.data && typeof e.data === 'object' && e.data.rt instanceof ArrayBuffer) {
    var d = e.data; bins.push({stream: d.stream, from: d.from, reliable: d.reliable, full: d.full, tick: d.tick, session: d.session,
      text: String.fromCharCode.apply(null, new Uint8Array(d.rt))}); return; }
  var m = JSON.parse(e.data); got.push(m);
  document.getElementById('log').textContent += m.op + ' '; });
window.send = function (m) { parent.postMessage(JSON.stringify(m), '*'); };
window.sendRt = function (text, stream, reliable, seq) { var b = new Uint8Array(text.length);
  for (var i = 0; i < text.length; i++) b[i] = text.charCodeAt(i);
  parent.postMessage({rt: b.buffer, stream: stream || 0, reliable: !!reliable, seq: seq || 0}, '*', [b.buffer]); };
window.sendRtEv = function (text, stream, seq) { var b = new Uint8Array(text.length);
  for (var i = 0; i < text.length; i++) b[i] = text.charCodeAt(i);
  parent.postMessage({rt: b.buffer, stream: stream || 0, reliable: false, seq: seq || 0, events: true}, '*', [b.buffer]); };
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
def until(pg, js, timeout=6000):
    """the page's CSP has no eval: poll with evaluate instead of wait_for_function"""
    end = time.time() + timeout / 1000
    while not pg.evaluate(js):
        assert time.time() < end, "timed out waiting for " + js
        time.sleep(0.15)
call = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": P, "msg": msg}))

with sync_playwright() as p:
    pg = p.chromium.launch().new_context(viewport={"width": 1280, "height": 860}).new_page()
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{M}')"); pg.goto(B + "/"); pg.wait_for_timeout(2000)
    # off: no Games on Home
    assert pg.locator(".sidebar .channel", has_text="Play").count() == 0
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
    # every member links their own Llamble account: My Settings → Llamble account → Link
    fake_store.next_account["email"] = "maya@example.com"
    pg.get_by_text("Llamble account", exact=True).click()
    with pg.context.expect_page() as popup:
        pg.get_by_role("button", name="Link your Llamble account").click()
    pop = popup.value
    pop.wait_for_load_state()
    assert "Linked" in pop.content(), pop.content()[:300]
    pop.close()
    pg.get_by_text("maya@example.com").wait_for(timeout=8000)
    pg.get_by_role("button", name="Refresh").wait_for()
    assert pg.get_by_text("Add a license file").count() == 0, "license files aren't added by hand"
    pg.keyboard.press("Escape"); pg.wait_for_timeout(500)
    # Home → Games → Get games → Add
    pg.locator(".sidebar .channel", has_text="Play").click()
    pg.get_by_role("button", name="Get games").click()
    pg.locator(".game-row", has_text="Test Games").get_by_role("button", name="For everyone here").click()
    pg.locator(".game-row", has_text="Test Games").get_by_text("Here").wait_for(timeout=8000)
    pg.get_by_role("button", name="Library").click()
    # the library tile: Open goes to the game's page (pick a lobby, or start one); New lobby
    pg.locator(".sidebar .channel", has_text="Play").click()
    tile = pg.locator(".game-tile", has_text="Tic-tac-toe")
    tile.wait_for()
    assert tile.get_by_role("button", name="Host").count() == 0, "the library launches; it isn't a lobby"
    tile.get_by_role("button", name="Open", exact=True).click()
    pg.get_by_text("No open lobbies right now").wait_for(timeout=8000)
    pg.get_by_role("button", name="Host a lobby").click()
    # the lobby page first (waiting and watching); the game opens with Open the game
    pg.get_by_role("button", name="Open the game's own menu").click()
    pg.wait_for_selector(".game-frame iframe")
    fr = next(f for f in pg.frames if "/games/play/" in f.url)
    fr.wait_for_function("window.got && window.got.some(m => m.op === 'lobby')", timeout=6000, polling=200)
    bar = pg.locator(".game-frame-bar")
    # the middle of Lobby is what gets the click (elementFromPoint, as the desktop app hit-tests)
    lb = bar.get_by_role("button", name="Lobby", exact=True).bounding_box()
    hit = pg.evaluate(f"document.elementFromPoint({lb['x'] + lb['width'] / 2}, {lb['y'] + lb['height'] / 2}).textContent")
    assert hit.strip() == "Lobby", hit
    pg.screenshot(path="/tmp/shots/fs-1-game-in-window.png")
    bar.get_by_role("button", name="Lobby", exact=True).click()
    assert "hidden" in pg.locator(".game-frame").get_attribute("class")
    pg.get_by_role("button", name="Back to the game").first.click()
    until(pg, "!document.querySelector('.game-frame').classList.contains('hidden')")
    # Full screen: the real thing, the bar goes, and the note says how to get back
    bar.get_by_role("button", name="Full screen").click()
    until(pg, "!!document.fullscreenElement", 5000)
    pg.wait_for_selector(".game-frame.full")
    assert not bar.is_visible()
    fr.wait_for_function("window.got.some(m => m.op === 'fullscreen' && m.on === true)", timeout=6000, polling=200)
    note = pg.locator(".full-note")
    note.wait_for()
    assert "Esc" in note.inner_text() and "top edge" in note.inner_text(), note.inner_text()
    pg.screenshot(path="/tmp/shots/fs-2-full-screen-note.png")
    pg.wait_for_selector(".full-note", state="detached", timeout=8000)
    # the top edge: a "Llamble" tab, which opens the panel
    pg.mouse.move(640, 300); pg.mouse.move(640, 2)
    tab = pg.locator(".full-edge-tab")
    tab.wait_for()
    pg.screenshot(path="/tmp/shots/fs-3-top-edge-tab.png")
    tab.click()
    panel = pg.locator(".game-panel")
    panel.wait_for()
    pg.wait_for_timeout(300)
    for name in ("Back to the game", "Go to Llamble", "Lobby", "Leave full screen", "Mute", "Deafen", "Close the game"):
        assert panel.get_by_role("button", name=name, exact=True).count() == 1, name
    pg.screenshot(path="/tmp/shots/fs-4-llamble-panel.png")
    # Back to the game: the panel goes, still full screen
    panel.get_by_role("button", name="Back to the game").click()
    pg.wait_for_selector(".game-panel", state="detached")
    assert pg.evaluate("!!document.fullscreenElement")
    # Esc closes the panel (when Llamble has the keyboard)
    pg.mouse.move(640, 300); pg.mouse.move(640, 2); tab.click(); panel.wait_for()
    pg.keyboard.press("Escape")
    pg.wait_for_selector(".game-panel", state="detached")
    # Lobby: out of full screen, the lobby page, the game keeps running behind it
    if not pg.evaluate("!!document.fullscreenElement"):
        bar.get_by_role("button", name="Full screen").click()
        until(pg, "!!document.fullscreenElement", 5000)
    pg.mouse.move(640, 300); pg.mouse.move(640, 2); tab.click(); panel.wait_for()
    panel.get_by_role("button", name="Lobby", exact=True).click()
    until(pg, "!document.fullscreenElement", 5000)
    assert "hidden" in pg.locator(".game-frame").get_attribute("class")
    assert "full" not in pg.locator(".game-frame").get_attribute("class").split()
    pg.get_by_role("button", name="Back to the game").first.wait_for()
    fr.wait_for_function("window.got.filter(m => m.op === 'fullscreen').pop().on === false", timeout=6000, polling=200)
    pg.screenshot(path="/tmp/shots/fs-5-back-at-lobby.png")
    # the game's own way out (Exit to Llamble, the SDK's exit_game()): from full screen, the game
    # closes, full screen ends, and the lobby (and the seat) stay
    pg.get_by_role("button", name="Back to the game").first.click()
    until(pg, "!document.querySelector('.game-frame').classList.contains('hidden')")
    bar.get_by_role("button", name="Full screen").click()
    until(pg, "!!document.fullscreenElement", 5000)
    fr.evaluate("send({op: 'exit'})")
    until(pg, "!document.querySelector('.game-frame iframe')", 6000)
    until(pg, "!document.fullscreenElement", 5000)
    pg.get_by_role("button", name="Open the game's own menu").wait_for(timeout=6000)
    pg.screenshot(path="/tmp/shots/fs-6-exit-to-llamble.png")
    print("fullscreen ui ok")
