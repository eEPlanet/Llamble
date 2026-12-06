# Tapping a chat notification in the Android app opens that chat, even on a cold start: the app
# hands the page "open-channel" right after "hello", before the page is signed in and has its
# chats, and the open waits for them instead of being lost or landing in the wrong list (a party
# chat isn't a direct message). Page-shown notifications carry their chat, so a tap after the page
# reloaded (its click handlers gone) still opens it. (The phone side can only run on a phone.)
import sys, os, json, requests
from playwright.sync_api import sync_playwright
from websocket import create_connection
B = sys.argv[1]
OUT = os.environ.get("SHOTS", "/tmp/shots")
os.makedirs(OUT, exist_ok=True)
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "demo-pass-123", "server_name": "Family"}))
M, gid = s["token"], s["guild_id"]
m_id = ok(requests.get(B + "/api/users/@me", headers=H(M)))["id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 5}))["code"]
K = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "kai", "password": "pass-word-123"}))["token"]
k_id = ok(requests.get(B + "/api/users/@me", headers=H(K)))["id"]
ok(requests.post(B + "/api/friends", headers=H(K), json={"username": "maya"}))
ok(requests.put(f"{B}/api/friends/{k_id}", headers=H(M)))
party = ok(requests.post(B + "/api/parties", headers=H(K), json={"user_ids": [m_id]}))
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(M), json={"recipient_id": k_id}))
ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + M)
rd = json.loads(ws.recv())["d"]; ws.close()
general = next(c for g in rd["guilds"] if g["guild"]["id"] == gid for c in g["channels"] if c["kind"] == "text")["id"]
post = lambda tok, c, text: ok(requests.post(f"{B}/api/channels/{c}/messages", headers=H(tok), json={"content": text}))
post(M, general, "general chatter here")
post(M, party["id"], "party plans for saturday")

UA = "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 Chrome/130 Mobile Safari/537.36 LlambleAndroid/0.1.99"
# play the Android app: as soon as the page has loaded, hand it the channel and (like the app
# after "hello") at once the queued events from the tapped notification
APP = """(() => {
  window.__sent = [];
  window.__events = window.__events || [];
  document.addEventListener('DOMContentLoaded', () => {
    const ch = new MessageChannel();
    window.__app = ch.port1;
    ch.port1.onmessage = (e) => window.__sent.push(JSON.parse(e.data));
    window.postMessage('llamble-android', '*', [ch.port2]);
    const ev = JSON.parse(sessionStorage.getItem('test.events') || '[]');
    for (const o of [{event: 'hello', version: 'test'}, ...ev]) ch.port1.postMessage(JSON.stringify(o));
  });
})()"""

with sync_playwright() as p:
    b = p.chromium.launch()
    ctx = b.new_context(viewport={"width": 1280, "height": 860}, user_agent=UA)
    pg = ctx.new_page()
    pg.on("pageerror", lambda e: print("PAGEERROR", e))
    pg.add_init_script(APP)
    pg.goto(B + "/")
    # signed in, last seen in the server's general chat (what startup would show)
    pg.evaluate(f"""() => {{ localStorage.setItem('llamble.token', '{K}');
      localStorage.setItem('llamble.lastGuild', '{gid}');
      localStorage.setItem('llamble.lastChannel', JSON.stringify({{'{gid}': '{general}'}}));
      sessionStorage.setItem('test.events', JSON.stringify([{{event: 'open-channel', channel_id: '{party["id"]}', guild_id: null}}])); }}""")
    # cold start with the tap waiting: the party chat opens (not Home, not the DM list, not general)
    pg.goto(B + "/")
    pg.wait_for_selector("text=party plans for saturday", timeout=15000)
    pg.wait_for_timeout(1500)  # nothing at startup takes it back
    assert pg.locator("text=party plans for saturday").first.is_visible()
    assert not pg.locator("text=general chatter here").first.is_visible()
    assert pg.evaluate("window.llambleDebug.pendingOpen()") is None
    pg.screenshot(path=f"{OUT}/android-open-party.png")

    # a DM arrives while in another chat: the page's notification carries the chat it's about
    pg.evaluate(f"window.llambleDebug.selectChannel('{gid}', '{general}')")
    pg.wait_for_selector("text=general chatter here")
    pg.evaluate("sessionStorage.removeItem('test.events')")
    msg = post(M, dm["id"], "psst, a direct one")
    n = None
    for _ in range(50):  # (the page's security policy doesn't allow wait_for_function)
        n = next((m for m in pg.evaluate("window.__sent") if m["cmd"] == "notify"), None)
        if n: break
        pg.wait_for_timeout(200)
    assert n, pg.evaluate("window.__sent")
    assert n["channel_id"] == dm["id"] and "guild_id" not in n and n["tag"] == "m:" + msg["id"], n

    # the page reloads before the tap (its click handlers are gone): the app sends the click and the chat
    pg.evaluate(f"""sessionStorage.setItem('test.events', JSON.stringify([{{event: 'notification-click', tag: '{n["tag"]}'}},
      {{event: 'open-channel', channel_id: '{dm["id"]}', guild_id: null}}]))""")
    pg.reload()
    pg.wait_for_selector("text=psst, a direct one", timeout=15000)
    pg.wait_for_timeout(1000)
    assert not pg.locator("text=general chatter here").first.is_visible()
    pg.screenshot(path=f"{OUT}/android-open-dm.png")

    # a tap while already running (the page is signed in): opens straight away
    pg.evaluate(f"window.__app.postMessage(JSON.stringify({{event: 'open-channel', channel_id: '{general}', guild_id: '{gid}'}}))")
    pg.wait_for_selector("text=general chatter here", timeout=5000)
    b.close()
print("android open ui ok: a tapped notification opens its chat on a cold start (party chat too), after a reload, and while running")
