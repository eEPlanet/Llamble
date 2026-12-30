# The first-time setup in a browser, the way a new owner meets it: the account, the recovery code,
# the walkthrough's six pages, a reload in the middle, the last page and its Change buttons, what
# waits on Home, Finish later, running it again, Advanced setup, and all of it on a phone.
# Needs a fresh server each run with LLAMBLE_WEB_DIR, LLAMBLE_SKIP_TUTORIAL=0,
# LLAMBLE_STORE_URL=http://127.0.0.1:8188, LLAMBLE_RESTIC and LLAMBLE_RCLONE. $SHOTS gets pictures.
# Args: base_url walk|advanced|phone
import os, re, sys
import requests
from playwright.sync_api import sync_playwright, expect
import fake_store

B, PART = sys.argv[1], sys.argv[2]
OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)
expect.set_options(timeout=10000)
fake_store.start(8188)


def ok(r):
    assert r.status_code < 300, (r.request.url, r.status_code, r.text[:300]); return r.json() if r.text else None


with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM"), args=["--no-proxy-server"]) if os.environ.get("CHROMIUM") else p.chromium.launch(channel="chrome")
    phone = PART == "phone"
    ctx = b.new_context(viewport={"width": 390, "height": 844} if phone else {"width": 1300, "height": 900}, device_scale_factor=1.5, has_touch=phone, is_mobile=phone, permissions=["clipboard-read", "clipboard-write"], accept_downloads=True, timezone_id="America/New_York", locale="en-US")
    ctx.set_default_timeout(10000)
    pg = ctx.new_page(); errors = []; pg.on("pageerror", lambda e: errors.append(str(e)))
    btn = lambda n, at=None: (at or pg).get_by_role("button", name=n, exact=True)
    title = lambda t: expect(pg.locator(".login-card h1, .sw-card h1").first).to_have_text(t)
    tok = lambda: pg.evaluate("localStorage.getItem('llamble.token')")
    api = lambda path, j=None: ok(requests.put(B + path, headers={"Authorization": "Bearer " + tok()}, json=j) if j is not None else requests.get(B + path, headers={"Authorization": "Bearer " + tok()}))
    row = lambda n: pg.locator(".rs-row, .perm-row", has_text=n).last

    def shot(name, sel=None):
        """The whole page or card, however long it is."""
        pg.wait_for_timeout(350); v = pg.viewport_size
        if sel:
            h = pg.evaluate("s => document.querySelector(s).scrollHeight", sel); pg.set_viewport_size({"width": v["width"], "height": max(v["height"], int(h) + 90)}); pg.wait_for_timeout(200)
        pg.screenshot(path=f"{OUT}/{PART}-{name}.png"); pg.set_viewport_size(v)

    def fits():
        w = pg.evaluate("[document.documentElement.scrollWidth, innerWidth]"); assert w[0] <= w[1], ("wider than the screen", w)
        bad = pg.evaluate("[...document.querySelectorAll('.sw-card *')].filter(e => !e.closest('.ports') && e.getBoundingClientRect().right > innerWidth + 1).map(e => e.className).slice(0, 5)"); assert not bad, ("sticks out", bad)

    pg.goto(B); pg.get_by_text("Start new").click(); btn("Next").click()
    title("Make your account")
    pg.get_by_label("Username").fill("bran"); pg.get_by_label("Display name").fill("Bran")
    pg.get_by_label("Password", exact=True).fill("master-pass1"); pg.get_by_label("Confirm password").fill("master-pass1"); pg.get_by_label("Name your first server").fill("Our House")
    shot("1-account"); btn("Make my account").click()
    title("Save your recovery code"); assert len(pg.locator(".recovery-code").inner_text()) > 10
    with pg.expect_download() as d: btn("Save as a file").click()
    assert "recovery code" in d.value.suggested_filename
    shot("2-recovery"); btn("I saved it").click()
    title("Set up your instance"); shot("3-choice")

    if PART == "advanced":
        pg.get_by_text("Skip the walkthrough").click(); btn("Next").click()
        expect(pg.locator(".sw-strip")).to_contain_text("Advanced setup"); expect(row("Llamble account")).to_contain_text("Not linked"); shot("1-settings")
        pg.reload(); expect(pg.locator(".sw-strip")).to_be_visible()  # a reload comes back to it
        pg.locator(".settings-nav").get_by_text("Features", exact=True).click(); pg.wait_for_selector(".ft-page")
        for k in ("games", "apps"): expect(pg.locator(f"[data-feature={k}] .toggle")).to_be_disabled()
        shot("2-features")
        with ctx.expect_page() as w: btn("Link account").click()
        expect(w.value.locator("body")).to_contain_text("linked"); w.value.close()
        for k in ("games", "apps"): expect(pg.locator(f"[data-feature={k}] .toggle.on")).to_be_enabled()
        btn("Open Llamble").click(); expect(pg.locator(".settings")).to_have_count(0)
        assert api("/api/admin/setup")["step"] == "done"
        pg.wait_for_selector("text=/tour|look around/i", timeout=8000)  # the welcome tour comes next
        ok(requests.post(B + "/api/users/@me/tutorial", headers={"Authorization": "Bearer " + tok()})); pg.reload(); pg.wait_for_selector(".hb-board"); expect(pg.locator(".sw-todo")).to_have_count(0)
        # and the walkthrough from the settings
        pg.locator("[title='User Settings']").first.click(); pg.get_by_text("Settings & Updates").click(); btn("Start").click(); title("Who is it for?"); expect(pg.locator(".settings")).to_have_count(0)
    else:
        btn("Next").click(); title("Who is it for?")
        pg.locator("[data-who=family]").click(); expect(pg.locator(".sw-people")).to_have_value("Family"); fits(); shot("4-who", ".sw-card"); btn("Next").click()
        title("What should people be able to do?")
        for k in ("games", "apps"): expect(pg.locator(f"[data-feature={k}] .toggle")).to_be_disabled()
        fits(); shot("5-features", ".sw-card")
        pg.reload(); title("What should people be able to do?")  # it carries on where it was
        pg.locator("[data-feature=shows] .toggle").click(); btn("Next").click()
        title("Who can get in?"); expect(pg.get_by_label("Search finds")).to_have_value("everyone"); expect(pg.get_by_label("Who can make new servers")).to_have_value("admin"); fits(); shot("6-people", ".sw-card"); btn("Next").click()
        title("Will people use it away from home?"); pg.get_by_text("through your router").click(); fits(); shot("7-away", ".sw-card"); btn("Next").click()
        title("Open the way in on your router"); pg.wait_for_selector(".remote-step"); fits(); shot("8-router", ".sw-card"); btn("Do this later").click()
        title("Keep a backup?"); expect(btn("Next")).to_be_disabled(); pg.get_by_text("I saved it").click(); fits(); shot("9-backup", ".sw-card"); btn("Next").click()
        title("Want an AI bot?"); expect(pg.locator(".model-card")).to_have_count(6); fits(); shot("10-ai", ".sw-card"); btn("Finish").click()
        title("Your instance is ready")
        for a, t in (("For", "Family"), ("Features", "except shows, and games and apps until you link your account"), ("Who can get in", "Only admins make servers"), ("Away from home", "Waiting for your router"), ("Backups", "Every day at 4:00 AM, on this machine"), ("AI bot", "None")):
            expect(pg.locator(".sw-card .rs-row", has=pg.locator(f"b:text-is('{a}')"))).to_contain_text(t)
        fits(); shot("11-ready", ".sw-card")
        assert api("/api/admin/backups")["on"] is True and api("/api/admin/settings")["settings"]["people_name"] == "Family" and api("/api/admin/features")["on"]["shows"] is False
        # Change goes to that page and straight back
        pg.locator(".sw-card .rs-row", has_text="Features").get_by_role("button").click(); title("What should people be able to do?"); pg.locator("[data-feature=shows] .toggle").click(); btn("Save").click()
        title("Your instance is ready"); expect(pg.locator(".sw-card")).not_to_contain_text("except shows")
        btn("Copy an invite link").click(); expect(pg.locator(".sw-link")).to_contain_text("/invite/"); assert "/invite/" in pg.evaluate("navigator.clipboard.readText()")
        btn("Open Llamble").click(); expect(pg.locator(".sw")).to_have_count(0)
        pg.wait_for_selector("text=/tour|look around/i", timeout=8000)
        ok(requests.post(B + "/api/users/@me/tutorial", headers={"Authorization": "Bearer " + tok()})); pg.reload(); pg.wait_for_selector(".guild-logo", state="attached")
        if phone and not pg.locator(".sw-todo").is_visible(): pg.locator(".guild-logo").first.click(); pg.wait_for_timeout(500); pg.get_by_text("Board", exact=True).first.click()
        todo = pg.locator(".sw-todo"); expect(todo).to_be_visible(); expect(todo).to_contain_text("Forward the ports"); expect(todo).to_contain_text("Save backups somewhere else"); expect(todo).to_contain_text("turn on games and apps"); shot("12-home")
        if not phone:
            btn("See the steps").click(); expect(pg.locator(".mode-card.on")).to_contain_text("Direct"); pg.keyboard.press("Escape")
            with ctx.expect_page() as w: btn("Link account").click()
            expect(w.value.locator("body")).to_contain_text("games are on"); w.value.close(); pg.wait_for_timeout(500); pg.reload(); expect(todo).not_to_contain_text("Link your")
            # again, on what they have now; Finish later; a different answer
            api("/api/admin/setup", {"step": "1"}); pg.reload(); title("Who is it for?"); expect(pg.locator("[data-who=family]")).to_have_attribute("aria-checked", "true"); btn("Next").click(); title("What should people be able to do?")
            btn("Finish later").click(); expect(todo).to_contain_text("You stopped at page 2 of 6"); shot("13-later"); btn("Carry on").click(); title("What should people be able to do?"); btn("Back").click()
            pg.locator("[data-who=work]").click(); btn("Next").click(); title("What should people be able to do?"); expect(pg.locator("[data-feature=games] .toggle")).to_have_attribute("aria-pressed", "false"); expect(pg.locator("[data-feature=walkie] .toggle.on")).to_be_visible()
            btn("Finish later").click(); btn("Hide this").click(); expect(todo).to_have_count(0); pg.reload(); pg.wait_for_selector(".hb-board"); expect(todo).to_have_count(0)
    assert not errors, errors
    print(f"first-time setup in the app, {PART}: all passed")
