# Your own copies (Bran, Dec 21): a single-player game you own plays from the Llamble Store on
# your device, never installed on this Llamble. With a linked Llamble account, Home → Games shows
# it as a tile like any game (marked "Your copy", only to its owner); Open keeps its signed
# description here (never its files) and shows its page with Launch game and Host a lobby (no Quick match: one player). Launch game makes
# your private lobby and starts it, the frame loads the game from the store (tests/fake_store.py
# stands in), the game gets a real start (slot 0, local) and its game_ended ends the match. The
# game icon shows on the rail, and Lobby from the game shows the lobby page (not "Loading…").
# Host a lobby makes the lobby without starting. Then the same on a phone, with pictures.
import json, os, sys, requests
from playwright.sync_api import sync_playwright
import fake_store

B = sys.argv[1]
OUT = sys.argv[2] if len(sys.argv) > 2 else "/tmp"
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Home"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 5}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X = reg("wren"), reg("xena")
ok(requests.patch(B + "/api/users/@me", headers=H(W), json={"display_name": "Wren"}))
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text

def link_account(t, email):
    fake_store.next_account["email"] = email
    url = ok(requests.post(B + "/api/games/account/link", headers=H(t), json={"server": B}))["url"]
    assert "Linked" in requests.get(url).text

CAT = {"slug": "little-cat", "title": "Little Cat", "tagline": "A cat on a mission.", "package": "studio.little-cat", "version": "1.0.0", "cover": None,
       "games": [{"id": "cat", "name": "Little Cat", "slots": {"min": 1, "max": 1}, "rating": "e"}]}
fake_store.own_games["wren@example.com"] = [CAT]

# not linked yet: nothing, and no error
assert ok(requests.get(B + "/api/games/own", headers=H(W))) == {"items": [], "linked": False}
link_account(W, "wren@example.com")
link_account(X, "xena@example.com")
own = ok(requests.get(B + "/api/games/own", headers=H(W)))
assert own["linked"] and [i["slug"] for i in own["items"]] == ["little-cat"], own
assert ok(requests.get(B + "/api/games/own", headers=H(X)))["items"] == []
assert requests.post(B + "/api/games/own/play", headers=H(X), json={"slug": "little-cat"}).status_code == 400
print("api: your own games come from the store with your linked account; only yours")

def frame_ops(pg):
    for _ in range(100):
        fr = next((f for f in pg.frames if "/own/" in f.url), None)
        ops = json.loads(fr.title()) if fr and fr.title().startswith("[") else []
        if "start" in ops and "ended" in ops[ops.index("start"):]:
            return fr
        pg.wait_for_timeout(100)
    raise AssertionError("the game got no start and ended: " + str(fr and fr.title()))

def run(pg, name, first):
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{W}')"); pg.goto(B + "/"); pg.wait_for_timeout(1500)
    # (a phone's sidebar is a slide-out: the same row, tapped)
    pg.eval_on_selector(".sidebar .channel:has-text('Games')", "e => e.click()")
    tile = pg.locator(".game-tile", has_text="Little Cat")
    tile.wait_for()
    # one tile, in the same grid as the games here, with Open like every game
    assert tile.count() == 1 and pg.locator(".apps-grid .game-tile", has_text="Little Cat").count() == 1
    assert tile.get_by_role("button", name="Open", exact=True).count() == 1 and tile.get_by_role("button", name="Play", exact=True).count() == 0
    assert "Your copy" in tile.inner_text()
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, f"own-games-{name}.png"))
    tile.get_by_role("button", name="Open", exact=True).click()
    page = pg.locator(".pick-lobby")
    page.wait_for()
    assert "Little Cat" in page.locator("h1").inner_text()
    assert page.get_by_role("button", name="Launch game", exact=True).count() == 1
    # its lobby list loads like any game's (not "Couldn't get the lobbies")
    pg.wait_for_timeout(800)
    assert page.locator("text=Couldn't get the lobbies").count() == 0
    assert page.get_by_role("button", name="Host a lobby").count() == 1 and page.get_by_role("button", name="Quick match").count() == 0
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, f"own-games-{name}-page.png"))
    page.get_by_role("button", name="Launch game", exact=True).click()
    fr = frame_ops(pg)
    st = fr.evaluate("window.__start")
    assert st["slot"] == 0 and st["local"] is True and st["slots"] == ["Wren"] and not str(st["session"]).startswith("own-"), st
    ctx = json.loads(fr.evaluate("window.__ctx"))
    assert ctx["game"] == "cat" and ctx.get("lobby"), ctx
    lob = ok(requests.get(B + "/api/games", headers=H(W)))["my_lobby"]
    assert lob and lob["package"] == "studio.little-cat" and lob["id"] == ctx["lobby"], lob
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, f"own-games-{name}-playing.png"))
    # back to Llamble: the lobby page, and the game icon on the rail
    pg.locator(".game-frame-bar").get_by_role("button", name="Lobby", exact=True).click()
    pg.wait_for_selector(".games-page.in-lobby")
    assert pg.locator(".games-page", has_text="Loading…").count() == 0
    if name == "desktop":
        assert pg.locator(".game-hub-btn").count() == 1
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, f"own-games-{name}-lobby.png"))

