# Party pages in a browser, phone and computer: tapping a party's name opens its page, the
# leader sets a picture and name, Friends has a Parties tab and + Add, quick dial's Add picks
# what's there, and a full member's invite can be for several people with a party.
# Needs LLAMBLE_WEB_DIR; pictures go to $SHOTS. Args: base_url
import io, os, sys
import requests
from PIL import Image, ImageDraw
from playwright.sync_api import sync_playwright, expect

B = sys.argv[1]
OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)
H = lambda t: {"Authorization": "Bearer " + t}


def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None


s = ok(requests.post(B + "/api/setup", json={"username": "bran", "password": "master-pass1", "display_name": "Bran", "server_name": "Home"}))
T, G = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{G}/invites", headers=H(T), json={"max_uses": 5}))["code"]
join = lambda u, n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": u, "display_name": n, "password": "pass-word-123"}))["token"]
SAM, JO = join("sam", "Sam"), join("jo", "Jo")
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
sam = uid(SAM)
ok(requests.put(f"{B}/api/talk/dial/{sam}", headers=H(T), json={"on": True}))
ok(requests.post(B + "/api/parties", headers=H(T), json={"name": "Weekend Crew", "user_ids": [sam, uid(JO)]}))
cousins = ok(requests.post(B + "/api/parties", headers=H(T), json={"name": "Cousins", "user_ids": [sam]}))["id"]
img = Image.new("RGB", (300, 300), (217, 138, 78)); d = ImageDraw.Draw(img)
for x, c in ((70, (122, 79, 176)), (150, (58, 90, 122)), (230, (31, 139, 76))):
    d.ellipse((x - 35, 90, x + 35, 160), fill=c); d.rectangle((x - 40, 165, x + 40, 250), fill=c)
bio = io.BytesIO(); img.save(bio, "PNG"); PIC = os.path.join(OUT, "us.png"); open(PIC, "wb").write(bio.getvalue())


def page(b, tok, **kw):
    pg = b.new_context(**kw).new_page(); pg.errors = []
    pg.on("pageerror", lambda e: pg.errors.append(str(e)))
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/")
    pg.wait_for_selector(".guild-logo", state="attached", timeout=15000); pg.wait_for_timeout(1000)
    return pg


def shot(pg, name):
    pg.wait_for_timeout(700); pg.screenshot(path=f"{OUT}/{name}.png")


def rail(pg, tut):
    if not pg.locator(f"[data-tut='{tut}']").first.is_visible(): pg.click(".m-menu")
    pg.locator(f"[data-tut='{tut}']").first.click()


def talk(pg):
    pg.goto(B + "/"); pg.wait_for_selector(".guild-logo", state="attached"); pg.wait_for_timeout(800)
    if not pg.locator(".qd-list").is_visible():
        if not pg.locator("[title^='Talk']").first.is_visible(): pg.click(".m-menu")
        pg.locator("[title^='Talk']").first.click()
    pg.wait_for_selector(".qd-row")


def back(pg, size):
    if size == "phone": pg.click(".m-menu")


fits = lambda pg: pg.evaluate("(() => { const m = document.querySelector('.modal'); return m.scrollWidth <= m.clientWidth && m.getBoundingClientRect().right <= innerWidth })()")

