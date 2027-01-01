# Answering right at the end of the ring, in two browsers (needs a real LiveKit: LLAMBLE_LIVEKIT_BIN).
# Sam's answer is held back on its way to the server to act like a slow phone:
# 1. Tapped with ~3 s left, reaching the server before the 30 s are up, and his call taking a few
#    seconds to connect: Maya's screen says "Answered, connecting…" (never voicemail) and they talk.
# 2. Tapped in time, but reaching the server after the 30 s: Maya gets her voicemail choices as
#    usual, and Sam gets "Missed call from maya" with Call back (not an empty call).
import json, sys, time, threading, requests
from websocket import create_connection
from playwright.sync_api import sync_playwright
B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None
s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "demo-pass-123", "server_name": "Family"}))
M, gid = s["token"], s["guild_id"]
ok(requests.put(B + "/api/admin/settings", headers=H(M), json={"lan_ip": "127.0.0.1"}))
for i in range(120):
    if ok(requests.get(B + "/api/admin/settings", headers=H(M)))["voice"]["state"] == "running": break
    time.sleep(0.5)
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 5}))["code"]
S = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "sam", "password": "demo-pass-123"}))
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(M), json={"recipient_id": S["user"]["id"]}))["id"]
def audio(pg):
    return pg.evaluate("[...document.querySelectorAll('audio')].filter(a => a.srcObject && !a.paused).length")
with sync_playwright() as p:
    b = p.chromium.launch(args=["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "--autoplay-policy=no-user-gesture-required", "--disable-features=WebRtcHideLocalIpsWithMdns"])
    pages = {}
    for who, tok in [("maya", M), ("sam", S["token"])]:
        ctx = b.new_context(viewport={"width": 1280, "height": 760}, permissions=["microphone"])
        pg = ctx.new_page(); pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{tok}')"); pg.goto(B + "/"); pg.wait_for_timeout(2000)
        pg.on("pageerror", lambda e, who=who: print(f"  [{who} error]", e))
        pages[who] = pg
    m, sm = pages["maya"], pages["sam"]
    hold = {"answer": 0.0, "join": 0.0}
    def slow(route, key):
        delay = hold[key]
        if delay: time.sleep(delay)
        route.continue_()
    sm.route(f"**/api/channels/{dm}/ring/answer", lambda r: slow(r, "answer"))
    sm.route(f"**/api/channels/{dm}/voice", lambda r: slow(r, "join") if r.request.method == "POST" else r.continue_())

    def call():
        m.click("button[title^='Talk']"); m.click(".dm-row:has-text('sam') .row-msg"); m.wait_for_timeout(500)
        m.click("button[title='Call sam']")
        sm.wait_for_selector(".call-btn.accept", timeout=20000)
        return time.time()

    # 1. answered with ~3 s left; the answer takes 1.5 s to arrive and his call 5 s more to connect
    t0 = call()
    hold.update(answer=1.5, join=5.0)
    time.sleep(max(0, 27 - (time.time() - t0)))
    sm.click(".call-btn.accept")
    m.wait_for_selector(".call-screen :text('Answered, connecting…')", timeout=10000)
    m.screenshot(path="/tmp/call-answered-connecting.png")
    for i in range(60):
        if audio(m) and audio(sm): break
        time.sleep(0.5)
    else: raise SystemExit("never connected")
    assert time.time() - t0 > 31, "connected after the 30 s ring"
    assert not m.locator(".noanswer-title").count(), "no voicemail for Maya"
    assert not sm.locator(":text('Missed call')").count()
    print("answered at the last moment: Maya saw 'Answered, connecting…', no voicemail, they talk")
    sm.click(".call-strip-end, .call-screen [aria-label='Hang up']"); time.sleep(3)
    for pg in (m, sm):
        if pg.locator(".call-screen [aria-label='Hang up'], .call-strip-end").count():
            pg.click(".call-screen [aria-label='Hang up'], .call-strip-end"); time.sleep(1)

    # 2. tapped in time, but the answer only reaches the server after the 30 s
    hold.update(answer=6.0, join=0.0)
    m.wait_for_timeout(1500)
    t0 = call()
    time.sleep(max(0, 27 - (time.time() - t0)))
    sm.click(".call-btn.accept")
    m.wait_for_selector(".noanswer-title", timeout=15000)  # Maya: voicemail choices, as usual
    sm.wait_for_selector(".dial-sheet :text('Missed call from maya')", timeout=15000)
    assert sm.locator(".dial-sheet button:has-text('Call back')").count()
    time.sleep(2)
    assert not sm.locator(".call-screen").count(), "Sam isn't sitting in an empty call"
    sm.screenshot(path="/tmp/call-missed-late.png")
    print("answer reached the server too late: Maya gets voicemail, Sam gets 'Missed call' with Call back")
    def clear_missed(pages=None):
        # close whatever sheet is up (missed call, voicemail choices): tap outside it
        # Maya's voicemail records by itself: stop it and don't send
        if m.locator(".vrec button:has-text('Stop')").count():
            m.click(".vrec button:has-text('Stop')")
            m.wait_for_selector("button:has-text(\"Don't send\")", timeout=10000)
        if m.locator("button:has-text(\"Don't send\")").count(): m.click("button:has-text(\"Don't send\")")
        for pg in pages or (m, sm):
            for _ in range(3):
                if not pg.locator(".dial-sheet-back").count(): break
                pg.mouse.click(5, 5); pg.wait_for_timeout(400)
    def maya_hang_up():
        for _ in range(10):
            if m.locator(".call-screen [aria-label='Hang up'], .call-strip-end").count():
                m.click(".call-screen [aria-label='Hang up'], .call-strip-end"); return
            m.wait_for_timeout(300)
        raise SystemExit("Maya has no hang up")
    clear_missed()

    # 3. the bug Bran hit (Dec 24): Sam's answer counts at once, but his phone takes ages to get
    #    into the call; Maya sees "Answered, connecting…", gives up and hangs up. Sam must get
    #    "Missed call from maya", never an empty call saying "Waiting for others…"
    # his join gets through ~6 s later, after he's been shown the missed call: he must not stay in
    hold.update(answer=0.0, join=6.0)
    m.wait_for_timeout(1500)
    sam_voice = []
    ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + M); ws.recv()
    def rd():
        while True:
            try: ev = json.loads(ws.recv())
            except Exception: return
            if ev.get("t") == "VOICE_STATE_UPDATE" and ev["d"].get("user_id") == S["user"]["id"]: sam_voice.append(ev["d"].get("channel_id"))
    threading.Thread(target=rd, daemon=True).start()
    call()
    sm.click(".call-btn.accept")
    m.wait_for_selector(".call-screen :text('Answered, connecting…')", timeout=10000)
    maya_hang_up()
    sm.wait_for_selector(".dial-sheet :text('Missed call from maya')", timeout=20000)
    time.sleep(10)  # his slow join has gone through by now
    assert not sm.locator(".call-screen :text('Waiting for others')").count(), "Sam is sitting in an empty call"
    assert not sm.locator(".call-screen").count(), "Sam isn't in a call screen"
    assert sam_voice and sam_voice[-1] is None, f"Sam was left in the call: {sam_voice}"
    sm.screenshot(path="/tmp/call-caller-gave-up.png")
    print("caller hung up while the answer connected: Sam gets 'Missed call', not an empty call")
    clear_missed()

    b.close()
print("OK call answer")
