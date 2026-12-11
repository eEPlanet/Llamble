# App lobbies in the app (proposal 2026-12-11): while someone is on a lobby, its people see the
# app's own icon on the rail and the lobby under it; nobody else sees anything. The lobby opens
# the app with the lobby's chat beside it. Added to a server, it shows there as a row for its
# people only, with who is on it and the voice marks, and just its name (dimmed) when nobody is.
# Needs LLAMBLE_STORE_URL, LLAMBLE_APP_LOBBY_IDLE_MS=600000, the LK env and LLAMBLE_WEB_DIR.
import hashlib, io, json, os, sys, time, zipfile
import requests
from websocket import create_connection
from playwright.sync_api import sync_playwright
import fake_store

B = sys.argv[1]
OUT = os.environ.get("SHOTS", "/tmp/shots")
os.makedirs(OUT, exist_ok=True)
H = lambda t: {"Authorization": "Bearer " + t}
DIR = os.path.dirname(os.path.abspath(__file__))
PAGE = """<!doctype html><title>gifts</title><body style="margin:0;padding:24px;font:16px system-ui,sans-serif;background:#16203a;color:#e8edf7">
<h2 style="margin:0 0 4px">Shopping for Amy</h2><p style="margin:0 0 18px;color:#93a1ba">A list in the test app. Amy can't see it.</p>
<div style="background:#1e2a48;border-radius:10px;padding:14px 16px;margin-bottom:10px">Blue bike <span style="color:#93a1ba">· Dad is getting it</span></div>
<div style="background:#1e2a48;border-radius:10px;padding:14px 16px;margin-bottom:10px">Paint set</div>
<div style="background:#1e2a48;border-radius:10px;padding:14px 16px">Roller skates <span style="color:#93a1ba">· Grandma is getting them</span></div></body>""".encode()


def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None


def package(pid):
    m = {"id": pid, "kind": "app", "name": "Gifts", "version": "1.0.0", "protocol": "llamble-app/1", "studio": "Test", "publisher": "Test",
         "category": "family", "rating": "e", "surfaces": ["library", "space"], "permissions": [],
         "storage": [{"kind": "notes", "name": "Notes", "personal": False, "keep": "forever"}],
         "lobbies": [{"kind": "list", "name": "List", "people": "access", "ends": "idle", "server_space": True}],
         "client": {"web": "client/web/index.html"}, "server": {"builds": {"linux-x64": "server/linux/notes"}, "needs": {"ram_mb": 64, "disk_mb": 10}}}
    files = {"server/linux/notes": open(os.path.join(DIR, "fake_app.py"), "rb").read(), "client/web/index.html": PAGE}
    m["files"] = {n: {"sha256": hashlib.sha256(d).hexdigest(), "size": len(d)} for n, d in files.items()}
    m["client_builds"] = fake_store.client_builds(m.get("client"), m["files"])
    m.update({"encrypted": False, "format": "llapp/1", "signed_by": "store"})
    mb = json.dumps(m).encode(); buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("llamble-app.json", mb); z.writestr("llamble-app.sig", fake_store.KEY.sign(mb).hex())
        for n, d in files.items():
            z.writestr("files/" + n, d)
    return buf.getvalue()


s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 20}))["code"]
reg = lambda n, d: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "display_name": d, "password": "pass-word-123"}))["token"]
DAD, GMA, AMY = reg("dad", "Dad"), reg("grandma", "Grandma"), reg("amy", "Amy")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
MOM_ID, DAD_ID, GMA_ID = me(MOM), me(DAD), me(GMA)
store = fake_store.start(8188)
assert "Linked" in requests.get(ok(requests.post(B + "/api/games/admin/link", headers=H(MOM), json={"server": B}))["url"]).text
APP = "test.gifts"
ok(requests.post(B + "/api/games/packages", headers=H(MOM), data=package(APP)))
for _ in range(60):
    if ok(requests.get(B + "/api/admin/settings", headers=H(MOM)))["voice"]["state"] == "running": break
    time.sleep(0.5)


def svc(t, service, params):
    r = ok(requests.post(f"{B}/api/apps/{APP}/call", headers=H(t), json={"method": "svc", "params": {"service": service, "params": params}}))
    assert r["ok"] and r["result"]["ok"], r
    return r["result"]["result"]


def page(b, tok, **kw):
    pg = b.new_context(**kw).new_page()
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/"); pg.wait_for_timeout(2500)
    return pg


