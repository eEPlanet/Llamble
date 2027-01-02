# What's new in real browsers: the card after an update (once, not in the middle of something),
# Show me through every stop of every note, Settings → What's new, the note in News, and a
# Staffbench post about the same thing taking its place. Computer and phone.
# Needs LLAMBLE_WEB_DIR=client/dist and a voice server (LLAMBLE_LIVEKIT_BIN=fake_livekit.py). usage: whatsnew_ui_test.py http://127.0.0.1:8099 <data dir> [shots dir]
import json, os, re, sqlite3, sys, time, requests
from playwright.sync_api import sync_playwright, expect
B, DATA = sys.argv[1], sys.argv[2]
SHOTS = sys.argv[3] if len(sys.argv) > 3 else "/tmp/shots"
os.makedirs(SHOTS, exist_ok=True)
NOTES = {n["id"]: n for n in json.load(open(__file__.rsplit("/", 1)[0] + "/../client/src/whatsnew.json"))}
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None
s = ok(requests.post(B + "/api/setup", json={"username": "bran", "password": "demo-pass-123", "server_name": "Family"}))
O, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(O), json={"max_uses": 9}))["code"]
join = lambda u: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": u, "password": "demo-pass-123"}))["token"]
M, S, L, A = join("maya"), join("sam"), join("lee"), join("ana")
for t, n in ((O, "Bran"), (M, "Maya"), (S, "Sam")): ok(requests.patch(B + "/api/users/@me", headers=H(t), json={"display_name": n}))
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(O), json={"recipient_id": uid(M)}))["id"]
for a, b in ((O, M), (O, S), (M, S)): ok(requests.post(B + "/api/users/@me/channels", headers=H(a), json={"recipient_id": uid(b)}))
ok(requests.post(B + "/api/kids", headers=H(O), json={"username": "riley", "password": "kid-pass-123", "display_name": "Riley"}))
K = ok(requests.post(B + "/api/auth/login", json={"username": "riley", "password": "kid-pass-123"}))["token"]
ok(requests.post(f"{B}/api/admin/users/{uid(A)}/role", headers=H(O), json={"role": "admin"}))
sgid = ok(requests.post(B + "/api/guilds", headers=H(A), json={"name": "Book club"}))["guild"]["id"]  # Lee runs this one, once it's theirs
db = sqlite3.connect(DATA + "/llamble.db", timeout=10)
db.execute("UPDATE users SET created_at = created_at - 86400000"); db.commit()

