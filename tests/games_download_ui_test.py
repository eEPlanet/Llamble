# The game page's Download (Bran, Dec 24): a game added from the store keeps only its server
# part on the Llamble; on the desktop app the game page shows Download with its size until the
# game is on this computer. Host a lobby and Quick match wait for it, and no lobby is made.
# Pressing it downloads from the store (the Llamble vouches for the player) with a progress bar.
# Once it's here: Launch game, "On this computer" with Uninstall (asks first; license,
# achievements and saves stay), and My Settings → Games → Installed games lists it with its
# size. A stand-in for the desktop app's bridge stands in for the real download (unit-tested
# in client/electron/nativegame.test.cjs). Pictures for the person.
import json, os, sys, requests
from playwright.sync_api import sync_playwright
import fake_store

B = sys.argv[1]
OUT = sys.argv[2] if len(sys.argv) > 2 else "/tmp"
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Home"}))
A = s["token"]
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text
PID = "studio.marbles"
M = {"id": PID, "name": "Marble Run", "studio": "Studio", "publisher": "Studio", "version": "1.2.0", "protocol": 1,
     "games": [{"id": "run", "name": "Marble Run", "slots": {"min": 1, "max": 4}, "kids_ok": True, "options": [], "server": "none"}],
     "client": {"web": "client/web/index.html", "windows-x64": "client/windows/Marbles.exe"}}
FILES = {"client/web/index.html": b"<!doctype html>", "client/windows/Marbles.exe": b"M" * 2_400_000}
fake_store.products["marble-run"] = {"title": "Marble Run", "package": PID, "version": "1.2.0", "free": True, "min_seats": 1, "seats": 1,
                                     "server_part": True, "bytes": fake_store.signed_package(M, FILES)}
ok(requests.post(B + "/api/games/store/install", headers=H(A), json={"slug": "marble-run"}))
p = next(x for x in ok(requests.get(B + "/api/games", headers=H(A)))["packages"] if x["id"] == PID)
assert p["sizes"]["windows-x64"] == 2_400_000, p["sizes"]

STUB = """
  window.__dl = []; window.__rm = []; window.__have = []; window.__cb = null; window.__finish = null;
  const nativeGame = {
    platform: "windows-x64",
    start: async (o) => ({ ok: true, standalone: false }),
    download: (o) => { window.__dl.push(o); window.__cb && window.__cb({ type: "progress", package: o.package, done: 1100000, total: 2400000 });
      return new Promise((res) => { window.__finish = () => { window.__have = [{ package: o.package, name: o.name, version: o.version, platform: o.platform, size: 2400000 }];
        window.__cb && window.__cb({ type: "downloaded", package: o.package, version: o.version }); res({ ok: true }); }; }); },
    installed: async () => window.__have,
    uninstall: async (pkg) => { window.__rm.push(pkg); window.__have = []; return { ok: true }; },
    stop: () => {}, send: () => {}, area: () => {}, fullscreen: async () => {}, on: (cb) => { window.__cb = cb; return () => {}; },
  };
  const off = () => () => {};
  const inv = async () => undefined;
  window.llambleNative = { platform: "win32", nativeGame, onHotkey: off, onInvite: off, onUpdateStatus: off, onUpdateReady: off, onFullscreen: off,
    isFocused: async () => true, version: async () => "0.1.0", metrics: inv, getScreenSources: async () => [], setScreenSource: inv, pickFile: inv, readAsset: inv,
    setUnread: () => {}, flash: () => {}, focus: () => {}, setTitleBarColor: () => {}, setAutostart: () => {}, llambleKeyWanted: () => {}, fullscreenNote: () => {},
    installUpdate: () => {}, checkUpdate: () => {}, updatePrefs: () => {} };
"""

def poll(pg, js, what):
    for _ in range(100):
        if pg.evaluate(js): return
        pg.wait_for_timeout(100)
    raise AssertionError(what)