ok(requests.post(B + "/api/friends", headers=H(T), json={"username": "sam"})); ok(requests.put(f"{B}/api/friends/{uid(T)}", headers=H(SAM)))
with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM") or None)
    for size, kw in (("phone", dict(viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)), ("computer", dict(viewport={"width": 1280, "height": 860}))):
        pg = page(b, T, **kw)
        # the name opens the party's page (it used to open "New party with more people")
        talk(pg); pg.locator(".qd-row", has_text="Cousins").first.locator(".qd-name").click()
        expect(pg.locator(".party-page h2")).to_contain_text("Cousins")
        if size == "phone":
            pg.locator(".party-page input[type=file]").set_input_files(PIC)
            expect(pg.locator(".party-page .party-hero .party-av img")).to_be_visible()
        expect(pg.locator(".party-member")).to_have_count(2)
        shot(pg, f"{size}-1-party-page")
        # take it off quick dial, and pick it again from Add
        pg.locator(".party-dial .toggle").click(); back(pg, size)
        expect(pg.locator(".qd-row", has_text="Cousins")).to_have_count(0)
        pg.get_by_role("button", name="+ Add person or party").click()
        add = pg.locator(".dial-add"); expect(add.locator(".party-person", has_text="Weekend Crew")).to_contain_text("On it")
        add.locator(".party-person", has_text="Cousins").locator("input").check(); shot(pg, f"{size}-2-quick-dial-add"); assert fits(pg)
        add.locator(".btn.primary").click()
        expect(pg.locator(".qd-row", has_text="Cousins")).to_have_count(1)
        # Friends: People | Parties, and + Add
        pg.goto(B + "/"); pg.wait_for_selector(".guild-logo", state="attached"); pg.wait_for_timeout(800)
        rail(pg, "friends"); pg.get_by_role("tab", name="Parties").click()
        expect(pg.locator(".party-row")).to_have_count(2 if size == "phone" else 3); shot(pg, f"{size}-3-friends-parties")
        pg.locator(".party-row", has_text="Cousins").locator(".qd-name").click(); expect(pg.locator(".party-page.full")).to_be_visible(); shot(pg, f"{size}-party-full"); back(pg, size)
        # quick dial: the same full pages, not a little card
        talk(pg); pg.locator(".qd-row", has_text="Sam").first.locator(".qd-name").click()
        expect(pg.locator(".friend-card h2")).to_have_text("Sam"); expect(pg.locator(".modal")).to_have_count(0); shot(pg, f"{size}-talk-profile"); back(pg, size)
        pg.locator(".qd-row", has_text="Cousins").first.locator(".qd-name").click(); expect(pg.locator(".party-page.full")).to_be_visible(); back(pg, size)
        rail(pg, "friends"); pg.get_by_role("tab", name="Parties").click()
        # a friend's name opens their profile, on a phone too (the list gets out of the way), and fits
        pg.get_by_role("tab", name="People").click(); pg.locator(".qd-row[data-uid]", has_text="Sam").locator(".qd-name, .grow").first.click()
        expect(pg.locator(".friend-card h2")).to_be_visible()
        if size == "phone":
            expect(pg.locator(".friends-head")).not_to_be_in_viewport(); shot(pg, "phone-friend-profile"); pg.click(".m-menu")
        pg.get_by_role("tab", name="Parties").click()
        pg.click(".friends-add-btn"); expect(pg.locator(".friends-add-modal .talk-way")).to_have_count(3); shot(pg, f"{size}-4-friends-add"); assert fits(pg)
        pg.click(".friends-invite"); pg.wait_for_selector("text=How many people")
        for _ in range(2): pg.click("[aria-label='More people']")
        pg.locator(".for-them", has_text="Make a party for them").locator(".toggle").click()
        pg.fill("[aria-label='Name of the party']", f"Neighbors {size}")
        shot(pg, f"{size}-5-invite"); assert fits(pg)
        pg.click(".modal button:has-text('Make invite link')"); expect(pg.locator("h2:has-text('Your invite link is ready')")).to_be_visible()
        expect(pg.locator(".modal")).to_contain_text("It works for 3 people")
        pg.click(".modal button:has-text('Done')")
        # the new party's page says which link is its own, and can cancel it
        pg.get_by_role("tab", name="Parties").click() if pg.get_by_role("tab", name="Parties").is_visible() else rail(pg, "friends")
        pg.locator(".party-row", has_text=f"Neighbors {size}").locator(".qd-name").click()
        expect(pg.locator(".link-card")).to_contain_text("Works for 3 more people"); shot(pg, f"{size}-6-party-link")
        pg.click(".link-card button:has-text('Cancel link')"); expect(pg.locator(".link-card")).to_have_count(0)
        assert not pg.errors, pg.errors
    # everyone else: the same page, nothing to edit
    sp = page(b, SAM, viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)
    talk(sp); sp.locator(".qd-row", has_text="Cousins").first.locator(".qd-name").click()
    expect(sp.locator(".party-page .party-hero .party-av img")).to_be_visible()
    expect(sp.locator(".party-page")).not_to_contain_text("Change picture")
    expect(sp.locator(".party-page")).not_to_contain_text("Delete party")
    expect(sp.locator(".link-card")).to_have_count(0)
    shot(sp, "phone-7-member")
    sp.click(".party-end button:has-text('Leave party')"); expect(sp.locator(".modal").last).to_contain_text("your messages in it will be deleted")
    # someone who may not invite: no invite choice anywhere
    ok(requests.put(B + "/api/admin/settings", headers=H(T), json={"member_invites": False}))
    sp = page(b, JO, viewport={"width": 1280, "height": 860})
    rail(sp, "friends"); sp.click(".friends-add-btn")
    expect(sp.locator(".friends-add-modal .talk-way")).to_have_count(2); expect(sp.locator(".friends-invite")).to_have_count(0)
    shot(sp, "computer-8-add-without-invite")
    assert not sp.errors, sp.errors
print("PARTY PAGES UI OK")
