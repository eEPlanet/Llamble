# The overlay a full-screen game draws itself (the Games SDK's LlambleOverlay layer). Llamble
# sends the game what the overlay shows and the person's overlay settings only when it should:
# a native build in its own full-screen window ("Start games full screen") that said it has the
# layer. Never a web build, never a game inside Llamble's window, never before the game asks,
# and not after it says it's gone or the game closes. The game's moves are saved (per game when
# that's on). The game here is a stand-in frame on the same bridge the real ones use.
import sys, json, requests
from playwright.sync_api import sync_playwright
B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "demo-pass-123", "server_name": "Family"}))
M = s["token"]

with sync_playwright() as p:
    b = p.chromium.launch()
    pg = b.new_context(viewport={"width": 1280, "height": 860}).new_page()
    pg.on("pageerror", lambda e: print("PAGEERROR", e))
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{M}')")
    # the overlay on, always (so `show` is true without a call)
    pg.evaluate("localStorage.setItem('llamble.overlay', JSON.stringify({enabled: true, when: 'always'}))")
    pg.goto(B + "/"); pg.wait_for_timeout(2500)
    # a stand-in game: a frame on the game bridge that records what it gets
    pg.evaluate("""async () => {
      const d = window.llambleDebug;
      window.__hub = await d.gamehub(); window.__go = await d.gameOverlay(); window.__ov = await d.overlay();
      const f = document.createElement('iframe'); document.body.appendChild(f);
      window.__got = [];
      f.contentWindow.addEventListener('message', (e) => { try { window.__got.push(JSON.parse(e.data)); } catch {} });
      window.__frame = f.contentWindow;
      window.__game = (m) => window.dispatchEvent(new MessageEvent('message', { data: JSON.stringify(m), source: window.__frame }));
      window.__open = (frame) => { window.__hub.setFrameWindow(window.__frame); window.__hub.useGames.setState({ frame }); window.__game({ op: 'hello' }); };
    }""")
    got = lambda: pg.evaluate("window.__got.map(m => m.op).filter(o => o.startsWith('overlay'))")
    clear = lambda: pg.evaluate("window.__got = []")
    wait = lambda: pg.wait_for_timeout(400)

    # a web build with the layer: nothing
    pg.evaluate("window.__open({ package: 'p.web', game: 'g', url: 'x', shown: true })")
    pg.evaluate("window.__game({ op: 'overlay', on: true })"); wait()
    assert got() == [], got()
    assert pg.evaluate("window.__ov.useOverlayState.getState().gameLayer") is False

    # a native build inside Llamble's window: nothing
    clear()
    pg.evaluate("window.__open({ package: 'p.nat', game: 'g', url: '', shown: true, native: { status: 'running', standalone: false } })")
    pg.evaluate("window.__game({ op: 'overlay', on: true })"); wait()
    assert got() == [], got()

    # started full screen, but no layer yet: nothing
    clear()
    pg.evaluate("window.__open({ package: 'p.nat', game: 'g', url: '', shown: true, native: { status: 'running', standalone: true } })"); wait()
    assert got() == [], got()
    # the layer says it's there: settings and contents, and the see-through overlay steps aside
    pg.evaluate("window.__game({ op: 'overlay', on: true })"); wait()
    ops = got()
    assert "overlay_prefs" in ops and "overlay_snap" in ops, ops
    pr = next(m for m in pg.evaluate("window.__got") if m["op"] == "overlay_prefs")
    assert pr["show"] is True and pr["hidden"] is False and pr["keys"] == {"hide": "Ctrl+Shift+H", "edit": "Ctrl+Shift+O"}, pr
    assert set(pr["widgets"]) == {"voice", "chat", "alerts"}, pr
    assert pg.evaluate("window.__ov.useOverlayState.getState().gameLayer") is True
    # a settings change: new prefs; nothing changed: nothing sent again
    clear()
    pg.evaluate("window.__ov.setOverlayPrefs({ scale: 1.3 })"); wait()
    assert got() == ["overlay_prefs"], got()
    assert pg.evaluate("window.__got[0].scale") == 1.3
    clear(); pg.wait_for_timeout(2500)
    assert got() == [], ("resent with nothing new", got())

    # the game moves a widget: saved (the default layout; per-game off)
    pg.evaluate("window.__game({ op: 'overlay_move', widget: 'chat', x: 0.4, y: 0.3 })"); wait()
    w = pg.evaluate("JSON.parse(localStorage.getItem('llamble.overlay')).widgets.chat")
    assert abs(w["x"] - 0.4) < 1e-9 and abs(w["y"] - 0.3) < 1e-9, w
    # per-game layouts on: the next move goes to this game's own layout
    pg.evaluate("window.__ov.setOverlayPrefs({ perGame: true })")
    pg.evaluate("window.__game({ op: 'overlay_move', widget: 'voice', x: 0.5, y: 0.5 })"); wait()
    st = pg.evaluate("JSON.parse(localStorage.getItem('llamble.overlay'))")
    assert st["layouts"]["pkg:p.nat"]["widgets"]["voice"]["x"] == 0.5 and st["widgets"]["voice"]["x"] != 0.5, st
    # a move for a widget that doesn't exist is ignored
    pg.evaluate("window.__game({ op: 'overlay_move', widget: 'nope', x: 0.1, y: 0.1 })"); wait()
    assert "nope" not in pg.evaluate("JSON.parse(localStorage.getItem('llamble.overlay')).widgets")

    # the layer goes: nothing more, and the see-through overlay is back
    pg.evaluate("window.__game({ op: 'overlay', on: false })"); wait()
    clear()
    pg.evaluate("window.__ov.setOverlayPrefs({ scale: 1.1 })"); wait()
    assert got() == [], got()
    assert pg.evaluate("window.__ov.useOverlayState.getState().gameLayer") is False

    # on again, then the game closes: stops
    pg.evaluate("window.__game({ op: 'overlay', on: true })"); wait()
    assert pg.evaluate("window.__ov.useOverlayState.getState().gameLayer") is True
    pg.evaluate("window.__hub.closeGame()"); wait()
    assert pg.evaluate("window.__ov.useOverlayState.getState().gameLayer") is False
    b.close()
print("game overlay ui ok: only a native full-screen game with the layer gets the overlay; moves are saved (per game when on)")
