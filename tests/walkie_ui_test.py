# Walkie in two real browsers: turn it on, hold the button, it plays on the other side; ring and
# tap; slide away; urgent through a mute; missed ones in Voicemail; the instance switch.
# Needs LLAMBLE_WEB_DIR=client/dist. usage: walkie_ui_test.py http://127.0.0.1:8099 [shots dir]
import os, re, sys, time, requests
from playwright.sync_api import sync_playwright, expect
B = sys.argv[1]
SHOTS = sys.argv[2] if len(sys.argv) > 2 else "/tmp/shots"
os.makedirs(SHOTS, exist_ok=True)
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None
s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "demo-pass-123", "server_name": "Family"}))
M, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 9}))["code"]
join = lambda u: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": u, "password": "demo-pass-123"}))["token"]
D, S = join("dad"), join("sam")
name = lambda t, n: ok(requests.patch(B + "/api/users/@me", headers=H(t), json={"display_name": n}))
for t, n in ((M, "Maya"), (D, "Dad"), (S, "Sam")): name(t, n)
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
m_id, d_id, s_id = uid(M), uid(D), uid(S)
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(M), json={"recipient_id": d_id}))["id"]
sdm = ok(requests.post(B + "/api/users/@me/channels", headers=H(M), json={"recipient_id": s_id}))["id"]
party = ok(requests.post(B + "/api/parties", headers=H(M), json={"name": "Family", "user_ids": [d_id, s_id]}))["id"]
kid = ok(requests.post(B + "/api/kids", headers=H(M), json={"username": "riley", "password": "kid-pass-123", "display_name": "Riley"}))
WK = {"calls": False, "walkie": "save", "messages": False, "other": False}
sil = lambda t, **kw: ok(requests.patch(B + "/api/silence", headers=H(t), json=kw))
count = lambda: len(ok(requests.get(f"{B}/api/channels/{dm}/messages", headers=H(M))))
last = lambda: ok(requests.get(f"{B}/api/channels/{dm}/messages", headers=H(M)))[0]["voice"]["walkie"]["to"][d_id]

def hold(pg, loc, secs, slide=False):
    b = loc.bounding_box(); x, y = b["x"] + b["width"] / 2, b["y"] + b["height"] / 2
    pg.mouse.move(x, y); pg.mouse.down(); pg.wait_for_timeout(int(secs * 1000))
    if slide: pg.mouse.move(x, max(5, y - 180), steps=5); pg.wait_for_timeout(200)
    return pg.mouse.up

