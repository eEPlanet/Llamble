# The Silence bell in real browsers, phone and computer: Silence all, choosing, the bar, turning
# it off, the settings page, Do Not Disturb. Needs LLAMBLE_WEB_DIR=client/dist and a voice server
# (LLAMBLE_LIVEKIT_BIN=fake_livekit.py). usage: silence_ui_test.py http://127.0.0.1:8099 [shots dir]
import os, sys, requests
from playwright.sync_api import sync_playwright, expect
B = sys.argv[1]; SHOTS = sys.argv[2] if len(sys.argv) > 2 else "/tmp/shots"; os.makedirs(SHOTS, exist_ok=True)
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None
s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "demo-pass-123", "server_name": "Family"})); M, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 9}))["code"]
join = lambda u: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": u, "password": "demo-pass-123"}))["token"]
D, S = join("dad"), join("sam")
for t, n in ((M, "Maya"), (D, "Dad"), (S, "Sam")): ok(requests.patch(B + "/api/users/@me", headers=H(t), json={"display_name": n}))
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(M), json={"recipient_id": uid(D)}))["id"]
ok(requests.post(B + "/api/users/@me/channels", headers=H(D), json={"recipient_id": uid(S)}))
ok(requests.post(B + "/api/parties", headers=H(M), json={"name": "Family", "user_ids": [uid(D), uid(S)]}))
get = lambda: ok(requests.get(B + "/api/silence", headers=H(D)))
def ring(on=True):
    if on: ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(M))); ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(M), json={}))
    else: ok(requests.post(f"{B}/api/channels/{dm}/ring/end", headers=H(M), json={"reason": "cancelled"})); ok(requests.post(f"{B}/api/voice/leave", headers=H(M)))
