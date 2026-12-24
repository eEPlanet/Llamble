# A new account's recovery code (shown once at sign-up, nobody can show it again) comes
# first, and the welcome tour waits for "I saved it". The tour used to clear every open
# window when it started or ended, so the code vanished before anyone could save it.
# Needs the tour on (LLAMBLE_SKIP_TUTORIAL unset) and LLAMBLE_WEB_DIR=client/dist.
import os, sys, requests
from playwright.sync_api import sync_playwright
B = sys.argv[1]
OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)
def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json()
s = ok(requests.post(B + "/api/setup", json={"username": "bran", "password": "demo-pass-123", "server_name": "Family"}))
inv = ok(requests.post(f"{B}/api/guilds/{s['guild_id']}/invites", headers={"Authorization": "Bearer " + s["token"]}, json={"max_uses": 5}))["code"]
assert ok(requests.get(f"{B}/api/invites/{inv}"))["guild"]["member_count"] == 1  # people only, not the bot

with sync_playwright() as p:
    b = p.chromium.launch()
    for name, vp in (("desk", {"width": 1280, "height": 800}), ("phone", {"width": 390, "height": 844})):
        pg = b.new_context(viewport=vp, is_mobile=name == "phone", has_touch=name == "phone").new_page()
        pg.goto(f"{B}/invite/{inv}")
        pg.wait_for_selector("text=You're invited to")
        pg.wait_for_timeout(500); body = pg.inner_text("body")
        want = "· 1 member" if name == "desk" else "· 2 members"  # the desk account joined first
        assert want in body and "1 members" not in body, body[:400]
        ins = pg.locator("form input")
        ins.nth(2).fill("amy" + name); ins.nth(4).fill("demo-pass-123")
        pg.click("button:has-text('Create Account')")
        pg.wait_for_selector("text=Save your recovery code")
        pg.wait_for_timeout(2500)  # well past when the tour is offered
        assert pg.locator("text=Welcome to Llamble").count() == 0, "the tour must wait for the recovery code"
        assert pg.locator("text=Save your recovery code").count() == 1
        pg.screenshot(path=f"{OUT}/signup-recovery-{name}.png")
        pg.click("button:has-text('I saved it')")
        pg.wait_for_selector("text=Welcome to Llamble")
        pg.click(".tut-card button:has-text('Skip tutorial')")
        pg.wait_for_timeout(800)
        assert pg.locator("text=Welcome to Llamble").count() == 0
        print(name, "recovery code first, then the tour")
    b.close()
print("PASS")