with sync_playwright() as pw:
    b = pw.chromium.launch()
    ctx = b.new_context(viewport={"width": 1280, "height": 820}, device_scale_factor=2)
    ctx.add_init_script(STUB)
    pg = ctx.new_page()
    errs = []
    pg.on("pageerror", lambda e: errs.append(str(e)))
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{A}')"); pg.goto(B + "/"); pg.wait_for_timeout(2500)
    pg.eval_on_selector(".sidebar .channel:has-text('Games')", "e => e.click()")
    pg.locator(".game-tile", has_text="Marble Run").get_by_role("button", name="Open", exact=True).click()
    page = pg.locator(".pick-lobby"); page.wait_for()
    dl = page.get_by_role("button", name="Download")
    dl.wait_for()
    assert "2.4 MB" in dl.inner_text(), dl.inner_text()
    assert page.get_by_role("button", name="Launch game").count() == 0
    assert page.get_by_role("button", name="Host a lobby").is_disabled() and page.get_by_role("button", name="Quick match").is_disabled()
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, "download-1-not-here.png"))
    dl.click()
    pg.locator(".game-download-bar").wait_for()
    poll(pg, "window.__dl.length === 1", "no download started")
    d = pg.evaluate("window.__dl[0]")
    assert d["server"] == "http://127.0.0.1:8188" and d["base"].startswith("/own/") and d["platform"] == "windows-x64" and d["version"] == "1.2.0" and d["name"] == "Marble Run", d
    assert fake_store.inst_play_calls[-1] == {"package": PID, "version": "1.2.0", "platform": "windows-x64"}, fake_store.inst_play_calls
    assert "46%" in page.locator(".game-download").inner_text(), page.locator(".game-download").inner_text()
    assert ok(requests.get(B + "/api/games", headers=H(A)))["my_lobby"] is None, "downloading makes no lobby"
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, "download-2-downloading.png"))
    pg.evaluate("window.__finish()")
    page.get_by_role("button", name="Launch game").wait_for()
    assert not page.get_by_role("button", name="Host a lobby").is_disabled()
    assert "On this computer · 2.4 MB" in page.inner_text()
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, "download-3-ready.png"))
    # Uninstall asks first, then frees the space; Download is back
    page.get_by_role("button", name="Uninstall").click()
    assert "license, achievements and saves stay" in page.inner_text()
    pg.wait_for_timeout(200)
    pg.screenshot(path=os.path.join(OUT, "download-4-uninstall-ask.png"))
    page.get_by_role("button", name="Cancel").click()
    # My Settings → Games → Installed games
    pg.locator("button[title='User Settings']").first.click(); pg.wait_for_timeout(600)
    pg.locator(".settings-nav >> text=Games").first.click() if pg.locator(".settings-nav").count() else pg.click("text=Games")
    row = pg.locator(".perm-row", has_text="Marble Run")
    row.wait_for()
    assert "2.4 MB" in row.inner_text() and "1 game on this computer, 2.4 MB in all" in pg.inner_text("body")
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, "download-5-installed-games.png"))
    row.get_by_role("button", name="Uninstall").click()
    row.get_by_role("button", name="Uninstall").click()
    poll(pg, "window.__rm.length === 1", "not uninstalled")
    assert pg.evaluate("window.__rm") == [PID]
    pg.locator("text=No games on this computer yet").wait_for()
    # Get games: "Just for me" (your own copy) beside "For everyone here"
    fake_store.products["little-solo"] = {"title": "Little Solo", "package": "studio.little-solo", "version": "1.0.0", "free": True, "min_seats": 1, "seats": 1,
                                          "just_for_me": True, "server_part": True, "bytes": fake_store.signed_package({**M, "id": "studio.little-solo", "name": "Little Solo"}, FILES)}
    pg.locator(".settings-close").first.click(); pg.wait_for_timeout(500)
    pg.locator(".guild-logo").first.click(); pg.wait_for_timeout(500)
    pg.eval_on_selector(".sidebar .channel:has-text('Games')", "e => e.click()")
    pg.get_by_role("button", name="Get games").click()
    row = pg.locator(".game-row", has_text="Little Solo")
    row.wait_for()
    assert row.get_by_role("button", name="Just for me").count() == 1 and row.get_by_role("button", name="For everyone here").count() == 1
    assert "Here for everyone" in pg.locator(".game-row", has_text="Marble Run").inner_text()
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, "download-6-get-games.png"))
    assert not errs, errs
    b.close()
print("download: the game page shows Download with its size until the game is here (lobby buttons wait, no lobby made), progress from the store, then Launch game; Installed games lists it, Uninstall asks first")
print("DOWNLOAD UI OK")
