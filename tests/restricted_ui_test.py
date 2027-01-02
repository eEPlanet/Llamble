# Restricted members in the app, in a browser: the invite, every switch, a group with a server and
# party of its own, Accounts (change limits and move, pause, make a full member), and what the
# person sees. On a computer and a phone. Needs LLAMBLE_WEB_DIR; pictures go to $SHOTS. Args: base_url
import os, re, sys
import requests
from playwright.sync_api import sync_playwright, expect

B = sys.argv[1]
OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)
H = lambda t: {"Authorization": "Bearer " + t}


def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None


s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Game Night"}))
MOM, GN = s["token"], s["guild_id"]
FAM, WORK = (ok(requests.post(B + "/api/guilds", headers=H(MOM), json={"name": n}))["guild"]["id"] for n in ("Family", "Work Projects"))
inv = ok(requests.post(f"{B}/api/guilds/{GN}/invites", headers=H(MOM), json={"max_uses": 5}))["code"]
join = lambda code, u, n: ok(requests.post(B + "/api/auth/register", json={"invite": code, "username": u, "display_name": n, "password": "pass-word-123"}))["token"]
SAM = join(inv, "sam", "Sam")
sam_id = ok(requests.get(B + "/api/users/@me", headers=H(SAM)))["id"]
crew = ok(requests.post(B + "/api/parties", headers=H(MOM), json={"name": "Weekend Crew", "user_ids": [sam_id]}))
who = lambda name: next(u for u in ok(requests.get(B + "/api/admin/users", headers=H(MOM))) if u["username"] == name)
fits = lambda pg: pg.evaluate("(() => { const m = document.querySelector('.modal'); return m.scrollWidth <= m.clientWidth && m.getBoundingClientRect().right <= innerWidth })()")


def page(b, tok, **kw):
    pg = b.new_context(**kw).new_page(); pg.errors = []
    pg.on("pageerror", lambda e: pg.errors.append(str(e)))
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/")
    pg.wait_for_selector(".guild-logo", state="attached", timeout=15000); pg.wait_for_timeout(1000)
    return pg


def tall(pg, name):
    """The whole window, not only the part that fits the screen."""
    size = pg.viewport_size; h = pg.evaluate("document.querySelector('.modal').scrollHeight")
    pg.set_viewport_size({"width": size["width"], "height": int(h / 0.9) + 60}); pg.wait_for_timeout(300)
    pg.screenshot(path=f"{OUT}/{name}.png"); pg.set_viewport_size(size)


row = lambda pg, n: pg.locator(".rs-row").filter(has=pg.locator("b", has_text=re.compile(f"^{re.escape(n)}$")))
flip = lambda pg, n: row(pg, n).locator(".toggle").click()
tick = lambda pg, n: pg.locator(".rs-tick").filter(has_text=n).locator("input").click()
tile = lambda pg, n: pg.locator(".rs-tile").filter(has=pg.locator("b", has_text=re.compile(f"^{re.escape(n)}$"))).click()


def invite_window(pg):
    if not pg.locator("[title^='Friends'],[title^='People'],[data-tut='friends']").first.is_visible(): pg.click(".m-menu")
    pg.locator("[data-tut='friends']").first.click(); pg.click(".friends-add-btn"); pg.locator(".friends-invite").first.click()
    pg.wait_for_selector(".modal .rs-tile")


def make(pg):
    pg.click(".modal button:has-text('Make invite link')"); pg.wait_for_selector("h2:has-text('Your invite link is ready')")
    return pg.locator(".modal [aria-label='Invite link']").input_value().rsplit("/", 1)[1]


