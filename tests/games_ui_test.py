# Games in the app (browser): an admin turns games on by linking the store (tests/fake_store.py),
# links their own Llamble account (My Settings → Llamble account), and adds a game from Home → Games → Get games, Host opens the game in its sandboxed frame, the
# game's hello gets its lobby, a guest joins, Start from Llamble's lobby space, the game's
# moves are relayed, the game asks for Llamble's invite picker, the game hub in the server
# list, closing the game keeps the lobby, Leave ends it. Llamble's lobby page is a staging area:
# the session card with the game's status, Playing and Waiting (next up / watching), and the
# Just watch / Join the queue buttons; the hub's list shows the status and Join the queue.
# The "game" is a stand-in page that speaks the lobby protocol over postMessage; the referee
# is tests/fake_referee.py. Then a real-time game with teams (tests/fake_rt_server.py): the
# lobby page's team boxes (take an empty role, the host drags someone to another team), binary
# frames through the web frame ({rt: ArrayBuffer}, both ways; every input arrives, and the
# "has events" flag), the live readout and tick rate in Running game servers, the server's
# standings on the lobby page, and the host's Stop. Lobby voice: "Join lobby voice" / "Leave voice" on the lobby
# page, the game's voice_join / voice_leave doing the same, and the host's pick for where
# players who are out talk (dead_voice, a picker like the rotation's). Where a lobby starts
# (needs the voice server settings, LIVEKIT_URL and its key and secret, for calls): a voice
# room's Join button for a game started there, the host's "Who can join" and "Spectators hear",
# and a DM call asking everyone in it to join (the strip's Join; nobody is pulled in).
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
    pg.screenshot(path="/tmp/shots/games-account.png")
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
    fr.wait_for_function("window.got.some(m => m.op === 'fullscreen' && typeof m.on === 'boolean')", timeout=6000, polling=200)
    if fr.evaluate("window.got.filter(m => m.op === 'fullscreen').pop().on"):
        fr.evaluate("send({op: 'fullscreen', on: false})")
        fr.wait_for_function("window.got.filter(m => m.op === 'fullscreen').pop().on === false", timeout=6000, polling=200)
    # a new lobby is invited people only: the Who can join sheet opens (it used to stop the app), then the host opens it to this Llamble
    pg.locator(".game-frame-bar").get_by_role("button", name="Lobby", exact=True).click()
    pg.get_by_role("button", name="Open it").click()
    pg.get_by_text("Who can get into this").wait_for()
    pg.locator(".modal").get_by_role("button", name="Cancel").click()
    assert call(M, {"op": "set_access", "access": "open", "reach": ["here"]})["ok"]
    # the host fills an open seat with the computer from Llamble's own lobby page (it had no way
    # to, so Start with just you was a one-player game), then takes it out again
    pg.locator(".lobby-slot.open").get_by_role("button", name="+ Computer").click()
    pg.locator(".lobby-slot.bot", has_text="Computer").wait_for()
    pg.locator(".lobby-slot.bot").get_by_role("button", name="Remove").click()
    pg.locator(".lobby-slot.open").get_by_role("button", name="+ Computer").wait_for()
    # sam joins and readies; Start from the lobby space
    call(S, {"op": "join", "id": lob["id"]}); call(S, {"op": "ready", "on": True})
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
    fr.wait_for_function("window.got.some(m => m.op === 'start') && window.got.some(m => m.op === 'view')", timeout=6000, polling=200)
    assert fr.evaluate("window.got.filter(m => m.op === 'start').pop().slot") == 0
    card.locator(".session-state", has_text="Playing").wait_for()
    # the game's move goes to the referee; the view comes back to the game
    fr.evaluate("send({op: 'action', action: {type: 'move', cell: 4}})")
    fr.wait_for_function("window.got.some(m => m.op === 'view' && m.view.moves === 1)", timeout=6000, polling=200)
    # an illegal move: the error goes to the game (not a toast in Llamble)
    fr.evaluate("send({op: 'action', action: {type: 'move', cell: 4}})")
    fr.wait_for_function("window.got.some(m => m.op === 'error')", timeout=6000, polling=200)
    # closing the game keeps the lobby
    # (Start opened the game for everyone playing, so it's in front already)
    pg.locator(".game-frame-bar button[title^='Close']").click()
    assert pg.locator(".game-frame").count() == 0
    pg.locator(".lobby-actions").get_by_role("button", name="Back to the game").wait_for()
    # Leave: out of the lobby
    pg.locator(".lobby-actions").get_by_role("button", name="Leave").click()
    pg.get_by_role("button", name="Host a lobby").wait_for()
    # a new lobby is invited people only: sam (the host now) opens it to this Llamble
    assert call(S, {"op": "set_access", "access": "open", "reach": ["here"]})["ok"]
    # the hub's Open lobbies: the lobby (sam playing, kim watching) with its status and an open slot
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
    for t in (S, K): call(t, {"op": "leave"})

    # ==== a real-time game with teams: team boxes, binary frames through the frame, standings, Stop
    R = "test.race"
    rm = {"id": R, "name": "Mud Race", "studio": "Test", "version": "1.0.0", "protocol": 1,
          "games": [{"id": "race", "name": "Race", "slots": {"min": 1, "max": 4}, "server": "dedicated", "options": [],
                     "bots": {"fill": True, "levels": [1]}, "spectate": {"allowed": True, "modes": ["feed"]},
                     "teams": {"size": {"min": 1, "max": 2}, "count": {"min": 2, "max": 2}, "names": ["Red", "Blue"],
                               "roles": [{"id": "driver", "name": "Driver", "required": True, "bot": True}, {"id": "codriver", "name": "Co-driver"}]},
                     "voice": {"in_game": "team", "dead": "with_spectators", "dead_options": ["with_spectators", "team_dead", "silent"]}}],
          "client": {"web": "client/web/index.html"},
          "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/race"}, "rt": {"input_hz": 30, "snap_hz": 30}, "warm": "on_start"}}
    rfiles = {"server/linux/race": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": GAME_PAGE}
    ok(requests.post(B + "/api/games/packages", headers=H(M), data=fake_store.signed_package(rm, rfiles)))
    rcall = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": R, "msg": msg}))
    pg.locator(".guildbar .guild-logo").first.click()
    pg.locator(".sidebar .channel", has_text="Play").click()
    rrow = pg.locator(".game-tile", has_text="Race")
    rrow.wait_for(timeout=8000)
    rrow.get_by_role("button", name="Open", exact=True).click()
    pg.get_by_role("button", name="Host a lobby").click()
    # the lobby page first (waiting and watching); the game opens with Open the game
    pg.get_by_role("button", name="Open the game's own menu").click()
    pg.wait_for_selector(".game-frame iframe")
    pg.wait_for_function("[...document.querySelectorAll('.game-frame iframe')].some(f => f.src.includes('/games/play/'))"); pg.wait_for_timeout(500)
    fr = next(f for f in pg.frames if "/games/play/" in f.url and f.url != "about:blank")
    fr.wait_for_function("window.got && window.got.some(m => m.op === 'lobby' && m.lobby.teams)", timeout=8000, polling=200)
    RL = fr.evaluate("window.got.filter(m => m.op === 'lobby').pop().lobby.id")
    assert rcall(M, {"op": "set_access", "access": "open", "reach": ["here"]})["ok"]
    rcall(S, {"op": "join", "id": RL}); rcall(S, {"op": "ready", "on": True})
    # the desktop app: the game layer starts below the window's title bar (a drag area that won
    # clicks over the game's bar, so its buttons only took clicks at their bottom edge)
    pg.evaluate("document.documentElement.dataset.desktop = '1'")
    tb = pg.evaluate("getComputedStyle(document.documentElement).getPropertyValue('--titlebar').trim()")
    fb = pg.locator(".game-frame").bounding_box()
    assert abs(fb["y"] - int(tb.replace("px", ""))) < 1, (fb, tb)
    lb = pg.locator(".game-frame-bar").get_by_role("button", name="Lobby", exact=True).bounding_box()
    assert pg.evaluate(f"document.elementFromPoint({lb['x'] + lb['width'] / 2}, {lb['y'] + lb['height'] / 2}).textContent.trim()") == "Lobby"
    titlebar = pg.locator(".titlebar").bounding_box()
    assert lb["y"] >= titlebar["y"] + titlebar["height"], (lb, titlebar)
    pg.evaluate("delete document.documentElement.dataset.desktop")
    pg.locator(".game-frame-bar").get_by_role("button", name="Lobby", exact=True).click()
    boxes = pg.locator(".team-box")
    boxes.first.wait_for()
    assert boxes.count() == 2
    red, blue = boxes.nth(0), boxes.nth(1)
    red.get_by_text("Red").wait_for(); blue.get_by_text("Blue").wait_for()
    red.locator(".team-role[data-role='driver']", has_text="Maya").wait_for()
    red.locator(".team-role[data-role='codriver']", has_text="Sam").wait_for()
    # anyone takes an empty role: maya drives for Blue
    blue.locator(".team-role[data-role='driver']").get_by_role("button", name="Take").click()
    blue.locator(".team-role[data-role='driver']", has_text="Maya").wait_for()
    # the host drags sam to Blue's co-driver
    red.locator(".team-role[data-role='codriver'] .team-member").drag_to(blue.locator(".team-role[data-role='codriver']"))
    blue.locator(".team-role[data-role='codriver']", has_text="Sam").wait_for()
    # the computer drives for Red (a role it can play: the co-driver has no Computer button)
    assert red.locator(".team-role[data-role='codriver']").get_by_role("button", name="Computer").count() == 0
    red.locator(".team-role[data-role='driver']").get_by_role("button", name="Computer").click()
    red.locator(".team-role[data-role='driver']", has_text="Computer").wait_for()
    pg.screenshot(path="/tmp/shots/games-teams.png")
    # lobby voice: the button on the lobby page, and the game asking for it
    # lobby voice is a list of rooms (tap one to talk there) with ONE hang up: the phone button
    # above your name. Opening a lobby (not in a call) connects you to its Lobby room.
    lob = pg.locator(".lobby-voices .voice-chan[data-channel='lobby']")
    here = lambda sel: pg.locator(f".lobby-voices .voice-chan.here{sel}")
    hang = pg.locator(".voice-panel.lobby-voice-panel").get_by_role("button", name="Hang up")
    here("[data-channel='lobby']").wait_for(timeout=8000)
    assert pg.get_by_role("button", name="Hang up").count() == 1, "one hang up"
    assert not pg.get_by_role("button", name="Leave voice").count()
    hang.click()
    pg.locator(".lobby-voices .voice-chan.can[data-channel='lobby']").wait_for(timeout=8000)
    assert not pg.locator(".lobby-voices .voice-chan.here").count() and not hang.count()
    fr.evaluate("send({op: 'voice_join'})")
    here("[data-channel='lobby']").wait_for()
    fr.evaluate("send({op: 'voice_leave'})")
    pg.locator(".lobby-voices .voice-chan.can[data-channel='lobby']").wait_for()
    lob.locator(".voice-chan-main").click()
    here("[data-channel='lobby']").wait_for()
    # a new voice channel: you're in it, and you swap between it and Lobby by tapping
    pg.get_by_role("button", name="New voice channel").click()
    pg.locator(".voice-chan.new input[placeholder]").fill("Side room")
    pg.get_by_role("button", name="Make it").click()
    side = pg.locator(".lobby-voices .voice-chan", has_text="Side room")
    pg.locator(".lobby-voices .voice-chan.here", has_text="Side room").wait_for()
    pg.locator(".voice-panel.lobby-voice-panel", has_text="Side room").wait_for()
    lob.locator(".voice-chan-main").click()
    here("[data-channel='lobby']").wait_for()
    side.locator(".voice-chan-main").click()
    pg.locator(".lobby-voices .voice-chan.here", has_text="Side room").wait_for()
    # hang up in the side room, then either room takes you back in (it used to leave no way)
    hang.click()
    pg.locator(".lobby-voices .voice-chan.can", has_text="Side room").wait_for()
    pg.locator(".lobby-voices .voice-chan.can[data-channel='lobby']").wait_for()
    side.locator(".voice-chan-main").click()
    pg.locator(".lobby-voices .voice-chan.here", has_text="Side room").wait_for()
    lob.locator(".voice-chan-main").click()
    here("[data-channel='lobby']").wait_for()
    pg.screenshot(path="/tmp/shots/lobby-voice-list.png")
    hang.click()
    # a phone: the lobby page has its own Join voice, then Mute / Silent / Hang up (the bar above
    # your name is behind the menu there); the computer keeps its one hang up
    assert not pg.locator(".lobby-voice-bar").count()
    pg.set_viewport_size({"width": 390, "height": 844})
    bar = pg.locator(".lobby-voice-bar")
    bar.get_by_role("button", name="Join voice").wait_for()
    pg.screenshot(path="/tmp/shots/lobby-phone-join-voice.png", full_page=True)
    bar.get_by_role("button", name="Join voice").click()
    pg.locator(".lobby-voice-bar.in").get_by_role("button", name="Hang up").wait_for()
    pg.locator(".lobby-voice-bar.in").get_by_role("button", name="Silent").wait_for()
    pg.screenshot(path="/tmp/shots/lobby-phone-on-voice.png", full_page=True)
    pg.locator(".lobby-voice-bar.in").get_by_role("button", name="Hang up").click()
    bar.get_by_role("button", name="Join voice").wait_for()
    pg.set_viewport_size({"width": 1280, "height": 860})
    pg.locator(".lobby-voices").wait_for()
    # the list of lobbies stays reachable from a lobby, and so does the way back
    pg.locator(".sidebar .channel[data-nav='lobbies']").click()
    pg.locator(".pick-lobby .in-lobby-bar").wait_for()
    assert pg.locator(".pick-top").get_by_role("button", name="Launch game").count() == 1
    pg.screenshot(path="/tmp/shots/lobby-browse.png")
    pg.get_by_role("button", name="Back to my lobby").click()
    pg.locator(".lobby-space").wait_for()
    pg.locator(".lobby-back").click()
    pg.locator(".pick-lobby .in-lobby-bar").wait_for()
    pg.locator(".sidebar .channel[data-nav='mine']").click()
    pg.locator(".lobby-space").wait_for()
    # the host picks where players who are out talk (Llamble's settings are behind Settings)
    pg.locator(".session-card").get_by_role("button", name="Settings").click()
    dv = pg.locator("select.dead-voice")
    dv.wait_for()
    pg.screenshot(path="/tmp/shots/lobby-settings.png")
    assert dv.input_value() == "with_spectators"
    assert dv.locator("option").count() == 3
    dv.select_option("team_dead")
    fr.wait_for_function("window.got.filter(m => m.op === 'lobby').pop().lobby.settings.dead_voice === 'team_dead'", timeout=6000, polling=200)
    assert fr.evaluate("window.got.filter(m => m.op === 'lobby').pop().lobby.voice.dead_options").__len__() == 3
    pg.locator(".settings-sheet").get_by_role("button", name="Done").click()
    rcall(S, {"op": "ready", "on": True})
    pg.locator(".lobby-actions").get_by_role("button", name="Start").click()
    fr.wait_for_function("window.got.some(m => m.op === 'start' && m.team === 1 && m.role === 'driver')", timeout=8000, polling=200)
    st = fr.evaluate("window.got.filter(m => m.op === 'start').pop()")
    assert [t["user"] for t in st["teammates"]] and st["teammates"][0]["role"] == "codriver", st
    # binary frames both ways through the frame: the server's binary snaps, and an echo
    fr.evaluate("sendRt('snaps', 0, true)")
    fr.wait_for_function("window.bins.some(b => b.stream === 2 && b.text[0] === 'P')", timeout=8000, polling=200)
    b = fr.evaluate("window.bins.find(b => b.stream === 2)")
    assert b["from"] == 255 and b["reliable"] is False and b["session"] == st["session"] and b["tick"] > 0, b
    fr.evaluate("sendRt('echo:hello', 5, true)")
    fr.wait_for_function("window.bins.some(b => b.text === 'echo:hello')", timeout=8000, polling=200)
    e = fr.evaluate("window.bins.find(b => b.text === 'echo:hello')")
    assert e["from"] == st["slot"] == 2 and e["stream"] == 5 and e["reliable"] is True, e
    # unreliable inputs from the frame reach the server: every one, straight on (none held or
    # replaced on the way), and one carrying a one-shot event keeps its "has events" flag
    for i in range(5):
        fr.evaluate(f"sendRt('in:{i}', 1, false, {i})")
    fr.evaluate("sendRtEv('click', 1, 5)")
    pg.wait_for_timeout(300)
    fr.evaluate("sendRt('ask', 0, true)")
    fr.wait_for_function("window.bins.some(b => b.text[0] === '{')", timeout=8000, polling=200)
    asked = json.loads(fr.evaluate("window.bins.filter(b => b.text[0] === '{').pop().text"))
    assert asked["last"]["1"] == "click" and asked["bin"]["1"] == [0, 1, 2, 3, 4, 5] and asked["bin_events"]["1"] == [5], asked
    # Running game servers: the game's tick rate, and the live readout of the match
    # (Start opened the game for everyone playing: back to Llamble first)
    pg.locator(".game-frame-bar").get_by_role("button", name="Lobby", exact=True).click()
    pg.locator("button[title='User Settings']").first.click()
    pg.get_by_text("Games on this Llamble", exact=True).click()
    ro = pg.locator(".rt-readout").first
    ro.wait_for(timeout=8000)
    pg.locator(".rt-readout", has_text="round trip").first.wait_for(timeout=10000)
    assert "30 ticks, 30 snaps, 30 inputs a second" in ro.inner_text() and "Maya" in ro.inner_text(), ro.inner_text()
    assert pg.get_by_text("Race: tick rate").count() == 1 and pg.get_by_text("30 a second (the game's only one)").count() == 1
    assert pg.get_by_text("This computer:").count() == 1
    ro.scroll_into_view_if_needed()
    pg.screenshot(path="/tmp/shots/games-readout.png")
    pg.keyboard.press("Escape"); pg.wait_for_timeout(500)
    # the server's standings show on the lobby page
    fr.evaluate("sendRt('standings', 0, true)")
    pg.locator(".lobby-actions").get_by_role("button", name="Back to the game").click()
    pg.locator(".game-frame-bar").get_by_role("button", name="Lobby", exact=True).click()
    pg.locator("table.standings", has_text="Red").wait_for(timeout=8000)
    assert "5:12.00" in pg.locator("table.standings").inner_text(), pg.locator("table.standings").inner_text()
    # the host stops it
    pg.locator(".lobby-actions").get_by_role("button", name="Stop the game").click()
    fr.wait_for_function("window.got.some(m => m.op === 'ended' && m.outcome.reason === 'stopped')", timeout=8000, polling=200)
    pg.locator(".lobby-actions").get_by_role("button", name="Play again").wait_for()
    pg.screenshot(path="/tmp/shots/games-race.png")
    for t in (S, M): rcall(t, {"op": "leave"})

    # ==== where a lobby starts
    ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + M)
    rd = json.loads(ws.recv())["d"]; ws.close()
    vroom = next(c for g in rd["guilds"] if g["guild"]["id"] == gid for c in g["channels"] if c["kind"] == "voice")
    voice_in = lambda t, c: ok(requests.post(f"{B}/api/channels/{c}/voice", headers=H(t)))
    voice_out = lambda t: ok(requests.post(B + "/api/voice/leave", headers=H(t)))
    sid = ok(requests.get(B + "/api/users/@me", headers=H(S)))["id"]
    # sam starts a game in the voice room; maya (in the room) gets a Join button there
    voice_in(S, vroom["id"]); voice_in(M, vroom["id"])
    assert call(S, {"op": "host", "game": "ttt", "origin": vroom["id"]})["ok"]
    pg.click(f".guild-btn[data-gid='{gid}']"); pg.wait_for_timeout(300)
    pg.click(f".channel[data-cid='{vroom['id']}']")
    rl = pg.locator(".room-lobby", has_text="Join Sam in the Tic-tac-toe lobby")
    rl.wait_for(timeout=8000)
    pg.screenshot(path="/tmp/shots/games-room-join.png")
    rl.get_by_role("button", name="Join", exact=True).click()
    pg.locator(".lobby-space .lobby-origin", has_text="Started in").wait_for(timeout=8000)
    assert "Only this voice room" in pg.locator(".lobby-access").inner_text(), pg.locator(".lobby-access").inner_text()
    pg.locator(".lobby-slot", has_text="Maya").wait_for()
    pg.locator(".lobby-actions").get_by_role("button", name="Leave").click()
    call(S, {"op": "leave"})
    # maya hosts from the room: who can join, and what spectators hear
    assert call(M, {"op": "host", "game": "ttt", "origin": vroom["id"]})["ok"]
    pg.locator(".game-hub-btn[title^='Test Games']").first.click()
    sel = pg.locator("select.lobby-join")
    sel.wait_for(timeout=8000)
    assert sel.input_value() == "call" and sel.locator("option").count() == 3
    assert sel.locator("option").all_inner_texts() == ["Only this voice room", "Anyone in this server", "Invite only"], sel.locator("option").all_inner_texts()
    sel.select_option("server")
    lid = None
    for _ in range(40):
        lb = ok(requests.get(B + "/api/games/lobbies", headers=H(M)))["lobbies"]
        if lb and lb[0]["join"] == "server": lid = lb[0]["id"]; break
        time.sleep(0.1)
    assert lid, "the join rule reached the server"
    assert not pg.locator(".perm-row", has_text="Move players to lobby voice").count(), "nobody is moved by the host"
    pg.locator(".session-card").get_by_role("button", name="Settings").click()
    sheet = pg.locator(".settings-sheet")
    if sheet.get_by_role("button", name="Lobby", exact=True).count():
        sheet.get_by_role("button", name="Lobby", exact=True).click()
    sh = pg.locator("select.spectators-hear")
    assert sh.input_value() == "spectators" and sh.locator("option").all_inner_texts() == ["Only each other", "The lobby voice"], sh.locator("option").all_inner_texts()
    sh.select_option("lobby")
    for _ in range(40):
        if ok(requests.get(f"{B}/api/games/lobbies/{lid}", headers=H(M)))["settings"].get("spectators_hear") == "lobby": break
        time.sleep(0.1)
    else:
        raise AssertionError("spectators_hear didn't reach the server")
    sheet.get_by_role("button", name="Done").click()
    pg.screenshot(path="/tmp/shots/games-room-host.png")
    pg.locator(".lobby-actions").get_by_role("button", name="Leave").click()
    pg.get_by_role("button", name="Host a lobby").wait_for()
    voice_out(S); voice_out(M)
    # a DM call: sam starts a game and brings everyone: maya is asked (a strip) and joins
    dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(S), json={"recipient_id": ok(requests.get(B + "/api/users/@me", headers=H(M)))["id"]}))["id"]
    voice_in(S, dm); voice_in(M, dm)
    assert call(S, {"op": "host", "game": "ttt", "origin": dm})["ok"]
    ask = pg.locator(".game-ask", has_text="Sam wants to bring you into the Tic-tac-toe lobby.")
    ask.wait_for(timeout=8000)
    assert ask.get_by_role("button").all_inner_texts() == ["Not now", "Join"], ask.get_by_role("button").all_inner_texts()
    pg.screenshot(path="/tmp/shots/games-dm-ask.png")
    ask.get_by_role("button", name="Join", exact=True).click()
    pg.locator(".lobby-space .lobby-origin", has_text="Started in a DM").wait_for(timeout=8000)
    pg.locator(".lobby-slot", has_text="Maya").wait_for()
    assert "Only the people in this chat" in pg.locator(".lobby-access").inner_text()
    pg.screenshot(path="/tmp/shots/games-dm-joined.png")
    call(M, {"op": "leave"}); voice_out(M)
    # the DM's own Game button (its chat header): Sam's lobby going now, and games to start
    pg.click("button[title^='Talk']"); pg.locator(f".dm-row[data-cid='{dm}'] .row-msg").click(); pg.wait_for_timeout(600)
    btn = pg.locator(".chat-header .chat-game-btn")
    btn.wait_for(timeout=8000)
    btn.locator(".game-dot").wait_for(timeout=8000)
    btn.click()
    la = pg.locator(".game-launcher")
    la.locator(".room-lobby", has_text="Sam's Tic-tac-toe lobby").get_by_role("button", name="Join").wait_for(timeout=8000)
    assert la.locator(".launcher-games .menu-item", has_text="Tic-tac-toe").count() == 1
    pg.screenshot(path="/tmp/shots/games-launcher.png")
    la.locator(".launcher-games .menu-item", has_text="Tic-tac-toe").click()
    sheet = pg.locator(".start-lobby")
    sheet.wait_for()
    assert "Ask them to join" in sheet.inner_text() and "Keep our call" not in sheet.inner_text(), "from the chat: no voice choices"
    sheet.get_by_role("button", name="Cancel").click()
    for t in (S, M): call(t, {"op": "leave"}); voice_out(t)
    # the game page, every game the same (Bran, Dec 21): Quick match, Host a lobby, Launch game.
    # Quick match only joins (nothing open: it says so, no lobby made); Launch game puts you
    # straight in: a private lobby, the computer in the other seat, started.
    pg.goto(B + "/"); pg.locator(".sidebar .channel", has_text="Play").wait_for(timeout=10000)
    pg.eval_on_selector(".sidebar .channel:has-text('Play')", "e => e.click()")
    pg.locator(".game-tile", has_text="Tic-tac-toe").get_by_role("button", name="Open", exact=True).click()
    top = pg.locator(".pick-top")
    top.wait_for()
    assert top.locator(".pick-launch .btn").all_inner_texts() == ["Quick match", "Host a lobby", "Launch game"], top.locator(".pick-launch .btn").all_inner_texts()
    pg.screenshot(path="/tmp/shots/games-launch-buttons.png")
    top.get_by_role("button", name="Quick match").click()
    pg.get_by_text("No open lobbies or games to join right now").first.wait_for(timeout=8000)
    assert not ok(requests.get(B + "/api/games", headers=H(M)))["my_lobby"], "quick match made no lobby"
    top.get_by_role("button", name="Launch game").click()
    pg.wait_for_selector(".game-frame iframe", timeout=10000)
    lob = ok(requests.get(B + "/api/games", headers=H(M)))["my_lobby"]
    assert lob["state"] == "playing", lob
    full = ok(requests.get(f"{B}/api/games/lobbies/{lob['id']}", headers=H(M)))
    assert len(full["members"]) == 2 and any(x.get("bot") for x in full["members"]), full["members"]
    print("game page: Quick match only joins; Launch game starts it with the computer")
    pg.screenshot(path="/tmp/shots/games-launched.png")
    call(M, {"op": "leave"})
store.shutdown()
print("games ui ok")
