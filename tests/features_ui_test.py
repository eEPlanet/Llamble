# Settings, Features in the app, in a browser: the page, the check before something goes, and what
# is left for everyone else. Open apps change by themselves. The case Bran asked for (games on;
# DMs, parties and voice off), a lobby without voice, a kid with only their parents, and
# everything back again. On a computer and a phone.
# Needs LLAMBLE_WEB_DIR and LLAMBLE_STORE_URL=http://127.0.0.1:8188; pictures go to $SHOTS. Args: base_url
import os, re, sys
import requests
from playwright.sync_api import sync_playwright, expect
import fake_store

B = sys.argv[1]
OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)
H = lambda t: {"Authorization": "Bearer " + t}


def ok(r):
    assert r.status_code < 300, (r.request.url, r.status_code, r.text[:300]); return r.json() if r.text else None


get = lambda t, p: ok(requests.get(B + p, headers=H(t)))
post = lambda t, p, j=None: ok(requests.post(B + p, headers=H(t), json=j))
s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Game Night"}))
MOM, GN = s["token"], s["guild_id"]
mom_id = get(MOM, "/api/users/@me")["id"]
code = post(MOM, f"/api/guilds/{GN}/invites", {"max_uses": 9})["code"]


def join(u):
    j = ok(requests.post(B + "/api/auth/register", json={"invite": code, "username": u, "display_name": u.title(), "password": "pass-word-123"})); return j["token"], j["user"]["id"]


SAM, sam = join("sam"); RILEY, riley = join("riley")
post(SAM, "/api/friends", {"user_id": riley}); ok(requests.put(B + f"/api/friends/{sam}", headers=H(RILEY)))
post(MOM, "/api/kids", {"username": "max", "display_name": "Max", "password": "kid-pass-123"})
MAX = ok(requests.post(B + "/api/auth/login", json={"username": "max", "password": "kid-pass-123"}))["token"]
dm = post(SAM, "/api/users/@me/channels", {"recipient_id": riley})["id"]; post(RILEY, f"/api/channels/{dm}/messages", {"content": "See you at eight"})
crew = post(MOM, "/api/parties", {"name": "Weekend Crew", "user_ids": [sam, riley]})["id"]; post(RILEY, f"/api/channels/{crew}/messages", {"content": "Pizza first"})
for kind, name in (("voice", "Hangout"), ("stage", "Quiz show"), ("watch", "Movie Night")): post(MOM, f"/api/guilds/{GN}/channels", {"kind": kind, "name": name})
fake_store.start(8188)
assert "Linked" in requests.get(post(MOM, "/api/games/admin/link", {"server": B})["url"]).text
PK = "rt.race"
m = {"id": PK, "name": "Kart Race", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
     "games": [{"id": "race", "name": "Kart Race", "slots": {"min": 1, "max": 4}, "kids_ok": True, "server": "dedicated", "spectate": {"allowed": True, "modes": ["feed"]}, "options": []}],
     "client": {"web": "client/web/index.html"},
     "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/dot-server"}, "rt": {"input_hz": 20, "snap_hz": 10}, "warm": "on_start"}}
files = {"server/linux/dot-server": open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=fake_store.signed_package(m, files)))


def page(b, tok, **kw):
    pg = b.new_context(**kw).new_page(); pg.errors = []
    pg.on("pageerror", lambda e: pg.errors.append(str(e)))
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/")
    pg.wait_for_selector(".guild-logo", state="attached", timeout=15000); pg.wait_for_timeout(1000)
    return pg


sw = lambda pg, k: pg.locator(f"[data-feature='{k}'] .toggle")
gone = lambda pg, sel: expect(pg.locator(sel)).to_have_count(0, timeout=10000)
there = lambda pg, sel: expect(pg.locator(sel).first).to_be_attached(timeout=10000)
tabs = lambda pg, *names: expect(pg.locator(".msg-tab")).to_have_text([re.compile(rf"^{n}\d*$") for n in names])  # (a number: unread)
TALK, SPACE = "[data-tut='talk']", lambda n: f".channel:has-text('{n}')"
shot = lambda pg, n: pg.screenshot(path=f"{OUT}/{n}.png")


