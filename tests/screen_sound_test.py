# Shared screens' sound (needs a real LiveKit: LLAMBLE_LIVEKIT_BIN). Alex shares a screen with
# sound; Ben, in the room:
# - each screen tile has its own mute and volume (just for Ben, apart from Alex's voice)
# - the room's Volume card: "Mute all screens", and the Stream sound slider on top of each screen's volume
# - the headset (Silent) mutes voices but the screen keeps its sound
import json, sys, time, requests
from websocket import create_connection
from playwright.sync_api import sync_playwright
B = sys.argv[1]
def ok(r):
    if r.status_code >= 300: raise SystemExit(f"FAIL {r.request.method} {r.url} {r.status_code} {r.text}")
    return r.json()
def wait(f, t=60, what=""):
    end = time.time() + t
    while time.time() < end:
        try:
            v = f()
            if v: return v
        except Exception: pass
        time.sleep(0.5)
    raise SystemExit("timed out: " + what)
a = ok(requests.post(B + "/api/setup", json={"username": "alex", "password": "hunter2hunter2", "server_name": "G"}))
TA = {"Authorization": "Bearer " + a["token"]}
gid = a["guild_id"]
ok(requests.put(B + "/api/admin/settings", headers=TA, json={"lan_ip": "127.0.0.1"}))
wait(lambda: ok(requests.get(B + "/api/admin/settings", headers=TA))["voice"]["state"] == "running", 60, "voice server running")
inv = ok(requests.post(B + f"/api/guilds/{gid}/invites", headers=TA, json={"max_uses": 5}))
ben = ok(requests.post(B + "/api/auth/register", json={"invite": inv["code"], "username": "ben", "password": "password123"}))
ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + a["token"]); ready = json.loads(ws.recv())["d"]; ws.close()
vc = [c for g in ready["guilds"] for c in g["channels"] if c["kind"] == "voice"][0]["id"]
alex = a["user"]["id"]
# Ben's levels for Alex: [voice volume, screen volume, screen audio element muted, voice audio element muted]
LEVELS = """([who]) => { const p = window.llambleDebug.getRoom().remoteParticipants.get(who);
  const share = document.querySelector(`audio[data-uid="${who}"][data-share="1"]`);
  const voice = document.querySelector(`audio[data-uid="${who}"]:not([data-share])`);
  return [p.getVolume('microphone'), p.getVolume('screen_share_audio'), share ? share.muted : null, voice ? voice.muted : null]; }"""