with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM") or None)
    errors = []
    def page(tok, mobile=False):
        ctx = b.new_context(viewport={"width": 390, "height": 844} if mobile else {"width": 1280, "height": 800}, is_mobile=mobile, has_touch=mobile, device_scale_factor=2 if mobile else 1); ctx.set_default_timeout(8000)
        pg = ctx.new_page(); pg.on("pageerror", lambda e: errors.append(str(e)))
        pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/"); pg.wait_for_selector(".guildbar", state="attached")
        return pg
    shot = lambda pg, n: (pg.wait_for_timeout(350), pg.screenshot(path=f"{SHOTS}/{n}.png"))
    card = lambda pg: pg.locator(".wn-card")
    guide = lambda pg: pg.locator(".tut-card")

    def lit(pg, note, stop):
        """The card names this stop, and the spotlight is on the real thing, on screen, not under the card."""
        expect(guide(pg).locator("h3")).to_have_text(stop["title"]); pg.wait_for_timeout(500)
        spot, c = pg.locator(".tut-spot").bounding_box(), guide(pg).bounding_box()
        el = pg.locator(stop["at"]).locator("visible=true").first.bounding_box()
        vp = pg.viewport_size
        assert el and abs(spot["x"] + 6 - el["x"]) < 3 and abs(spot["y"] + 6 - el["y"]) < 3, (note, stop["title"], spot, el)
        assert c["x"] >= 0 and c["y"] >= 0 and c["x"] + c["width"] <= vp["width"] + 1 and c["y"] + c["height"] <= vp["height"] + 1, (note, stop["title"], "card off screen", c)
        assert -7 <= spot["y"] < vp["height"] - 40, (note, stop["title"], "spot off screen", spot)
        # the thing's own top line isn't covered by the card
        x, y = el["x"] + 4, el["y"] + 4
        assert not (c["x"] <= x <= c["x"] + c["width"] and c["y"] <= y <= c["y"] + c["height"]), (note, stop["title"], "covered", c, el)

    def tour(pg, note, prefix=None):
        stops = NOTES[note]["stops"]
        for i, st in enumerate(stops):
            lit(pg, note, st)
            if prefix: shot(pg, f"{prefix}-{note}-{i + 1}")
            guide(pg).get_by_role("button", name="Done" if i == len(stops) - 1 else "Next").click()
        expect(guide(pg)).to_have_count(0)

    # ---- Maya, a member, on a phone: two notes, neither about running the instance
    maya = page(M, True)
    expect(card(maya)).to_contain_text("3 new things"); expect(card(maya)).not_to_contain_text("Backups")
    shot(maya, "phone-card-two")
    card(maya).locator(".wn-row", has_text="Walkie").get_by_role("button").tap()
    tour(maya, "walkie", "phone")
    # Walkie is seen: what's left is a card about two things, then one
    expect(card(maya)).to_contain_text("2 new things")
    card(maya).locator(".wn-row", has_text="Party pages").get_by_role("button").tap(); tour(maya, "party-pages", "phone")
    expect(card(maya)).to_contain_text("one bell for everything"); shot(maya, "phone-card-one")
    card(maya).get_by_role("button", name="Show me").tap(); tour(maya, "silence", "phone")
    maya.wait_for_timeout(2500); expect(card(maya)).to_have_count(0)
    maya.reload(); maya.wait_for_selector(".guildbar", state="attached"); maya.wait_for_timeout(3000); expect(card(maya)).to_have_count(0)

    # ---- the owner, on a computer
    bran = page(O)
    expect(bran.locator(".user-panel .wn-dot")).to_be_visible()
    expect(card(bran)).to_contain_text("6 new things"); shot(bran, "pc-card-many")
    # a call comes in: it steps aside until that's over
    ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(M))); ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(M), json={}))
    expect(bran.locator(".call-screen")).to_be_visible(); expect(card(bran)).to_have_count(0)
    ok(requests.post(f"{B}/api/channels/{dm}/ring/end", headers=H(M), json={"reason": "cancelled"})); ok(requests.post(f"{B}/api/voice/leave", headers=H(M)))
    expect(bran.locator(".call-screen")).to_have_count(0)
    for x in bran.locator("[role=dialog] button[aria-label=Close], .call-missed button[title=Close]").all(): x.click()
    expect(card(bran)).to_be_visible()
    # a window opens over it: it steps aside, and comes back
    bran.locator("button[title='User Settings']").click(); expect(card(bran)).to_have_count(0)
    bran.keyboard.press("Escape"); expect(card(bran)).to_be_visible()
    # the other device says Got it: gone here too
    other = page(O, True); expect(card(other)).to_be_visible(); other.locator(".wn-foot button").tap()
    expect(card(bran)).to_have_count(0); expect(bran.locator(".user-panel .wn-dot")).to_have_count(0); other.close()
    # News on Home: what's been seen is gone from it
    news = lambda i: bran.locator(".hb-newspaper", has_text=NOTES[i]["headline"])
    for i in NOTES: expect(news(i)).to_have_count(0)
    # unseen ones are there (no card in the way), with the same button, and leave once read or dismissed
    def unsee(cards):
        db.execute("DELETE FROM whats_new_seen WHERE user_id = ?", (uid(O),)); db.commit()
        ok(requests.patch(B + "/api/whats-new", headers=H(O), json={"cards": cards})); bran.reload(); bran.wait_for_selector(".hb-newspaper")
    unsee(False)
    for i in NOTES: expect(news(i)).to_have_count(0 if i == "server-duties" else 1)
    news("walkie").scroll_into_view_if_needed(); shot(bran, "pc-news")
    news("silence").get_by_role("button", name="Got it").click(); expect(news("silence")).to_have_count(0)
    bran.reload(); bran.wait_for_selector(".hb-newspaper"); expect(news("silence")).to_have_count(0); expect(news("walkie")).to_have_count(1)
    news("walkie").get_by_role("button", name="Show me").click(); tour(bran, "walkie", "pc")
    expect(news("walkie")).to_have_count(0)
    ok(requests.patch(B + "/api/whats-new", headers=H(O), json={"cards": True}))
    # Settings → What's new: every note, every stop
    def open_page(pg):
        pg.locator("button[title='User Settings']").click(); pg.locator(".settings-nav button", has_text="What's new").click(); pg.wait_for_selector(".wn-page")
    for i in NOTES:
        if i == "server-duties": continue  # (the owner has the instance's own note about that)
        open_page(bran)
        if i == "walkie": expect(bran.locator(".wn-page .wn-row")).to_have_count(6); shot(bran, "pc-page")
        bran.locator(".wn-page .wn-row", has_text=NOTES[i]["short"]).get_by_role("button").click(); tour(bran, i, "pc" if i != "walkie" else None)
        if bran.locator(".settings").count(): bran.keyboard.press("Escape")
    # Back goes back, across pages too; Escape ends it and leaves the setting open; it's the real one
    open_page(bran); bran.locator(".wn-page .wn-row", has_text="Walkie").first.get_by_role("button").click()
    for _ in range(3): guide(bran).get_by_role("button", name="Next").click(); bran.wait_for_timeout(700)
    lit(bran, "walkie", NOTES["walkie"]["stops"][3]); guide(bran).get_by_role("button", name="Back").click(); lit(bran, "walkie", NOTES["walkie"]["stops"][2])
    guide(bran).get_by_role("button", name="Back").click(); lit(bran, "walkie", NOTES["walkie"]["stops"][1])
    bran.locator(".wk-who", has_text="Maya").get_by_role("button", name="Out loud").click(); bran.wait_for_timeout(600)
    assert "loud" in json.dumps(ok(requests.get(B + "/api/walkie", headers=H(O)))["prefs"]["places"])
    bran.keyboard.press("Escape"); expect(guide(bran)).to_have_count(0); expect(bran.locator(".wk-settings")).to_be_visible()
    # closing the page in the middle ends it
    bran.keyboard.press("Escape"); open_page(bran); bran.locator(".wn-page .wn-row", has_text="Silence").first.get_by_role("button").click()
    lit(bran, "silence", NOTES["silence"]["stops"][0]); guide(bran).get_by_role("button", name="Next").click(); lit(bran, "silence", NOTES["silence"]["stops"][1])
    bran.evaluate("document.querySelector('.settings-close').click()"); expect(guide(bran)).to_have_count(0)

    # ---- a Staffbench post about Walkie takes the note's place, with its button
    st = {"enabled": True, "fetched_at": 1, "error": None, "items": [
        {"id": "llamble:1", "scope": "llamble", "guild_id": None, "author": None, "title": "Walkie is here", "body": "We built it for families.", "image": None, "pinned": False, "created_at": int(time.time() * 1000), "edited_at": None, "important": False, "note": "walkie"},
        {"id": "llamble:2", "scope": "llamble", "guild_id": None, "author": None, "title": "Something newer", "body": "This version doesn't have it yet.", "image": None, "pinned": False, "created_at": int(time.time() * 1000) - 9e8, "edited_at": None, "important": False, "note": "not-here-yet"}]}
    bran.route("**/api/news/llamble", lambda route: route.fulfill(json=st)); unsee(False)
    post = bran.locator(".hb-newspaper", has_text="Walkie is here"); expect(post).to_have_count(1)
    expect(news("walkie")).to_have_count(0); expect(news("silence")).to_have_count(1)
    expect(bran.locator(".hb-newspaper", has_text="Something newer").get_by_role("button", name="Show me")).to_have_count(0)
    post.scroll_into_view_if_needed(); shot(bran, "pc-news-post")
    post.get_by_role("button", name="Show me").click(); lit(bran, "walkie", NOTES["walkie"]["stops"][0]); bran.keyboard.press("Escape")
    ok(requests.patch(B + "/api/whats-new", headers=H(O), json={"cards": True}))

    # ---- who gets what: an instance admin, someone who only runs a server, and a member (Maya, above)
    ana = page(A); expect(card(ana)).to_contain_text("4 new things"); expect(card(ana)).to_contain_text("Instance admins")
    for x in ("Backups", "Features", "on your server"): expect(card(ana)).not_to_contain_text(x)
    lee = page(L); expect(card(lee)).to_contain_text("3 new things"); expect(card(lee)).not_to_contain_text("duties")
    # the instance lets everyone make servers: told too, and shown where to make one
    allow = lambda who: ok(requests.put(B + "/api/admin/settings", headers=H(O), json={"guild_create": who}))
    allow("all"); lee.reload(); expect(card(lee)).to_contain_text("4 new things"); expect(card(lee)).to_contain_text("Server admins")
    card(lee).locator(".wn-row", has_text="on your server").get_by_role("button").click()
    lit(lee, "server-duties", {"at": ".new-server", "title": "It comes with a server"}); shot(lee, "pc-server-none-yet"); guide(lee).get_by_role("button", name="Done").click()
    # a limited member can't make one whatever the instance says, and has no Walkie: Silence and parties are theirs
    chat = next(x["limits"] for x in ok(requests.get(B + "/api/admin/restrict", headers=H(O)))["sets"] if x["id"] == "chat")
    rc = ok(requests.post(B + "/api/admin/restrict/invites", headers=H(O), json={"limits": {**chat, "servers": {gid: None}}}))["code"]
    G = ok(requests.post(B + "/api/auth/register", json={"invite": rc, "username": "guest", "password": "demo-pass-123"}))["token"]
    db.execute("UPDATE users SET created_at = created_at - 86400000 WHERE username = 'guest'"); db.commit()
    guest = page(G); expect(card(guest)).to_contain_text("2 new things"); open_page(guest); expect(guest.locator(".wn-page .wn-row")).to_have_count(2); guest.close()
    allow("admin"); ok(requests.patch(B + "/api/whats-new", headers=H(L), json={"seen": ["silence"]}))
    db.execute("DELETE FROM whats_new_seen WHERE id = 'server-duties'"); db.commit(); lee.reload(); lee.wait_for_timeout(2500); expect(card(lee)).not_to_contain_text("your server")
    code = ok(requests.post(f"{B}/api/guilds/{sgid}/invites", headers=H(A), json={"max_uses": 5}))["code"]
    ok(requests.post(f"{B}/api/invites/{code}", headers=H(L)))
    role = ok(requests.post(f"{B}/api/guilds/{sgid}/roles", headers=H(A), json={"name": "Staff"}))["id"]
    ok(requests.patch(f"{B}/api/guilds/{sgid}/roles/{role}", headers=H(A), json={"permissions": 1 << 8}))
    ok(requests.put(f"{B}/api/guilds/{sgid}/members/{uid(L)}/roles/{role}", headers=H(A)))
    # made staff there: told at once, and Show me opens that server's own page
    expect(card(lee)).to_contain_text("2 new things"); expect(card(lee)).to_contain_text("Server admins"); expect(card(lee)).not_to_contain_text("Instance"); shot(lee, "pc-card-server-admin")
    card(lee).locator(".wn-row", has_text="on your server").get_by_role("button").click(); lit(lee, "server-duties", NOTES["server-duties"]["stops"][0]); expect(lee.locator(".settings")).to_contain_text("Book club"); shot(lee, "pc-server-duties")
    guide(lee).get_by_role("button", name="Done").click(); expect(guide(lee)).to_have_count(0); ana.close(); lee.close()

    # ---- a kid isn't told about Walkie (a parent sets theirs)
    kid = page(K); expect(card(kid)).to_contain_text("One bell"); expect(card(kid)).not_to_contain_text("Walkie:"); shot(kid, "kid-card")
    # ---- Sam turned Walkie off: the note doesn't say it's on; and the card's switch
    ok(requests.patch(B + "/api/walkie", headers=H(S), json={"mode": "off"})); ok(requests.patch(B + "/api/whats-new", headers=H(S), json={"seen": ["silence", "party-pages"]}))
    sam = page(S); expect(card(sam)).to_contain_text("stays off"); expect(card(sam)).not_to_contain_text("on for you now"); shot(sam, "pc-card-walkie-off")
    ok(requests.patch(B + "/api/walkie", headers=H(S), json={"mode": "on"})); sam.reload(); expect(card(sam)).to_contain_text("on for you now"); shot(sam, "pc-card-walkie")
    ok(requests.patch(B + "/api/whats-new", headers=H(S), json={"cards": False})); expect(card(sam)).to_have_count(0); expect(sam.locator(".user-panel .wn-dot")).to_be_visible()
    open_page(sam); expect(sam.locator(".wn-new")).to_have_count(1); expect(sam.locator(".wn-page")).not_to_contain_text("Backups")
    sam.locator(".wn-page .toggle").click(); sam.wait_for_timeout(500); sam.keyboard.press("Escape"); expect(sam.locator(".user-panel .wn-dot")).to_have_count(0)
    # ---- Walkie off for the whole instance: its note goes away
    ok(requests.put(B + "/api/admin/features", headers=H(O), json={"walkie": False})); sam.reload(); open_page(sam); expect(sam.locator(".wn-page .wn-row")).to_have_count(2)
    # ---- the phone's page
    maya.reload(); maya.wait_for_selector(".guildbar", state="attached"); maya.locator(".m-menu").tap(); open_page(maya); shot(maya, "phone-page")
    assert not errors, errors
    b.close()
print("what's new: cards, tours, page, news and posts, on a computer and a phone")