def tall(pg, sel, name):
    size = pg.viewport_size; h = pg.evaluate(f"document.querySelector('{sel}').scrollHeight")
    pg.set_viewport_size({"width": size["width"], "height": max(size["height"], int(h * 1.05) + 80)}); pg.wait_for_timeout(300); shot(pg, name); pg.set_viewport_size(size)


def features(pg):
    if not pg.locator("[title='User Settings']").first.is_visible(): pg.click(".m-menu")
    pg.locator("[title='User Settings']").first.click()
    pg.get_by_text("Features", exact=True).first.click(); pg.wait_for_selector("h2:has-text('Features on this instance')")


def save(pg, confirm=None):
    pg.click(".ft-foot button")
    if confirm: pg.wait_for_selector(f"h2:has-text('{confirm}')"); return
    expect(pg.locator(".ft-foot button")).to_be_disabled()


with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM") or None)
    big = {"width": 1280, "height": 860}
    mom, sa, kid = page(b, MOM, viewport=big), page(b, SAM, viewport=big), page(b, MAX, viewport=big)
    ph = page(b, RILEY, viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)

    # everything on: it's all there, and only the Master Admin has the page
    there(sa, TALK); sa.click(TALK); tabs(sa, "Quick dial", "Inbox")
    sa.click(".dm-row:has-text('Riley') .row-msg"); there(sa, ".chat-header [title^='Call Riley']"); there(sa, "text=See you at eight")
    sa.click("[title='User Settings']"); sa.wait_for_selector("text=My Account"); assert sa.get_by_text("Features", exact=True).count() == 0; sa.keyboard.press("Escape")

    # one off: the check says what happens; Cancel changes nothing
    features(mom); assert all("on" in sw(mom, k).get_attribute("class").split() for k in ("dms", "parties", "calls", "voice_rooms", "games"))
    gone(mom, "[data-feature='dms_parents']"); sw(mom, "dms").click(); there(mom, "[data-feature='dms_parents']")
    save(mom, "Turn off DMs?"); expect(mom.locator(".confirm-points li")).to_have_count(4); mom.wait_for_timeout(500); shot(mom, "3-before-it-goes")
    mom.locator(".modal").last.get_by_text("Cancel").click(); there(mom, "h2:has-text('Features on this instance')"); assert get(MOM, "/api/admin/features")["on"]["dms"] is True
    # Bran's case: DMs, parties and voice rooms off, games on
    sw(mom, "parties").click(); sw(mom, "voice_rooms").click()
    assert sw(mom, "calls").is_disabled(); tall(mom, ".settings-body", "1-features")
    save(mom, "Turn off 3 features?"); mom.locator(".modal").last.locator("button.red").click(); expect(mom.locator(".confirm-points")).to_have_count(0)
    on = get(MOM, "/api/admin/features")["on"]; assert not (on["dms"] or on["parties"] or on["voice_rooms"]) and on["games"] and on["calls"], on
    there(mom, "h2:has-text('Features on this instance')"); expect(mom.locator(".ft-foot button")).to_be_disabled()

    # Sam had the DM open: it goes by itself, and so do Talk and the voice spaces. Play and chat stay.
    gone(sa, TALK); gone(sa, "text=See you at eight"); sa.click(".guild-logo"); there(sa, ".sidebar .channel:has-text('Play')"); gone(sa, ".game-hub-btn")
    sa.click(".guild-btn[title='Game Night']"); there(sa, SPACE("general")); gone(sa, SPACE("Hangout")); there(sa, SPACE("Quiz show")); there(sa, SPACE("Movie Night"))
    sa.locator(SPACE("general")).first.click(); sa.wait_for_selector(".composer textarea"); sa.fill(".composer textarea", "Anyone up for a race?"); sa.keyboard.press("Enter"); there(sa, ".chat >> text=Anyone up for a race?")
    sa.wait_for_timeout(500); shot(sa, "4-what-members-see")
    sa.click("[data-tut='friends']"); sa.locator(".dm-row:has-text('Riley')").first.click(); there(sa, ".friend-actions"); gone(sa, ".friend-actions >> text=/Message|Call|Start a party/"); shot(sa, "5-a-friend")
    there(sa, ".friend-actions >> text=Pin")
    # making a server offers only what's left
    mom.keyboard.press("Escape"); mom.click("[title='Create a server']"); expect(mom.locator(".start-tile b", has_text="Chat")).to_have_count(1); gone(mom, ".start-tile:has-text('Voice & Video')"); there(mom, ".start-tile:has-text('Show')"); mom.keyboard.press("Escape")

    # Max, a kid, keeps Talk, with only their parent, before a first message too. No call button.
    there(kid, TALK); kid.click(TALK); tabs(kid, "Quick dial", "Inbox"); expect(kid.locator(".dm-row")).to_have_count(1); there(kid, "text=Only parents.")
    kid.click(".dm-row:has-text('Mom') .row-msg"); kid.wait_for_selector(".composer textarea"); kid.fill(".composer textarea", "Can I play one more?"); kid.keyboard.press("Enter")
    gone(kid, ".row-call"); gone(kid, ".chat-header [title^='Call']"); there(kid, ".chat >> text=Can I play one more?"); kid.wait_for_timeout(300); shot(kid, "6-a-kid")
    there(mom, TALK); mom.click(TALK); mom.click(".dm-row:has-text('Max') .row-msg"); there(mom, "text=Can I play one more?")

    # a lobby: voice of its own, then none, always its chat
    sa.click(".guild-logo"); sa.click(".sidebar .channel:has-text('Play')"); sa.wait_for_selector(".game-hub-btn, .tile-art"); assert post(SAM, "/api/games/call", {"package": PK, "msg": {"op": "host", "game": "race"}})["ok"]
    sa.locator(".game-hub-btn").first.click(); there(sa, ".lobby-voices"); there(sa, ".lobby-side")
    features(mom); sw(mom, "lobby_voice").click(); save(mom, "Turn off voice in game lobbies?"); mom.locator(".modal").last.locator("button.red").click()
    gone(sa, ".lobby-voices"); there(sa, ".lobby-side"); box = sa.locator(".lobby-cols input[placeholder], .lobby-cols textarea").last
    box.fill("Ready when you are"); box.press("Enter"); there(sa, ".lobby-cols >> text=Ready when you are"); sa.wait_for_timeout(300); shot(sa, "7-lobby")

    # the phone: the same, and the page itself in one column
    ph.wait_for_timeout(500); gone(ph, TALK)
    mp = page(b, MOM, viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)
    features(mp); assert mp.evaluate("document.documentElement.scrollWidth <= innerWidth"); tall(mp, ".settings-body", "2-features-phone")

    # back on: everything is where it was
    for k in ("dms", "parties", "voice_rooms", "lobby_voice"): sw(mom, k).click()
    save(mom); there(sa, TALK); there(sa, ".lobby-voices"); sa.click(TALK); sa.click(".msg-tab:has-text('Quick dial')"); sa.click(".dm-row:has-text('Riley') .row-msg"); there(sa, "text=See you at eight"); there(sa, ".row-call")
    sa.select_option(".qd-filter", "party"); sa.click(".dm-row:has-text('Weekend Crew') .row-msg"); there(sa, "text=Pizza first")
    # calls alone: chats stay, their call buttons and voicemail go
    sw(mom, "calls").click(); sw(mom, "walkie").click(); sw(mom, "games").click(); sw(mom, "apps").click(); save(mom, "Turn off 4 features?"); mom.locator(".modal").last.locator("button.red").click()
    gone(sa, ".row-call"); gone(sa, ".chat-header button:has-text('Call')"); tabs(sa, "Quick dial", "Inbox"); gone(sa, ".game-hub-btn")
    there(sa, "text=Pizza first"); sa.click(".guild-logo"); gone(sa, ".channel:has-text('Apps')"); gone(sa, ".sidebar .channel:has-text('Play')")
    assert not mom.errors + sa.errors + kid.errors + ph.errors + mp.errors, (mom.errors, sa.errors, kid.errors, ph.errors, mp.errors)
print("features_ui ok")