with sync_playwright() as p:
    b = p.chromium.launch()
    dad = page(b, DAD, viewport={"width": 1280, "height": 800})
    amy = page(b, AMY, viewport={"width": 1280, "height": 800})
    assert dad.locator("[data-open-lobbies]").count() == 0
    # Mom starts working on the list: a lobby for Mom, Dad and Grandma. Grandma goes on its voice.
    L = svc(MOM, "lobby.open", {"kind": "list", "thing": "list-amy", "name": "Shopping for Amy", "people": [MOM_ID, DAD_ID, GMA_ID], "by": MOM_ID})["place"]["id"]
    socks = []
    for t in (MOM, GMA):
        ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t); ws.recv(); socks.append(ws)
    socks[0].send(json.dumps({"op": "viewing", "channel_id": L}))
    ok(requests.post(f"{B}/api/channels/{L}/voice", headers=H(GMA)))
    ok(requests.post(f"{B}/api/channels/{L}/messages", headers=H(MOM), json={"content": "Who has the bike?"}))
    # Dad: the app's own icon appears on his rail. Amy: nothing.
    dad.wait_for_selector(f"[data-open-lobbies='{APP}']", timeout=8000)
    amy.wait_for_timeout(1500)
    assert amy.locator("[data-open-lobbies]").count() == 0 and "Shopping for Amy" not in amy.content(), "Amy sees nothing"
    dad.click(f"[data-open-lobbies='{APP}']")
    dad.wait_for_selector(".app-lobby-view", timeout=8000)
    dad.wait_for_selector(".app-lobby-view iframe", timeout=8000)
    dad.wait_for_selector(".app-space-chat :text('Who has the bike?')", timeout=8000)
    # the left bar: the lobby, three people on it (Dad too, now), one on voice, with the marks
    row = dad.locator(f".applobby-row[data-lobby='{L}']")
    dad.wait_for_function("document.querySelector('.applobby-row .sc-people')?.textContent.trim() === '3'", timeout=8000)
    assert row.locator(".sc-voice").inner_text().strip() == "1"
    assert dad.locator(".voice-user:has-text('Grandma') .on-voice[title='On voice']").count() == 1
    assert dad.locator(".voice-user:has-text('Mom') .on-voice").count() == 0
    dad.wait_for_timeout(600)
    dad.screenshot(path=f"{OUT}/app-lobby.png")
    # bookmark it (his alone), and add it to the Family server
    dad.click(".app-bar button:has-text('Bookmark')")
    dad.wait_for_selector(".app-bar button:has-text('Remove bookmark')", timeout=5000)
    dad.click(".app-bar button:has-text('Add to a server')")
    dad.click(".ctx-item:has-text('Family')")
    dad.wait_for_timeout(800)
    # in the Family server: a row for it, for its people. Amy's Family has no such row.
    dad.click("button[title='Family']"); dad.wait_for_timeout(800)
    dad.wait_for_selector(f".server-lobbies .applobby-row[data-lobby='{L}']", timeout=8000)
    amy.click("button[title='Family']"); amy.wait_for_timeout(1200)
    assert amy.locator(".applobby-row").count() == 0 and "Shopping for Amy" not in amy.content()
    dad.screenshot(path=f"{OUT}/app-lobby-in-server.png")
    amy.screenshot(path=f"{OUT}/app-lobby-amy.png")
    # opening it from the server shows the same lobby, with the server's list still beside it
    dad.click(f".server-lobbies .applobby-row[data-lobby='{L}']")
    dad.wait_for_selector(".app-lobby-view", timeout=8000)
    assert dad.locator(".sidebar-header:has-text('Family')").count() == 1
    # nobody on it: just its name, dimmed, no numbers
    dad.click(".channel:has-text('general')"); dad.wait_for_timeout(500)
    ok(requests.post(B + "/api/voice/leave", headers=H(GMA)))
    socks[0].send(json.dumps({"op": "viewing", "channel_id": None}))
    dad.wait_for_selector(".server-lobbies .applobby-row.quiet", timeout=8000)
    assert dad.locator(".server-lobbies .space-counts").count() == 0
    dad.screenshot(path=f"{OUT}/app-lobby-quiet.png")
    # a phone
    ph = page(b, GMA, viewport={"width": 390, "height": 844}, is_mobile=True, has_touch=True)
    ph.wait_for_selector(f"[data-open-lobbies='{APP}']", state="attached", timeout=8000)
    ph.eval_on_selector(f"[data-open-lobbies='{APP}']", "e => e.click()")
    ph.wait_for_selector(".app-lobby-view iframe", timeout=8000)
    ph.wait_for_timeout(600)
    ph.screenshot(path=f"{OUT}/app-lobby-phone.png")
    b.close()
for ws in socks:
    ws.close()
print("app lobbies ui ok")