with sync_playwright() as p:
    b = p.chromium.launch()
    run(b.new_context(viewport={"width": 1280, "height": 820}).new_page(), "desktop", True)
    print("desktop: Open, the game's page, Launch game: a real lobby and start; Lobby shows its page; the game icon")
    # Host a lobby: leave first, then the lobby is made but nothing starts
    ok(requests.post(B + "/api/games/call", headers=H(W), json={"package": "studio.little-cat", "msg": {"op": "leave"}}))
    h = ok(requests.post(B + "/api/games/own/play", headers=H(W), json={"slug": "little-cat", "mode": "host"}))
    lob = ok(requests.get(B + "/api/games", headers=H(W)))["my_lobby"]
    assert lob["id"] == h["lobby"] and lob["state"] != "playing", lob
    ok(requests.post(B + "/api/games/call", headers=H(W), json={"package": "studio.little-cat", "msg": {"op": "leave"}}))
    print("host: a lobby to invite people into, not started")
    run(b.new_context(viewport={"width": 412, "height": 900}, is_mobile=True, has_touch=True).new_page(), "phone", False)
    print("phone: the same")
    # the desktop app on Windows (a stand-in for its native-game bridge): your own copy with a
    # Windows build runs that build, from the store's /own/ link for windows-x64 (store to PC),
    # never the browser version; when it can't start, the game area says why with Try again
    # (a new version: the same version's signed manifest never changes, and Llamble keeps it)
    fake_store.own_games["wren@example.com"][0].update(windows=True, version="1.0.1")
    ok(requests.post(B + "/api/games/call", headers=H(W), json={"package": "studio.little-cat", "msg": {"op": "leave"}}))
    ok(requests.post(B + "/api/games/own/play", headers=H(W), json={"slug": "little-cat", "mode": "open"}))
    pk = ok(requests.get(B + "/api/games", headers=H(W)))["packages"]; assert pk[0]["builds"] == ["web", "windows-x64"], pk[0]
    ctx = b.new_context(viewport={"width": 1280, "height": 820})
    ctx.add_init_script("""
      window.__nat = []; window.__fail = true;
      const nativeGame = {
        platform: "windows-x64",
        start: async (o) => { window.__nat.push(o); return window.__fail ? { error: "The game isn't signed by the Llamble Store" } : { ok: true, standalone: false }; },
        stop: () => {}, send: () => {}, area: () => {}, fullscreen: async () => {}, on: () => {},
      };
      // only the native-game bridge matters here; the app's other desktop hooks do nothing
      const off = () => () => {};
      const inv = async () => undefined;
      window.llambleNative = { platform: "win32", nativeGame, onHotkey: off, onInvite: off, onUpdateStatus: off, onUpdateReady: off, onFullscreen: off,
        isFocused: async () => true, version: async () => "0.1.0", metrics: inv, getScreenSources: async () => [], setScreenSource: inv, pickFile: inv, readAsset: inv,
        setUnread: () => {}, flash: () => {}, focus: () => {}, setTitleBarColor: () => {}, setAutostart: () => {}, llambleKeyWanted: () => {}, fullscreenNote: () => {},
        installUpdate: () => {}, checkUpdate: () => {}, updatePrefs: () => {} };
      """)
    pg = ctx.new_page()
    pg.on("pageerror", lambda e: print("PAGEERR", e))
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{W}')"); pg.goto(B + "/"); pg.wait_for_timeout(2500)
    pg.eval_on_selector(".sidebar .channel:has-text('Games')", "e => e.click()")
    pg.locator(".game-tile", has_text="Little Cat").get_by_role("button", name="Open", exact=True).click()
    del fake_store.own_play_calls[:]
    pg.locator(".pick-lobby").get_by_role("button", name="Launch game").click()
    fail = pg.locator(".game-native-failed")
    fail.wait_for(timeout=10000)
    assert "Windows version couldn't start" in fail.inner_text() and "isn't signed" in fail.inner_text(), fail.inner_text()
    assert pg.locator("iframe[title=Game]").count() == 0, "never the browser version on its own"
    assert "Windows version" in pg.locator(".game-version-tag").inner_text()
    n = pg.evaluate("window.__nat")
    assert len(n) == 1 and n[0]["server"] == "http://127.0.0.1:8188" and n[0]["base"].startswith("/own/") and n[0]["platform"] == "windows-x64" and n[0]["package"] == "studio.little-cat", n
    assert fake_store.own_play_calls[-1] == "windows-x64", fake_store.own_play_calls
    pg.screenshot(path=os.path.join(OUT, "own-games-windows-failed.png"))
    # Try again: a fresh store link, and this time it runs
    pg.evaluate("window.__fail = false")
    fail.get_by_role("button", name="Try again").click()
    for _ in range(100):
        if len(pg.evaluate("window.__nat")) == 2: break
        pg.wait_for_timeout(100)
    assert len(pg.evaluate("window.__nat")) == 2
    pg.wait_for_selector(".game-native:not(.game-native-failed)")
    assert pg.locator("iframe[title=Game]").count() == 0
    assert fake_store.own_play_calls[-2:] == ["windows-x64", "windows-x64"], fake_store.own_play_calls
    print("windows: your own copy runs its Windows build from the store (no browser version); a failure says why, Try again")
    ok(requests.post(B + "/api/games/call", headers=H(W), json={"package": "studio.little-cat", "msg": {"op": "leave"}}))
    ctx.close()
    # someone without it: no "Your games"
    pg = b.new_context(viewport={"width": 1280, "height": 820}).new_page()
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{X}')"); pg.goto(B + "/"); pg.wait_for_timeout(1500)
    pg.locator(".sidebar .channel", has_text="Games").first.click(); pg.wait_for_timeout(1200)
    assert pg.locator(".own-game").count() == 0
    b.close()
# nothing was installed on this Llamble: others don't see it, and no files are here
for t in (A, X):
    pk = ok(requests.get(B + "/api/games", headers=H(t)))["packages"]
    assert not any(x["id"] == "studio.little-cat" for x in pk), pk
print("PASS own_games_ui")
