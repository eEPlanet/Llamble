# Your own copies (Bran, Dec 21): a single-player game you own plays from the Llamble Store on
# your device, never installed on this Llamble. With a linked Llamble account, Home → Games
# shows "Your games" (only to its owner), Play asks this Llamble for the store's link made for
# you, the game frame loads it from the store (tests/fake_store.py stands in), the game gets
# Llamble's start for just you (slot 0, local) with no lobby, and its game_ended is answered
# with ended. Nothing goes in this Llamble's games. Another member without the game sees no
# "Your games". Then the same on a phone-sized window, with a picture of each.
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
r = ok(requests.post(B + "/api/games/own/play", headers=H(W), json={"slug": "little-cat"}))
assert r["url"].startswith("http://127.0.0.1:8188/own/tkt-") and r["url"].endswith("/client/web/index.html"), r
assert requests.post(B + "/api/games/own/play", headers=H(X), json={"slug": "little-cat"}).status_code == 400
print("api: your own games come from the store with your linked account; only yours; Play gets the store's link")

def run(pg, name):
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{W}')"); pg.goto(B + "/"); pg.wait_for_timeout(1500)
    # (a phone's sidebar is a slide-out: the same row, tapped)
    pg.eval_on_selector(".sidebar .channel:has-text('Games')", "e => e.click()")
    pg.wait_for_selector(".own-game")
    assert pg.locator(".library-sub", has_text="Your games").count() == 1
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, f"own-games-{name}.png"))
    pg.locator(".own-game").get_by_role("button", name="Play", exact=True).click()
    pg.wait_for_selector("iframe[title=Game]")
    fr = None
    for _ in range(100):
        fr = next((f for f in pg.frames if "/own/" in f.url), None)
        if fr and fr.title().endswith('"start","ended"]'):
            break
        pg.wait_for_timeout(100)
    # (Llamble's voice state comes first, as for every game)
    assert fr and fr.title().endswith('"start","ended"]'), (fr and fr.title())
    st = fr.evaluate("window.__start")
    assert st["slot"] == 0 and st["local"] is True and st["own"] is True and st["slots"] == ["Wren"] and st["session"].startswith("own-"), st
    ctx = json.loads(fr.evaluate("window.__ctx"))
    assert ctx["game"] == "cat" and ctx["own"] == 1, ctx
    pg.wait_for_timeout(300)
    pg.screenshot(path=os.path.join(OUT, f"own-games-{name}-playing.png"))

with sync_playwright() as p:
    b = p.chromium.launch()
    run(b.new_context(viewport={"width": 1280, "height": 820}).new_page(), "desktop")
    run(b.new_context(viewport={"width": 412, "height": 900}, is_mobile=True, has_touch=True).new_page(), "phone")
    # someone without it: no "Your games"
    pg = b.new_context(viewport={"width": 1280, "height": 820}).new_page()
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{X}')"); pg.goto(B + "/"); pg.wait_for_timeout(1500)
    pg.locator(".sidebar .channel", has_text="Games").first.click(); pg.wait_for_timeout(1200)
    assert pg.locator(".own-game").count() == 0
    b.close()
# nothing was installed on this Llamble
pk = ok(requests.get(B + "/api/games", headers=H(A)))["packages"]
assert not any(x["id"] == "studio.little-cat" for x in pk), pk
print("PASS own_games_ui")
