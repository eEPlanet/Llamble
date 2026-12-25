# Llamble Play in the app (LLAMBLE_PLAY=1): register (with an invite code while sign-ups are
# closed) or log in with a Llamble account; a player gets the Play app (Games, Friends, You)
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
    # ---- everyone uses their Llamble account: Register needs an invite code while sign-ups are
    # closed, Log in never does; staff can use their name and password
    pg = page(p)
    reg = pg.get_by_role("button", name="Register a new account")
    assert reg.count() == 1 and pg.get_by_label("Username").count() == 0 and not pg.get_by_label("Server address").is_visible()
    pg.screenshot(path=f"{OUT}/play-1-signup-closed.png")
    inv = ok(requests.post(B + "/api/admin/invites", headers=H(A), json={"max_uses": 1}))["code"]
    pg.get_by_label("Invite code").fill(inv); pg.get_by_text("I am 18 or over").click()
    fake_store.next_account["email"] = "rory@example.com"
    reg.click(); pg.locator(".play-shell").wait_for(timeout=8000)
    pg.evaluate("localStorage.clear()"); pg.goto(B + "/")
    pg.get_by_role("button", name="Log in", exact=True).click(); pg.locator(".play-shell").wait_for(timeout=8000)
    pg.evaluate("localStorage.clear()"); pg.goto(B + "/")
    pg.locator(".play-by-name").click(); pg.get_by_label("Username").fill("boss"); pg.locator("input[type=password]").fill("master-pass1")
    assert pg.locator("a", has_text="Register").count() == 0
    pg.get_by_role("button", name="Log In", exact=True).click(); pg.locator(".guildbar").wait_for(timeout=8000)
    # ---- open: no invite field
    ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": True}))
    pg.evaluate("localStorage.clear()"); pg.goto(B + "/"); reg.wait_for(); pg.wait_for_timeout(800)
    assert pg.get_by_label("Invite code").count() == 0
    pg.screenshot(path=f"{OUT}/play-2-signup-open.png")
    pg = page(p, ok(requests.post(B + "/api/auth/register", json={"username": "wren", "display_name": "Wren", "password": "pass-word-123", "adult": True}))["token"])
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