with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM") or None)
    mom = page(b, MOM, viewport={"width": 1280, "height": 900})

    # one person: Chat only, one server, a DM and a party
    invite_window(mom); expect(mom.locator(".modal button:has-text('Make invite link')")).to_be_visible()
    tile(mom, "Restricted member"); mom.wait_for_selector("text=Servers they can use")
    tick(mom, "Game Night")
    for q in ("Mom", "Weekend"):
        mom.click(".rs-add"); mom.fill(".rs-find input", q); mom.locator(".rs-hit").first.click()
    expect(mom.locator(".rs-list .rs-tick")).to_have_count(2)
    tall(mom, "1-invite"); assert fits(mom), mom.evaluate("[...document.querySelectorAll('.modal *')].filter(e => e.getBoundingClientRect().right > document.querySelector('.modal').getBoundingClientRect().right).map(e => e.className + '|' + e.tagName).slice(0, 8)")
    # every switch, and saving them as a set of your own
    mom.click("text=All switches"); mom.wait_for_selector(".rs-cols"); tall(mom, "2-all-switches"); assert fits(mom)
    flip(mom, "Upload files and pictures"); expect(mom.locator(".rs-sub")).to_have_text("Custom.")
    row(mom, "Storage limit").get_by_text("1 GB").click()
    mom.click("text=Save as a ready-made set"); mom.fill("[aria-label='Name of the set']", "Chat with files"); mom.click(".rs-foot button:has-text('Save')")
    expect(mom.locator(".rs-foot button:has-text('Save as')")).to_be_visible()
    mom.click(".rs-foot button:has-text('Done')"); expect(mom.locator(".rs-tile.on b")).to_have_text(["Restricted member", "Chat with files"])
    mom.click("[title='Delete the set Chat with files']"); expect(mom.locator(".rs-tile b")).to_have_count(6)
    tile(mom, "Chat only"); code = make(mom); mom.click(".modal button:has-text('Done')")
    RILEY = join(code, "riley", "Riley"); r = who("riley")["restricted"]; l = r["limits"]
    assert l["set"] == "chat" and [x["name"] for x in r["servers"]] == ["Game Night"] and [x["name"] for x in r["parties"]] == ["Weekend Crew"] and len(l["dm_people"]) == 1 and not l["upload"], r

    # a group of three, on a phone: a new server and party, kept to those
    ph = page(b, MOM, viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)
    invite_window(ph); tile(ph, "Restricted member"); ph.wait_for_selector("text=Servers they can use")
    for _ in range(2): ph.click("[aria-label='More people']")
    tile(ph, "Chat and voice"); flip(ph, "Make a new server for them"); ph.fill("[aria-label='Name of the server']", "Friday Games")
    ph.click(".start-chip:has-text('Forum')"); flip(ph, "Make a party for them"); ph.fill("[aria-label='Name of the party']", "Friday Crew")
    expect(row(ph, "Only here").locator("small")).to_contain_text("Friday Games and Friday Crew")
    assert fits(ph); tall(ph, "3-group-invite-phone")
    ph.click("text=All switches"); ph.wait_for_selector(".rs-cols"); assert fits(ph); tall(ph, "4-all-switches-phone"); ph.click(".rs-foot button:has-text('Done')")
    expect(ph.locator("[aria-label='Name of the server']")).to_have_value("Friday Games")
    code = make(ph); assert ph.locator(".modal").inner_text().count("3 people") == 1
    three = [join(code, u, u.title()) for u in ("ana", "ben", "cleo")]
    assert requests.post(B + "/api/auth/register", json={"invite": code, "username": "dan", "display_name": "Dan", "password": "pass-word-123"}).status_code >= 400
    a = who("ana")["restricted"]; assert a["limits"]["only_here"] and a["group_others"] == 2 and [x["name"] for x in a["servers"]] == ["Friday Games"] and [x["name"] for x in a["parties"]] == ["Friday Crew"], a
    ben = who("ben")["id"]; assert requests.post(B + "/api/dms", headers=H(three[0]), json={"user_id": ben}).status_code >= 400

    # what Riley sees
    ri = page(b, RILEY, viewport={"width": 1280, "height": 800})
    assert ri.locator("[title='Create a server'], [title='Find servers to join']").count() == 0
    assert ri.locator(".guild-btn[title='Game Night']").count() == 1 and ri.locator(".guild-btn[title='Family']").count() == 0
    ri.click(".guild-btn[title='Game Night']"); ri.locator(".channel:has-text('general')").first.click(); ri.wait_for_selector(".composer textarea")
    assert ri.locator(".composer-plus, [title='Record a voice message']").count() == 0 and ri.locator("[title='GIFs']").count() == 1
    assert ri.locator(".channel:has-text('General')").filter(has_text=re.compile("^General$")).count() == 0, "no voice rooms"
    box = ri.locator(".composer textarea"); box.fill("Works for me"); box.press("Enter")
    box.fill("Try this one https://example.com/game"); expect(ri.locator(".composer-limit")).to_be_visible(); box.press("Enter"); ri.wait_for_timeout(400)
    expect(box).to_have_value("Try this one https://example.com/game"); ri.screenshot(path=f"{OUT}/5-what-they-see.png")
    box.fill("Works again"); expect(ri.locator(".composer-limit")).to_have_count(0); box.press("Enter")
    ri.click("[data-tut='friends']"); assert ri.locator(".friends-add-btn, .friends-invite").count() == 0

    # Accounts
    def accounts():
        mom.keyboard.press("Escape"); mom.click("[title*='ettings']:visible >> nth=0"); mom.click(".settings-nav >> text=Accounts") if mom.locator(".settings-nav").count() else mom.locator("text=/^Accounts$/").first.click()
        mom.wait_for_selector(".member-trow:has-text('@riley')")
    accounts()
    line = lambda n: mom.locator(f".member-trow:has-text('@{n}')")
    expect(line("riley")).to_contain_text("Chat only · Game Night · 1 DM, 1 party"); expect(line("riley").locator(".role-chip.limited")).to_have_text("Restricted")
    line("riley").scroll_into_view_if_needed(); mom.screenshot(path=f"{OUT}/6-accounts.png")
    # moving Riley to another server reaches their open app by itself
    line("riley").locator("text=Change limits").click(); mom.wait_for_selector(".rs-who")
    tick(mom, "Game Night"); tick(mom, "Work Projects"); expect(mom.locator(".modal.limits")).to_contain_text("Will be removed"); expect(mom.locator(".modal.limits")).to_contain_text("takes Riley out of Game Night")
    mom.evaluate("document.querySelectorAll('.modal-backdrop')[0].style.display = 'none'"); mom.wait_for_timeout(200)
    m = mom.locator(".modal.limits"); size = mom.viewport_size; mom.set_viewport_size({"width": 700, "height": 1400}); mom.wait_for_timeout(200); mom.screenshot(path=f"{OUT}/7-change-limits.png"); mom.set_viewport_size(size)
    m.locator("button:has-text('Save')").last.click(); expect(m).to_have_count(0)
    mom.evaluate("document.querySelectorAll('.modal-backdrop')[0].style.display = ''")
    expect(line("riley")).to_contain_text("Work Projects")
    expect(ri.locator(".guild-btn[title='Work Projects']")).to_have_count(1, timeout=10000); expect(ri.locator(".guild-btn[title='Game Night']")).to_have_count(0)
    # pause: signed out at once, and told why at sign-in
    line("riley").locator("text=Pause").first.click(); expect(line("riley").locator(".role-chip.limited")).to_have_text("Paused")
    ri.wait_for_selector("input[type='password']", timeout=15000)
    expect(ri.locator(".form-error")).to_contain_text("paused"); ri.locator("input:not([type='password'])").last.fill("riley"); ri.locator("input[type='password']").first.fill("pass-word-123"); ri.keyboard.press("Enter")
    ri.wait_for_timeout(1500); ri.screenshot(path=f"{OUT}/8-paused.png"); assert "paused" in ri.locator("body").inner_text().lower(), ri.locator("body").inner_text()
    line("riley").locator("text=Let back in").click(); expect(line("riley").locator(".role-chip.limited")).to_have_text("Restricted")
    # one of the group, let off "Only here" with the others
    line("ana").locator("text=Change limits").click(); mom.wait_for_selector(".rs-who"); flip(mom, "Only here"); expect(mom.locator(".rs-tick:has-text('others too') input")).to_be_checked()
    mom.locator(".modal.limits button:has-text('Save')").last.click(); expect(mom.locator(".modal.limits")).to_have_count(0); assert not who("ben")["restricted"]["limits"]["only_here"]
    # a full member can be restricted, and a restricted one freed
    line("sam").locator("button:text-is('Restrict')").click(); mom.wait_for_selector(".rs-who"); expect(mom.locator(".rs-tick:has-text('Game Night') input")).to_be_checked()
    mom.locator(".modal.limits button:has-text('Restrict')").last.click(); expect(line("sam").locator(".role-chip.limited")).to_have_text("Restricted")
    line("sam").locator("text=Make full member").click(); mom.locator(".modal button:has-text('Make full member')").last.click(); expect(line("sam").locator(".role-chip.limited")).to_have_count(0)
    assert not mom.errors + ph.errors + ri.errors, (mom.errors, ph.errors, ri.errors)
print("restricted_ui ok")
