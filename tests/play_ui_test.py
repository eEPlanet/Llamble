# Llamble Play in the app (LLAMBLE_PLAY=1): sign-up says invite only while sign-ups are closed,
# then asks "I am 18 or over" with no invite; a player gets the Play app (Games, Friends, You)
# with no servers or messages; a lobby has no chat and Block / Report on every other player's
# seat. Staff still get the normal app. Pictures go to $SHOTS.
# Needs LLAMBLE_PLAY=1 LLAMBLE_STORE_URL=http://127.0.0.1:8188 LLAMBLE_WEB_DIR=client/dist.
import os, sys, time, requests
from playwright.sync_api import sync_playwright
import fake_store

B = sys.argv[1]
OUT = os.environ.get("SHOTS", "/tmp/shots")
os.makedirs(OUT, exist_ok=True)
HERE = os.path.dirname(os.path.abspath(__file__))
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

A = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Llamble Play"}))["token"]
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
requests.get(requests.get(link, allow_redirects=False).headers["location"])
PK = "play.ui"
ttt = {"id": "ttt", "name": "Tic-tac-toe", "slots": {"min": 2, "max": 2}, "kids_ok": True, "server": "referee", "options": []}
m = {"id": PK, "name": "Classic Games", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "games": [ttt],
     "client": {"web": "client/web/index.html"},
     "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}
files = {"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(), "client/web/index.html": b"<!doctype html><title>ttt</title>"}
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(m, files)))

def page(p, tok=None, phone=False):
    vp = {"width": 390, "height": 800} if phone else {"width": 1280, "height": 820}
    pg = p.chromium.launch().new_context(viewport=vp).new_page()
    pg.goto(B + "/")
    if tok:
        pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}'); localStorage.setItem('llamble.server', '{B}')"); pg.goto(B + "/")
    pg.wait_for_timeout(2500)
    return pg

with sync_playwright() as p:
    # ---- sign-up: closed by default
    pg = page(p)
    pg.locator("a", has_text="Register").click(); pg.wait_for_timeout(700)
    assert pg.get_by_text("invite only while we test").count(), pg.content()[:500]
    assert pg.get_by_text("I am 18 or over").count()
    pg.screenshot(path=f"{OUT}/play-1-signup-closed.png")
    # ---- open: no invite field, 18+ box
    ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": True}))
    pg.goto(B + "/"); pg.wait_for_timeout(1500)
    pg.locator("a", has_text="Register").click(); pg.wait_for_timeout(700)
    assert pg.get_by_text("Invite code or link").count() == 0
    pg.get_by_label("Username").fill("wren")
    pg.locator("input[type=password]").fill("pass-word-123")
    assert pg.locator("button.btn.primary.wide").is_disabled(), "needs the 18+ box"
    pg.get_by_text("I am 18 or over").click()
    pg.screenshot(path=f"{OUT}/play-2-signup-open.png")
    pg.locator("button.btn.primary.wide").click(); pg.wait_for_timeout(3000)
    for b in pg.locator(".modal button").all():
        if b.is_visible():
            b.click(); pg.wait_for_timeout(300); break
    pg.keyboard.press("Escape"); pg.wait_for_timeout(500)
    # ---- the Play app: Games, Friends, You; no servers
    assert pg.locator(".play-shell").count() == 1, "player gets the Play app"
    assert pg.locator(".guild-bar, .guilds, .nav-pane").count() == 0
    assert pg.get_by_text("Tic-tac-toe").count() or pg.get_by_text("Classic Games").count()
    assert not pg.get_by_text("Get games").is_visible(), "nothing to get here"
    pg.screenshot(path=f"{OUT}/play-3-games.png")
    W = pg.evaluate("localStorage.getItem('llamble.token')")
    X = ok(requests.post(B + "/api/auth/register", json={"username": "xena", "display_name": "Xena", "password": "pass-word-123", "adult": True}))["token"]
    ok(requests.post(B + "/api/friends", headers=H(X), json={"username": "wren"}))
    pg.locator(".play-tab", has_text="Friends").click(); pg.wait_for_timeout(800)
    assert pg.get_by_text("wants to be friends").count()
    pg.screenshot(path=f"{OUT}/play-4-friends.png")
    pg.get_by_role("button", name="Accept").click(); pg.wait_for_timeout(800)
    # ---- a lobby: no chat, Block and Report on the other player's seat
    call = lambda t, msg: ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": PK, "msg": msg}))
    assert call(X, {"op": "host", "game": "ttt", "access": "open", "reach": ["here"]}).get("ok")
    pg.locator(".play-tab", has_text="Games").click(); pg.wait_for_timeout(800)
    r = pg.evaluate(f"""fetch('/api/games/call', {{method: 'POST', headers: {{'Content-Type': 'application/json', Authorization: 'Bearer ' + localStorage.getItem('llamble.token')}}, body: JSON.stringify({{package: '{PK}', msg: {{op: 'quick_match', game: 'ttt'}}}})}}).then(r => r.json())""")
    assert r.get("ok"), r
    pg.wait_for_timeout(2000)
    if pg.locator(".lobby-space").count() == 0:
        pg.get_by_role("button", name="Open", exact=True).first.click()
    try:
        pg.locator(".lobby-space").wait_for(timeout=8000)
    except Exception:
        pg.screenshot(path=f"{OUT}/play-fail.png"); raise
    assert pg.locator(".lobby-space").count() == 1, "in the lobby"
    assert pg.locator(".lobby-chat").count() == 0, "no lobby chat on Llamble Play"
    seat = pg.locator(".lobby-slot", has_text="Xena")
    assert seat.locator("button", has_text="Report").count() == 1 and seat.locator("button", has_text="Block").count() == 1
    pg.screenshot(path=f"{OUT}/play-5-lobby.png")
    seat.locator("button", has_text="Report").click(); pg.wait_for_timeout(700)
    pg.screenshot(path=f"{OUT}/play-6-report.png")
    pg.keyboard.press("Escape")
    # ---- phone
    ph = page(p, W, phone=True)
    assert ph.locator(".play-shell").count() == 1
    ph.screenshot(path=f"{OUT}/play-7-phone.png")
    # ---- staff get the normal app
    st = page(p, A)
    assert st.locator(".play-shell").count() == 0 and st.locator(".shell").count() == 1
print("PLAY UI OK")