with sync_playwright() as p:
    br = p.chromium.launch(args=["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "--autoplay-policy=no-user-gesture-required"])
    pages = {}
    for name, tok in (("alex", a["token"]), ("ben", ben["token"])):
        ctx = br.new_context(viewport={"width": 1280, "height": 820}, permissions=["microphone", "camera"])
        pg = ctx.new_page()
        pg.on("pageerror", lambda e, n=name: print(f"  [{n} error]", e))
        pg.goto(B)
        pg.evaluate("t=>{localStorage.setItem('llamble.token',t);localStorage.setItem('llamble.server',location.origin)}", tok)
        pg.reload()
        pg.wait_for_function("() => window.llambleDebug", timeout=30000)
        pg.wait_for_timeout(1200)
        pg.evaluate("vc => window.llambleDebug.joinVoice(vc)", vc)
        pg.click("button[title='G']"); pg.wait_for_timeout(300)
        pg.click(".channel:has-text('General') >> nth=-1"); pg.wait_for_timeout(500)
        pages[name] = pg
    A, Bn = pages["alex"], pages["ben"]
    wait(lambda: Bn.evaluate("a => !!window.llambleDebug.getRoom()?.remoteParticipants.get(a)", alex), 60, "ben sees alex")
    # Alex "shares a screen with sound" (the test's fake camera and mic as the screen and its sound)
    A.evaluate("""async () => { const r = window.llambleDebug.getRoom();
      const s = await navigator.mediaDevices.getUserMedia({ video: true, audio: true });
      await r.localParticipant.publishTrack(s.getVideoTracks()[0], { source: 'screen_share' });
      await r.localParticipant.publishTrack(s.getAudioTracks()[0], { source: 'screen_share_audio' }); }""")
    Bn.wait_for_selector(".tile button:has-text('Watch stream')", timeout=30000)
    Bn.click(".tile button:has-text('Watch stream')")
    wait(lambda: Bn.evaluate(LEVELS, [alex])[2] is not None, 30, "ben gets the screen's sound")
    Bn.wait_for_selector(".tile .tile-sound", state="attached", timeout=20000)
    tile = Bn.locator(".tile:has(.tile-sound)")
    print("levels at start", Bn.evaluate(LEVELS, [alex]))
    assert Bn.evaluate(LEVELS, [alex])[:2] == [1, 1]

    # this screen's own mute: the screen goes quiet, Alex's voice doesn't
    tile.hover(); tile.locator(".tile-sound button").click(); Bn.wait_for_timeout(400)
    assert Bn.evaluate(LEVELS, [alex])[:2] == [1, 0], Bn.evaluate(LEVELS, [alex])
    assert tile.locator(".tile-sound.off").count()
    tile.locator(".tile-sound button").click(); Bn.wait_for_timeout(400)
    assert Bn.evaluate(LEVELS, [alex])[:2] == [1, 1]
    # its volume
    tile.locator(".tile-sound input").fill("0.4"); Bn.wait_for_timeout(300)
    assert abs(Bn.evaluate(LEVELS, [alex])[1] - 0.4) < 0.01 and Bn.evaluate(LEVELS, [alex])[0] == 1
    tile.hover(); Bn.wait_for_timeout(200)
    tile.screenshot(path="/tmp/screen-sound-tile.png")
    print("this screen: its own mute and volume, Alex's voice untouched")

    # Mute all screens: a switch in the room's Volume card (it used to be its own round button)
    Bn.click(".call-controls button[aria-label='Volume']"); Bn.wait_for_selector(".mix-pop")
    mute_all = ".mix-pop .voice-mix-row:has-text('Mute all screens') .toggle"
    Bn.click(mute_all); Bn.wait_for_timeout(400)
    assert Bn.evaluate(LEVELS, [alex])[:2] == [1, 0]
    Bn.locator(".call-controls").screenshot(path="/tmp/screen-sound-bar.png")
    Bn.click(mute_all); Bn.wait_for_timeout(400)
    assert abs(Bn.evaluate(LEVELS, [alex])[1] - 0.4) < 0.01, "back to its own volume"
    # Stream sound at 50% on top of this screen's 40%
    Bn.locator(".mix-pop input[aria-label='Stream sound volume']").fill("0.5"); Bn.wait_for_timeout(400)
    assert abs(Bn.evaluate(LEVELS, [alex])[1] - 0.2) < 0.01, Bn.evaluate(LEVELS, [alex])
    Bn.locator(".mix-pop input[aria-label='Stream sound volume']").fill("1"); Bn.wait_for_timeout(300)
    Bn.click(".call-controls button[aria-label='Volume']")
    print("Volume card: Mute all screens and back; Stream sound 50% x this screen's 40% = 20%")

    # the headset (Silent): voices off, the screen keeps its sound
    Bn.click(".call-controls .call-btn[title^='Silent']"); Bn.wait_for_timeout(500)
    lv = Bn.evaluate(LEVELS, [alex])
    assert lv[3] is True and lv[2] is False, ("voice muted, screen not", lv)
    Bn.click(".call-controls .call-btn[title^='Silent is on']"); Bn.wait_for_timeout(400)
    assert Bn.evaluate(LEVELS, [alex])[3] is False
    print("Silent: voices off, the screen keeps playing")

    # the screen stops
    A.evaluate("""async () => { const lp = window.llambleDebug.getRoom().localParticipant;
      for (const t of [...lp.trackPublications.values()]) if (t.source === 'screen_share' || t.source === 'screen_share_audio') await lp.unpublishTrack(t.track); }""")
    br.close()
print("OK screen sound")