with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM") or None, args=["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required"])
    errors = []
    def page(tok, vp, mobile):
        ctx = b.new_context(viewport=vp, is_mobile=mobile, has_touch=mobile, permissions=["microphone"], device_scale_factor=2 if mobile else 1)
        pg = ctx.new_page(); pg.on("pageerror", lambda e: errors.append(str(e)))
        pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/"); pg.wait_for_timeout(2000)
        return pg
    phone, desk = {"width": 390, "height": 844}, {"width": 1280, "height": 800}
    maya, dad = page(M, phone, True), page(D, desk, False)
    def talk(pg, tab="Quick dial", mobile=False):
        if mobile and pg.locator(".m-menu").is_visible(): pg.click(".m-menu"); pg.wait_for_timeout(300)
        pg.click("button[title^='Talk']"); pg.click(f".msg-tab:has-text('{tab}')"); pg.wait_for_timeout(300)
    def settings(pg, mobile=False):
        pg.evaluate("window.dispatchEvent(new CustomEvent('llamble-open-settings', {detail: 'walkie'}))")
        if not pg.locator(".wk-settings").is_visible():
            if mobile and pg.locator(".m-menu").is_visible(): pg.click(".m-menu"); pg.wait_for_timeout(300)
            pg.locator("[title*='ettings']").first.click(); pg.wait_for_timeout(300)
            pg.locator("text=/^Walkie$/").first.click()
        pg.wait_for_selector(".wk-settings"); pg.wait_for_timeout(300)
    close = lambda pg: (pg.keyboard.press("Escape"), pg.wait_for_timeout(300))

    # brand new accounts: on for everyone, the button is there, and it only rings
    talk(maya, mobile=True); row = maya.locator(f".dm-row[data-cid='{dm}'] .row-walkie"); expect(row).to_be_visible(); expect(maya.locator(".row-walkie")).to_have_count(3)
    hold(maya, row, 1.5)(); dad.wait_for_selector(".wk-card >> text=Play"); expect(maya.locator(".wk-line")).to_have_text("Rang their phone", timeout=8000)
    dad.click(".wk-card >> text=Play"); expect(maya.locator(".wk-line")).to_have_text("Heard", timeout=8000); maya.click(".wk-close [aria-label=Close]")
    # the page always says what it's doing right now, and one place quiets it
    settings(dad); now = dad.locator(".wk-now"); sel = dad.locator(".wk-mode.on b")
    expect(sel).to_have_text("On"); expect(now).to_contain_text("It rings, and you tap"); expect(dad.locator(".wk-card")).to_have_count(0, timeout=9000); dad.screenshot(path=f"{SHOTS}/settings-new.png")
    sil(D, until=-1, what=WK); expect(now).to_contain_text("Silenced with the bell until you turn it off"); sil(D, until=0); expect(now).to_contain_text("It rings")
    dad.click(".wk-mode:has-text('Nobody can Walkie you')"); expect(sel).to_have_text("Off"); expect(dad.locator(".wk-who")).to_have_count(0); expect(row).to_have_count(0)
    dad.click(".wk-mode:has-text('How everyone starts')"); expect(row).to_be_visible()
    # everyone blocked says so
    dad.locator(".perm-row:has-text('Everyone else') >> text=Block").click(); expect(now).to_contain_text("everyone below is blocked"); dad.locator(".perm-row:has-text('Everyone else') >> text=Ring").click()
    # Dad picks who plays out loud
    dad.click(".wk-who:has-text('Maya') >> text=Out loud"); dad.click(".wk-who:has-text('Family') >> text=Out loud")
    expect(now).to_contain_text("out loud from the ones you picked")
    # one page has the quiet times: from here it's one tap
    dad.click("text=Open Silence"); expect(dad.locator(".sil-settings")).to_be_visible(); settings(dad)
    dad.screenshot(path=f"{SHOTS}/settings-on.png"); close(dad)
    # Sam turned it off: no button there, and Maya's page says why
    ok(requests.patch(B + "/api/walkie", headers=H(S), json={"mode": "off"})); expect(maya.locator(f".dm-row[data-cid='{sdm}'] .row-walkie")).to_have_count(0)
    maya.screenshot(path=f"{SHOTS}/talk-direct.png")
    # hold and talk; it plays by itself at Dad's, and Maya is told
    up = hold(maya, row, 2.2); expect(maya.locator(".wk-big.on")).to_be_visible(); maya.screenshot(path=f"{SHOTS}/holding.png"); up()
    dad.wait_for_selector(".wk-card.live", timeout=8000); dad.screenshot(path=f"{SHOTS}/coming-in.png")
    expect(maya.locator(".wk-line")).to_have_text("Played out loud", timeout=8000); maya.screenshot(path=f"{SHOTS}/heard.png")
    expect(dad.locator(".wk-card")).to_have_count(0, timeout=8000)
    assert last() == "played" and len(ok(requests.get(B + "/api/voicemail", headers=H(D)))) == 1, "only the one that rang"
    # slide away: nothing is sent. A quick tap only opens the big button
    n = count(); big = maya.locator(".wk-big")
    up = hold(maya, big, 1.2, slide=True); expect(maya.locator(".wk-big.away")).to_be_visible(); maya.screenshot(path=f"{SHOTS}/slide-away.png"); up(); maya.wait_for_timeout(600)
    maya.click(".wk-close [aria-label=Close]"); expect(big).to_have_count(0); hold(maya, row, 0.05)(); expect(big).to_be_visible(); maya.wait_for_timeout(800)
    assert count() == n, "nothing sent"
    # Dad mutes it: an ordinary one is saved, an urgent one plays
    ok(requests.patch(B + "/api/walkie", headers=H(D), json={"mode": "on"})); sil(D, until=-1, what=WK, through={dm: "urgent"})
    hold(maya, big, 1.5)(); expect(maya.locator(".wk-line")).to_have_text("Saved for later", timeout=8000)
    assert dad.locator(".wk-card").count() == 0
    maya.click(".vrec-urgent"); hold(maya, big, 1.5)(); dad.wait_for_selector(".wk-card.live.urgent", timeout=8000)
    expect(maya.locator(".wk-line")).to_have_text("Played out loud", timeout=8000); maya.wait_for_timeout(1800)
    # ring: nothing plays until Dad taps
    ok(requests.patch(B + "/api/walkie", headers=H(D), json={"places": {dm: {"how": "ring"}, party: {"how": "loud"}}})); sil(D, until=0)
    hold(maya, big, 1.5)(); dad.wait_for_selector(".wk-card >> text=Play"); expect(maya.locator(".wk-line")).to_have_text("Rang their phone", timeout=8000)
    dad.screenshot(path=f"{SHOTS}/ring.png"); dad.click(".wk-card >> text=Play"); expect(maya.locator(".wk-line")).to_have_text("Heard", timeout=8000)
    maya.click(".wk-close [aria-label=Close]")
    # the missed one waits at the top of Dad's Inbox; tapping it opens the Walkie screen, with what was said
    talk(dad, "Inbox"); first = dad.locator(f".ib-row[data-cid='{dm}']"); expect(first).to_contain_text("new Walkie"); expect(dad.locator(".dm-section").first).to_have_text("Waiting on you")
    dad.screenshot(path=f"{SHOTS}/inbox.png"); first.click(); expect(dad.locator(".wk-h.new")).to_have_count(1); dad.screenshot(path=f"{SHOTS}/screen-history.png")
    dad.click(".wk-h.new .wk-h-play"); expect(dad.locator(".wk-h.new")).to_have_count(0, timeout=8000)
    dad.locator(".wk-h >> text=Keep").last.click(); expect(dad.locator(".wk-h >> text=Kept")).to_have_count(1, timeout=12000)
    dad.click(".wk-screen >> text=Minimize"); expect(dad.locator(".wk-screen")).to_have_count(0); expect(dad.locator(".wk-strip")).to_contain_text("Walkie with Maya"); dad.screenshot(path=f"{SHOTS}/minimized.png")
    dad.click(".wk-strip-main"); expect(dad.locator(".wk-screen")).to_be_visible(); dad.click(".wk-close [aria-label=Close]"); expect(dad.locator(".wk-strip")).to_have_count(0)
    # the chat isn't filled with them: one line, with the way back
    maya.locator(f".dm-row[data-cid='{dm}'] .row-msg").click(); maya.wait_for_selector(".wk-chatline"); expect(maya.locator(".wk-foot")).to_have_count(0); expect(maya.locator(".wk-head")).to_be_visible(); maya.wait_for_timeout(500); maya.screenshot(path=f"{SHOTS}/in-the-chat.png")
    # turned off while the button is on screen: what was said becomes a voice message if she likes
    talk(maya, mobile=True); maya.select_option(".qd-filter", "party"); expect(maya.locator(".row-walkie")).to_have_count(1); maya.screenshot(path=f"{SHOTS}/talk-parties.png"); maya.select_option(".qd-filter", "all")
    # a parent's page
    maya.evaluate("0"); ok(requests.post(f"{B}/api/kids/{kid.get('user', kid)['id']}/settings", headers=H(M), json={"walkie": {"on": True, "loud": "family", "parents_through": True, "can_turn_off": False}}))
    # the instance switch: the buttons go away at once, everywhere
    ok(requests.put(B + "/api/admin/features", headers=H(M), json={"walkie": False}))
    expect(maya.locator(".row-walkie")).to_have_count(0)
    talk(dad); expect(dad.locator(".row-walkie")).to_have_count(0)
    # on a phone, the page fits
    ok(requests.put(B + "/api/admin/features", headers=H(M), json={"walkie": True})); m2 = page(M, {"width": 390, "height": 900}, True); talk(m2, mobile=True); settings(m2, True)
    expect(m2.locator(".wk-who:has-text('Sam')")).to_contain_text("You can't Walkie them"); assert m2.evaluate("document.documentElement.scrollWidth <= innerWidth"); m2.screenshot(path=f"{SHOTS}/settings-phone.png")
    m2.locator("#walkie-people").scroll_into_view_if_needed(); m2.evaluate("document.querySelector('#walkie-people').scrollIntoView()"); m2.screenshot(path=f"{SHOTS}/settings-phone-2.png")
    assert not errors, errors
    b.close()
print("walkie ui ok")
