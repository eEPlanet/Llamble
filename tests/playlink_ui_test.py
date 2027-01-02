# Llamble Play from the normal app: the first screen (join, start my own, skip and just play),
# signing in to Play from the app (browser + number + yes), the Play page's three groups, moving
# to Play and back with both sign-ins kept, and Play's sign-out never touching your own Llamble's.
# Starts its own two servers. Usage: playlink_ui_test.py <server binary>   (pictures go to $SHOTS)
import json, os, subprocess, sys, tempfile, time, requests
from playwright.sync_api import sync_playwright
import fake_store

BIN = os.path.abspath(sys.argv[1])
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.environ.get("SHOTS", "/tmp/shots")
os.makedirs(OUT, exist_ok=True)
HOME, PLAY = "http://127.0.0.1:8099", "http://127.0.0.1:8093"
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

fake_store.start(8188)
procs = []
def serve(base, **env):
    d = tempfile.mkdtemp()
    e = {**os.environ, "LLAMBLE_SKIP_TUTORIAL": "1", "LLAMBLE_DATA": d, "LLAMBLE_BIND": base[7:], "LLAMBLE_LIVEKIT_BIN": "/nonexistent",
         "LLAMBLE_STORE_URL": "http://127.0.0.1:8188", "LLAMBLE_WEB_DIR": os.path.join(HERE, "../client/dist"), **env}
    procs.append(subprocess.Popen([BIN], env=e, stdout=open(d + "/log", "w"), stderr=subprocess.STDOUT))
    for _ in range(60):
        try:
            requests.get(base + "/api/info", timeout=1); break
        except requests.RequestException:
            time.sleep(0.25)
    tok = ok(requests.post(base + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Pine Grove"}))["token"]
    link = ok(requests.post(base + "/api/games/admin/link", headers=H(tok), json={"server": base}))["url"]
    requests.get(requests.get(link, allow_redirects=False).headers["location"])
    return tok

def add(base, tok, pid, name):
    g = {"id": "ttt", "name": name + " match", "slots": {"min": 2, "max": 2}, "kids_ok": True, "server": "referee", "options": []}
    m = {"id": pid, "name": name, "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1, "games": [g],
         "client": {"web": "client/web/index.html"}, "server": {"type": "native", "protocol": "referee-jsonl/1", "builds": {"linux-x64": "server/linux/ref"}}}
    files = {"server/linux/ref": open(os.path.join(HERE, "fake_referee.py"), "rb").read(), "client/web/index.html": b"<!doctype html><title>x</title>"}
    ok(requests.post(base + "/api/games/packages", headers=H(tok), data=fake_store.signed_package(m, files)))

# the desktop app as the page sees it, with links that open outside kept for the test
APP = """
window.llambleNative = new Proxy({platform: 'win32'}, {get: (t, k) => k in t ? t[k] : typeof k === 'string' && /^on[A-Z]/.test(k) ? () => () => {} : ['version','setUnread','flash','focus','isFocused','setTitle'].includes(k) ? async () => true : undefined});
window.opened = []; window.open = (u) => { window.opened.push(u); return null; };
"""
def play_page(pg):
    """Play is in the Home menu."""
    if not pg.locator(".guild-logo").is_visible(): pg.locator(".m-menu").first.click()
    pg.locator(".guild-logo").click()
    pg.locator(".sidebar .channel", has_text="Play").click()

try:
    home, play = serve(HOME), serve(PLAY, LLAMBLE_PLAY="1", LLAMBLE_PLAY_SIGNUPS_PER_DAY="9")
    add(HOME, home, "both.game", "Both Game")
    add(PLAY, play, "both.game", "Both Game")
    add(PLAY, play, "play.only", "Moon Miners")
    p = sync_playwright().start()
    if True:
        b = p.chromium.launch()
        def app(phone=False):
            ctx = b.new_context(viewport={"width": 390, "height": 800} if phone else {"width": 1280, "height": 820})
            ctx.add_init_script(APP)
            # the usual address isn't there in a test
            ctx.route("https://play.llamble.com/**", lambda r: r.abort())
            pg = ctx.new_page(); pg.errors = []
            pg.on("pageerror", lambda e: pg.errors.append(str(e)))
            pg.goto(HOME + "/"); pg.wait_for_timeout(1500)
            return pg
        shot = lambda pg, n: pg.screenshot(path=f"{OUT}/link-{n}.png")
        ls = lambda pg, k: pg.evaluate(f"localStorage.getItem('{k}')")
        def address(pg, what):
            """testers only: five quick taps on the picture (or the Play page's title)"""
            assert pg.locator(".play-address").count() == 0
            for _ in range(5): pg.locator(what).click()
            pg.locator(".play-address input").fill("127.0.0.1:8093")
            pg.get_by_role("button", name="Use it").click(); pg.wait_for_timeout(1200)
        def yes(pg, email):
            """the person's browser: the store signs them in, they compare the number and say yes"""
            fake_store.next_account["email"] = email
            pg.locator(".play-code-n").wait_for(timeout=5000)
            html = requests.get(pg.evaluate("window.opened.at(-1)")).text
            n = pg.locator(".play-code-n").inner_text()
            assert n in html, (n, html[-900:])
            requests.post(PLAY + "/api/play/signin/confirm", data={"confirm": html.split('name="confirm" value="')[1].split('"')[0]})

        # ---- a new person, no Llamble: Play isn't offered while it isn't there
        pg = app()
        assert pg.locator(".first-run").count() == 1
        assert pg.get_by_text("Skip for now, just play").count() == 0 and pg.get_by_text("address:").count() == 0
        address(pg, ".login-logo")
        pg.get_by_text("Skip for now, just play").click(); pg.wait_for_timeout(300)
        pg.evaluate("document.querySelector('.play-address').style.display = 'none'"); shot(pg, "1-first-screen")
        reg, box = pg.get_by_role("button", name="Register a new account"), pg.get_by_label("Invite code")
        # registering needs a good invite code while sign-ups are closed
        reg.click(); assert pg.get_by_text("Paste your invite code first").count() == 1
        box.fill("nope-nope"); reg.click(); assert pg.get_by_text('Tick "I am 18 or over" first').count() == 1
        pg.get_by_text("I am 18 or over", exact=True).click()
        reg.click(); pg.get_by_text("That invite code isn't valid").wait_for(timeout=4000)
        assert pg.evaluate("window.opened.length") == 0
        # logging in asks for nothing, and says so when the account was never here
        pg.get_by_role("button", name="Log in", exact=True).click(); pg.locator(".play-code-n").wait_for(timeout=5000)
        assert "new=1" not in pg.evaluate("window.opened.at(-1)")
        fake_store.next_account["email"] = "nora@example.com"; requests.get(pg.evaluate("window.opened.at(-1)"))
        pg.get_by_text("invite only while we test it").wait_for(timeout=6000)
        inv = ok(requests.post(PLAY + "/api/admin/invites", headers=H(play), json={"max_uses": 1}))["code"]
        box.fill(f"{PLAY}/invite/{inv}"); reg.click(); pg.locator(".play-code-n").wait_for(timeout=5000); shot(pg, "2-number")
        assert pg.evaluate("window.opened.at(-1)").endswith("&new=1")
        yes(pg, "nora@example.com")
        pg.locator(".play-shell").wait_for(timeout=10000); pg.wait_for_timeout(800)
        assert pg.get_by_role("button", name="Join a Llamble").count() == 1
        shot(pg, "3-just-play")
        # joining a Llamble later
        pg.get_by_role("button", name="Join a Llamble").click(); pg.wait_for_timeout(1500)
        assert pg.get_by_text("Server address").is_visible() and json.loads(ls(pg, "llamble.play"))["token"]
        pg.locator(".login-back").click(); pg.wait_for_timeout(1200)
        pg.get_by_text("Skip for now, just play").click()  # still signed in to Play: straight there
        pg.locator(".play-shell").wait_for(timeout=10000)
        assert not pg.errors, pg.errors

        # ---- a normal Llamble's own invite page still makes an account there
        inv = ok(requests.post(HOME + "/api/admin/invites", headers=H(home), json={"max_uses": 1}))["code"]
        web = b.new_context().new_page(); web.goto(f"{HOME}/invite/{inv}")
        web.get_by_label("Username").fill("otto"); web.locator("input[type=password]").fill("pass-word-123")
        web.get_by_role("button", name="Create Account").click(); web.locator(".guildbar").wait_for(timeout=10000)

        # ---- someone on a Llamble
        pg = app()
        pg.get_by_text("Join a Llamble", exact=True).click()
        pg.locator("input").nth(0).fill("127.0.0.1:8099")
        pg.get_by_label("Username").fill("boss"); pg.locator("input[type=password]").fill("master-pass1")
        pg.get_by_role("button", name="Log In").click()
        pg.locator(".shell").wait_for(timeout=10000); pg.wait_for_timeout(1500)
        for _ in range(3): pg.keyboard.press("Escape")
        play_page(pg); pg.wait_for_timeout(1500)
        assert pg.locator("[data-group=here]").get_by_text("Both Game", exact=True).count() == 1
        assert pg.locator("[data-group=play]").count() == 0, "nothing about Play while it isn't there"
        address(pg, ".library-title")
        ok(requests.put(PLAY + "/api/play/settings", headers=H(play), json={"signups_open": True}))
        pg.reload(); play_page(pg)
        pg.locator("[data-group=play]").get_by_role("button", name="Get started").click()
        assert pg.get_by_label("Invite code").count() == 0, "sign-ups are open: no code"
        pg.get_by_text("I am 18 or over").click()
        pg.get_by_role("button", name="Register a new account").click()
        yes(pg, "boss@example.com")
        g = pg.locator("[data-group=play]")
        g.get_by_text("Moon Miners", exact=True).wait_for(timeout=8000)
        assert g.get_by_text("Both Game", exact=True).count() == 0, "a game that's here isn't listed again"
        shot(pg, "4-play-page")
        pg.locator(".play-search").fill("moon"); pg.wait_for_timeout(300)
        assert g.get_by_text("Moon Miners", exact=True).count() == 1 and pg.locator("[data-group=here] .game-tile").count() == 0
        # over to Play, straight to the game, and back
        g.get_by_role("button", name="Open on Llamble Play", exact=True).click()
        pg.locator(".play-shell").wait_for(timeout=10000)
        pg.get_by_role("button", name="Host a lobby").wait_for(timeout=8000)
        assert pg.get_by_text("Moon Miners").count()
        shot(pg, "5-on-play")
        pg.reload(); pg.locator(".play-shell").wait_for(timeout=10000)  # still on Play after a restart
        pg.get_by_role("button", name="Back to your Llamble").click()
        pg.locator(".guildbar").wait_for(timeout=10000)
        assert ls(pg, "llamble.server") == HOME and ls(pg, "llamble.at") is None
        # signed out of Play from there: back home, still signed in here
        pg.evaluate("localStorage.getItem('llamble.token')")
        play_page(pg); pg.get_by_role("button", name="Go to Llamble Play").click()
        pg.locator(".play-shell").wait_for(timeout=10000); pg.wait_for_timeout(800)
        pg.locator(".play-tab", has_text="You").click(); pg.get_by_role("button", name="Sign out").click()
        pg.locator(".guildbar").wait_for(timeout=10000)
        assert ls(pg, "llamble.play") and not json.loads(ls(pg, "llamble.play"))["token"]
        # a Play sign-in that ended elsewhere asks again and signs nobody out here
        pg.evaluate(f"localStorage.setItem('llamble.play', JSON.stringify({{server: '{PLAY}', token: 'old'}}))"); pg.reload()
        play_page(pg)
        pg.get_by_role("button", name="Get started").wait_for(timeout=8000)
        assert pg.locator(".guildbar").count() == 1
        assert not pg.errors, pg.errors
        # ---- phone
        ph = app(phone=True); ok(requests.put(PLAY + "/api/play/settings", headers=H(play), json={"signups_open": False})); address(ph, ".login-logo"); ph.get_by_text("Skip for now, just play").click(); ph.wait_for_timeout(300)
        assert ph.evaluate("[...document.querySelectorAll('.first-run button, .first-run p')].every((e) => e.getBoundingClientRect().right <= innerWidth - 16)")
        ph.evaluate("document.querySelector('.play-address').style.display = 'none'"); shot(ph, "6-phone-first")
        ph.evaluate(f"localStorage.setItem('llamble.server', '{HOME}'); localStorage.setItem('llamble.token', '{home}')"); ph.reload(); ph.wait_for_timeout(2500)
        play_page(ph); ph.wait_for_timeout(1500)
        assert ph.locator(".play-search").is_visible()
        shot(ph, "7-phone-play")
    print("PLAY LINK UI OK")
except Exception:
    for q in [x for x in (globals().get("pg"), globals().get("ph")) if x]:
        try:
            print("at", q.url, q.errors, q.locator("body").inner_text()[:600]); q.screenshot(path=f"{OUT}/link-failed.png")
        except Exception:
            pass
    raise
finally:
    for x in procs: x.kill()