with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM") or None); errors = []
    def page(tok, vp, mobile):
        pg = b.new_context(viewport=vp, is_mobile=mobile, has_touch=mobile, device_scale_factor=2 if mobile else 1).new_page(); pg.on("pageerror", lambda e: errors.append(str(e)))
        pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/"); pg.wait_for_timeout(1500); return pg
    ph, pc = page(D, {"width": 390, "height": 844}, True), page(D, {"width": 1280, "height": 800}, False)
    for pg in (ph, pc):
        if pg is ph and pg.locator(".m-menu").is_visible(): pg.click(".m-menu"); pg.wait_for_timeout(300)
        pg.click("button[title^='Talk']"); pg.click(".msg-tab:has-text('Quick dial')"); pg.wait_for_timeout(300)
    shot = lambda pg, n: (pg.wait_for_timeout(350), pg.screenshot(path=f"{SHOTS}/sil-{n}.png"))
    bell, bar = ph.locator(".sil-bell"), ph.locator(".sil-bar")
    expect(bar).to_have_count(0); shot(ph, "1-bell"); shot(pc, "pc-bell")
    # two taps: everything for an hour, on the other device too
    bell.click(); expect(ph.locator(".sil-pop")).to_be_visible(); shot(ph, "2-popup"); ph.click("text=Silence all"); expect(ph.locator(".sil-pop")).to_have_count(0)
    expect(bar).to_contain_text("Everything silenced"); expect(bar).to_contain_text("Until "); expect(pc.locator(".sil-bar")).to_contain_text("Everything silenced"); expect(ph.locator(".user-panel-names")).to_contain_text("Silenced to")
    assert get()["what"] == {"calls": True, "walkie": "save", "messages": True, "other": True}
    ring(); ph.wait_for_timeout(700); assert ph.locator(".call-screen").count() == 0 and pc.locator(".call-screen").count() == 0; ring(False)
    bar.locator("text=Turn off").click(); expect(bar).to_have_count(0); expect(pc.locator(".sil-bar")).to_have_count(0)
    ring(); expect(pc.locator(".call-screen")).to_be_visible(); ring(False); expect(pc.locator(".call-screen")).to_have_count(0); expect(ph.locator(".call-screen")).to_have_count(0)
    # choose: it opens on what was picked last, and says what it will do
    bell.click(); ph.click("text=Choose what to silence"); go = ph.locator(".sil-go"); expect(go).to_have_text("Silence calls and Walkie"); shot(ph, "3-choose")
    ph.click(".sil-tick:has-text('Calls')"); ph.click(".sil-tick:has-text('Walkie')"); expect(go).to_be_disabled(); ph.click(".sil-tick:has-text('Messages')"); ph.click(".sil-tick:has-text('Walkie')")
    ph.click("text=Until I turn it off"); expect(go).to_have_text("Silence Walkie and messages"); go.click(); expect(bar).to_contain_text("Walkie and messages silenced"); expect(bar).to_contain_text("Until you turn it off"); shot(ph, "4-on")
    assert get()["until"] == -1 and get()["pick"]["messages"] and not get()["pick"]["calls"]
    # the popup says so too, and turns it off
    pc.click(".sil-bell"); expect(pc.locator(".sil-is")).to_contain_text("Walkie and messages silenced"); shot(pc, "pc-popup"); pc.keyboard.press("Escape"); expect(pc.locator(".sil-pop")).to_have_count(0)
    pc.click(".sil-bell"); pc.click(".sil-is >> text=Turn off"); expect(bar).to_have_count(0)
    # settings: a quiet time that's running now is named, and can be turned off just this once
    pc.click(".sil-bell"); pc.click("[aria-label='Silence settings']"); pg = pc.locator(".sil-settings"); expect(pg.locator(".wk-now")).to_contain_text("Nothing is silenced")
    pc.click("text=+ Add a quiet time"); pc.locator(".wk-edit input[type=time]").nth(0).fill("08:00"); pc.locator(".wk-edit input[type=time]").nth(1).fill("08:00"); shot(pc, "pc-edit"); pc.locator(".wk-edit button.primary").first.click()
    expect(pg.locator(".wk-now")).to_contain_text("Calls, Walkie and messages silenced. Nights: until"); expect(pg.locator(".perm-row:has-text('Nights')")).to_contain_text("Every day, all day. Calls, Walkie and messages")
    pc.locator(".wk-who:has-text('Maya') select").select_option("always"); pc.locator(".wk-who:has-text('Family') select").select_option("urgent"); shot(pc, "pc-settings")
    ring(); expect(ph.locator(".call-screen")).to_be_visible(); ring(False); expect(ph.locator(".call-screen")).to_have_count(0)
    pg.locator("button:has-text('Turn off')").click(); expect(pg.locator(".wk-now")).to_contain_text("Nothing is silenced"); expect(bar).to_have_count(0); assert get()["times"][0]["on"]
    pc.locator(".perm-row:has-text('Nights') >> text=Edit").click(); pc.click(".wk-edit >> text=Only ring"); pc.click(".sil-tick:has-text('Calls')"); pc.click(".sil-tick:has-text('Messages')"); pc.locator(".wk-edit button.primary").first.click(); expect(pg.locator(".perm-row:has-text('Nights')")).to_contain_text("Walkie only rings")
    pc.locator(".perm-row:has-text('Nights') >> text=Edit").click(); pc.click(".wk-edit >> text=Delete"); pc.keyboard.press("Escape")
    # Do Not Disturb is the same bell
    ph.click(".user-panel-me"); ph.click("text=Do Not Disturb"); expect(bar).to_contain_text("Your status is Do Not Disturb"); bar.locator("text=Turn off").click(); expect(bar).to_have_count(0); expect(ph.locator(".user-panel-names")).to_contain_text("Online")
    # what's off on the instance isn't offered
    ok(requests.put(B + "/api/admin/features", headers=H(M), json={"walkie": False})); ph.wait_for_timeout(500); bell.click(); ph.click("text=Choose what to silence"); expect(ph.locator(".sil-tick:has-text('Walkie')")).to_have_count(0)
    ph.click("[aria-label='Silence settings']"); expect(ph.locator(".sil-settings")).to_be_visible(); assert ph.evaluate("document.documentElement.scrollWidth <= innerWidth"); shot(ph, "phone-settings")
    assert not errors, errors
    b.close()
print("silence ui ok")
