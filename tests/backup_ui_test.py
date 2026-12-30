#!/usr/bin/env python3
"""The Backups page, restoring and moving, in a real browser (needs LLAMBLE_WEB_DIR and the
same settings as backup_test.py). Pictures go to $SHOTS when set."""
import os, sys, tempfile, time
sys.argv = [sys.argv[0], "none"]
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import backup_test as T
from backup_test import ok, Srv, PW, fill, same
from playwright.sync_api import sync_playwright, expect

SHOTS = os.environ.get("SHOTS")


def shot(pg, name, sel=None):
    if SHOTS:
        pg.wait_for_timeout(300)
        (pg.locator(sel).last if sel else pg).screenshot(path=f"{SHOTS}/{name}.png")


def text(pg, t, timeout=25_000):
    try:
        pg.get_by_text(t).first.wait_for(timeout=timeout)
    except Exception:
        shot(pg, "failed")
        ok(f"shows: {t}", False, pg.locator("body").inner_text()[:600])
    ok(f"shows: {t}", True)


with sync_playwright() as p:
    b = p.chromium.launch(channel=os.environ.get("BROWSER_CHANNEL", "chrome"))
    ctx = b.new_context(viewport={"width": 1300, "height": 900}, accept_downloads=True, device_scale_factor=1.5)
    ctx.set_default_timeout(15_000)
    pg = ctx.new_page()
    errors = []
    pg.on("pageerror", lambda e: errors.append(str(e)))
    s = Srv(18150)

    # start new
    pg.goto(s.url)
    text(pg, "Move an instance here")
    shot(pg, "1-new-install", ".login-card")
    pg.get_by_text("Start new").click()
    pg.get_by_role("button", name="Next").click()
    text(pg, "Make my account")
    pg.get_by_role("link", name="Back").click()
    text(pg, "Start new")
    s.setup()
    fill(s)
    s.call("POST", "/api/users/@me/tutorial", {"seen": True})
    s.call("PUT", "/api/admin/setup", {"step": "done"})  # the first-time setup has its own test

    pg.evaluate("([u, t]) => { localStorage.setItem('llamble.server', u); localStorage.setItem('llamble.token', t); sessionStorage.setItem('llamble.settings', 'backups') }", [s.url, s.tok])
    pg.goto(s.url)
    text(pg, "Nothing is backed up yet")
    if pg.locator(".recovery-code").count():
        pg.keyboard.press("Escape")
    # the first backup asks to save the password
    pg.get_by_role("button", name="Back up now").click()
    text(pg, "Save your backup password")
    shot(pg, "3-password", ".modal")
    pw = pg.locator(".backup-code").inner_text().replace("\n", "").strip()
    ok("six words on screen", len(pw.split("-")) == 6, pw)
    pg.get_by_role("button", name="I saved it").click()
    text(pg, "Last backup: today")
    pg.locator(".backups .toggle").first.click()
    pg.get_by_label("How often").wait_for()

    # a place
    d = tempfile.mkdtemp(prefix="llamble-ui-")
    pg.get_by_role("button", name="+ Add a place").click()
    text(pg, "A PC or NAS")
    shot(pg, "2-add-a-place", ".modal")
    pg.get_by_text("Another server").click()
    pg.get_by_label("Server address").fill("127.0.0.1")
    pg.get_by_label("Port").fill("18299")
    pg.get_by_label("Username").fill("u")
    pg.get_by_label("Password").fill("x")
    pg.get_by_role("button", name="Add this place").click()
    text(pg, "It couldn't be reached")
    pg.get_by_text("Another folder on this machine").click()
    pg.get_by_label("Folder, as Llamble sees it").fill(d)
    pg.get_by_label("Name").fill("USB drive")
    pg.get_by_role("button", name="Add this place").click()
    pg.locator(".backup-place").wait_for(state="detached")
    pg.get_by_role("button", name="Back up now").click()
    text(pg, "2 places")
    pg.locator(".backup-bar").wait_for(state="detached", timeout=60_000)
    s.say("after the backup")
    shot(pg, "4-backups")

    # download
    with pg.expect_download() as dl:
        pg.get_by_role("button", name="Download").first.click()
    f = f"{d}/copy.llamble-backup"
    dl.value.save_as(f)
    ok("a locked file came down", open(f, "rb").read(21) == b"age-encryption.org/v1" and dl.value.suggested_filename.endswith(".llamble-backup"))

    # on a phone
    ph = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, has_touch=True)
    m = ph.new_page()
    m.goto(s.url)
    m.evaluate("([u, t]) => { localStorage.setItem('llamble.server', u); localStorage.setItem('llamble.token', t); sessionStorage.setItem('llamble.settings', 'backups') }", [s.url, s.tok])
    m.goto(s.url)
    text(m, "Last backup: today")
    ok("nothing sticks out on a phone", m.evaluate("(() => { const e = document.querySelector('.settings-body'); return e.scrollWidth <= e.clientWidth + 1 })()"))
    shot(m, "5-phone")
    if SHOTS:
        m.locator(".profile-section").nth(1).scroll_into_view_if_needed()
        shot(m, "5-phone-2")
    ph.close()

    # give somebody the backup duty
    inv = s.j("POST", f"/api/guilds/{s.gid}/invites", {"max_uses": 5})["code"]
    sam = s.j("POST", "/api/auth/register", {"invite": inv, "username": "sam", "display_name": "Sam", "password": "pass-word-123"})
    s.call("POST", "/api/users/@me/tutorial", {"seen": True}, tok=sam["token"])
    pg.get_by_role("button", name="+ Give someone this duty").click()
    text(pg, "Restoring, moving and the backup password stay with the Master Admin")
    pg.get_by_label("Who", exact=True).select_option(sam["user"]["id"])
    ok("once a week to begin with", pg.get_by_label("How often").last.input_value() == "week" and pg.get_by_label("Day", exact=True).input_value() == "0")
    shot(pg, "14-give-the-duty", ".duty-modal")
    pg.get_by_role("button", name="Give this duty").click()
    pg.locator(".duty-modal").wait_for(state="detached")
    if not pg.locator(".backups").count():
        pg.evaluate("sessionStorage.setItem('llamble.settings', 'backups')")
        pg.reload()
    text(pg, "Downloads a copy every Sunday")
    pg.locator(".backups .staff-row").scroll_into_view_if_needed()
    shot(pg, "15-who-looks-after")
    duty = s.j("GET", "/api/admin/duties")["duties"][0]
    s.j("POST", f"/api/duties/{duty['id']}/remind")

    # their side, on a phone
    ph = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, has_touch=True, accept_downloads=True)
    m = ph.new_page()
    m.on("pageerror", lambda e: errors.append(str(e)))
    m.goto(s.url)
    m.evaluate("([u, t]) => { localStorage.setItem('llamble.server', u); localStorage.setItem('llamble.token', t); sessionStorage.setItem('llamble.settings', 'backups') }", [s.url, sam["token"]])
    m.goto(s.url)
    text(m, "Last backup: today")
    ok("only what the duty opens", m.get_by_role("button", name="Back up now").count() == 1 and m.get_by_role("button", name="Download").count() > 0 and not any(m.get_by_text(t).count() for t in ("Restore", "Backup password", "Move this instance", "Who looks after", "+ Add a place")))
    shot(m, "16-duty-phone")
    m.keyboard.press("Escape")
    m.locator(".settings").wait_for(state="detached")
    if m.locator(".recovery-code").count():
        m.keyboard.press("Escape")
    see = m.get_by_role("button", name="See all")
    see.first.click()
    text(m, "Time to download a backup. The newest one is from today")
    shot(m, "17-reminder-phone")
    with m.expect_download() as dl:
        m.get_by_role("button", name="Download", exact=True).click()
    ok("the reminder's button downloads it", open(dl.value.path(), "rb").read(21) == b"age-encryption.org/v1")
    ph.close()
    text(pg, "last done")
    pg.get_by_role("button", name="What they've done").click()
    text(pg, "Downloaded a backup")
    shot(pg, "18-what-they-did")
    pg.keyboard.press("Escape")
    text(pg, "Who looks after backups")

    # restore
    pg.get_by_role("button", name="Restore", exact=True).first.click()
    text(pg, "Yes, replace what's here now")
    shot(pg, "6-restore", ".modal")
    pg.get_by_label("Yes, replace").check()
    pg.get_by_label("Your account password").fill("wrong")
    pg.locator(".modal .btn.red").click()
    text(pg, "That isn't your account password")
    pg.get_by_label("Your account password").fill(PW)
    pg.locator(".modal .btn.red").click()
    text(pg, "The backup is restored")
    shot(pg, "7-restored")
    ok("the later message is gone", s.said() == {"first"})
    pg.get_by_role("button", name="OK").click()

    # move: two browsers side by side
    pg.get_by_role("button", name="Move…").click()
    pg.get_by_label("Your account password").fill(PW)
    pg.get_by_role("button", name="Make a move code").click()
    text(pg, "Works once, for the next 30 minutes")
    shot(pg, "8-move-code", ".modal")
    code = pg.locator(".backup-code").nth(1).inner_text().strip()
    c2 = b.new_context(viewport={"width": 1300, "height": 900}, device_scale_factor=1.5)
    n = Srv(18151)
    c2.set_default_timeout(15_000)
    q = c2.new_page()
    q.on("pageerror", lambda e: errors.append(str(e)))
    q.goto(n.url)
    q.get_by_text("Move an instance here").click()
    q.get_by_role("button", name="Next").click()
    q.get_by_label("The old instance's address").fill("127.0.0.1:18150")
    q.get_by_label("Move code").fill("AAAA-AAAA-AAAA-AAAA")
    q.get_by_role("button", name="Move it here").click()
    text(q, "That move code isn't right")
    q.get_by_label("The old instance's address").fill("127.0.0.1:18150")
    q.get_by_label("Move code").fill(code)
    q.get_by_role("button", name="Move it here").click()
    text(q, "Moving your instance")
    shot(q, "9-moving", ".login-card")
    text(q, "Your instance has moved")
    shot(q, "10-moved-new", ".login-card")
    text(pg, "This instance has moved")
    shot(pg, "11-moved-old", ".login-card")
    q.get_by_role("button", name="Sign in").click()
    q.get_by_label("Username").fill("bran")
    q.get_by_label("Password").fill(PW)
    q.get_by_role("button", name="Log In").click()
    q.locator(".login-card").wait_for(state="detached", timeout=30_000)
    ok("signed in on the new one", True)
    n.tok, n.cid = s.tok, s.cid
    ok("with everything", n.said() == {"first"} and n.file(s.fid) == s.blob)
    same(n, s)
    pg.get_by_role("button", name="Open this one again").click()
    pg.get_by_label("Master Admin's password").fill(PW)
    pg.get_by_role("button", name="Open this one again").click()
    pg.locator(".moved-card").wait_for(state="detached", timeout=60_000)
    ok("the old one opens again", s.said() == {"first"})

    # restore on a new install, from the folder and from the file
    for how in ("place", "file"):
        k = Srv(18152 if how == "place" else 18153)
        c3 = b.new_context(viewport={"width": 1300, "height": 1100}, device_scale_factor=1.5)
        r = c3.new_page()
        r.goto(k.url)
        r.get_by_text("Restore from a backup").click()
        r.get_by_role("button", name="Next").click()
        if how == "place":
            r.get_by_text("A place it was saved").click()
            r.get_by_text("Another folder on this machine").click()
            r.get_by_label("Folder, as Llamble sees it").fill(d)
        else:
            r.get_by_label("Backup file").set_input_files(f)
        r.get_by_label("Backup password").fill(pw.replace("-", " "))
        if how == "place":
            r.get_by_role("button", name="Find backups").click()
            text(r, "backups found")
            r.locator("select").select_option(index=r.locator("select option").count() - 1)
        r.get_by_label("Yes, this one replaces it").check()
        shot(r, f"12-restore-{how}", ".login-card")
        r.get_by_role("button", name="Restore").click()
        text(r, "Your instance is back")
        shot(r, f"13-back-{how}", ".login-card")
        k.tok = k.j("POST", "/api/auth/login", {"username": "bran", "password": PW})["token"]
        k.cid = s.cid
        ok(f"it's all there from the {how}", k.said() == {"first"} and k.file(s.fid) == s.blob)
        c3.close()
    ok("no script errors", not errors, errors)
    b.close()
T.stop_all()
print(f"backup ui: all {T.checks} checks passed")
