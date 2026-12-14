# The Android app in a real voice room (a phone page with the app's user agent, two fake cameras
# named like a phone's, and the bundled LiveKit; set LLAMBLE_LIVEKIT_BIN):
#  - call sound: the mic is open BEFORE the call connects (the web view only plays voices as call
#    sound, not media sound, while a mic is open), stays open while muted, and closes on leaving
#  - Flip really switches between the front and back camera (it used to re-open the same one),
#    also when flipped while the camera is off; the other person still gets the video
# Usage: android_call_test.py http://127.0.0.1:8099
import sys, time, json, requests
from playwright.sync_api import sync_playwright
from websocket import create_connection
B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r):
    assert r.status_code < 300, (r.request.method, r.url, r.status_code, r.text[:300]); return r.json() if r.text else None
def wait(f, t=30, what=""):
    end = time.time() + t
    while time.time() < end:
        try:
            v = f()
            if v: return v
        except Exception: pass
        time.sleep(0.3)
    raise SystemExit("timed out: " + what)
wait(lambda: requests.get(B + "/api/info").ok, 60, "server up")
a = ok(requests.post(B + "/api/setup", json={"username": "alex", "password": "hunter2hunter2", "server_name": "G"}))
A, gid = a["token"], a["guild_id"]
ok(requests.put(B + "/api/admin/settings", headers=H(A), json={"lan_ip": "127.0.0.1"}))
wait(lambda: ok(requests.get(B + "/api/admin/settings", headers=H(A)))["voice"]["state"] == "running", 60, "voice server running")
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 5}))["code"]
P = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "phone", "password": "password123"}))["token"]
ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + A); ready = json.loads(ws.recv())["d"]; ws.close()
vc = [c for g in ready["guilds"] for c in g["channels"] if c["kind"] == "voice"][0]["id"]

UA = "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 Chrome/130 Mobile Safari/537.36 LlambleAndroid/0.2.99"
# what the page asks the phone for, in order; the phone has a front and a back camera
SPY = """
window.__log = []; window.__streams = [];
const md = navigator.mediaDevices, gum = md.getUserMedia.bind(md), en = md.enumerateDevices.bind(md);
const cam = (id, label) => ({ kind: 'videoinput', deviceId: id, label, groupId: id, toJSON() { return this; } });
md.enumerateDevices = async () => [...(await en()).filter(d => d.kind !== 'videoinput'), cam('cam-front', 'camera2 1, facing front'), cam('cam-back', 'camera2 0, facing back')];
md.getUserMedia = async (c) => {
  c = { ...c };
  if (c.video) {
    const v = c.video, d = v.deviceId;
    window.__log.push({ t: 'video', id: (d && (d.exact || d.ideal || d)) || null, facing: v.facingMode || null });
    c.video = true;
  }
  if (c.audio) window.__log.push({ t: 'audio' });
  const s = await gum(c); window.__streams.push(s); return s;
};
const WS = window.WebSocket;
window.WebSocket = class extends WS { constructor(u, p) { if (String(u).includes('/rtc')) window.__log.push({ t: 'rtc' }); super(u, p); } };
"""
log = lambda pg: pg.evaluate("window.__log")
videos = lambda pg: [e for e in log(pg) if e["t"] == "video"]
cam_sid = "() => window.llambleDebug.getRoom()?.localParticipant.getTrackPublication('camera')?.trackSid || null"
sees_video = """sid => { const r = window.llambleDebug.getRoom(); if (!r) return false;
  return [...r.remoteParticipants.values()].some(p => [...p.videoTrackPublications.values()].some(t => t.trackSid === sid && t.isSubscribed && t.track)); }"""
with sync_playwright() as p:
    br = p.chromium.launch(args=["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream", "--autoplay-policy=no-user-gesture-required", "--disable-features=WebRtcHideLocalIpsWithMdns"])
    pages = {}
    for who, tok, ua in [("alex", A, None), ("phone", P, UA)]:
        ctx = br.new_context(permissions=["microphone", "camera"], **({"user_agent": ua, "viewport": {"width": 412, "height": 860}} if ua else {}))
        if ua: ctx.add_init_script(SPY)
        pg = ctx.new_page()
        pg.on("console", lambda m, who=who: m.type == "error" and print(f"  [{who}]", m.text[:200]))
        pg.goto(B); pg.evaluate("t => { localStorage.setItem('llamble.token', t); localStorage.setItem('llamble.server', location.origin) }", tok); pg.reload()
        pg.wait_for_function("() => window.llambleDebug", timeout=30000); pg.wait_for_timeout(1000)
        pages[who] = pg
    al, ph = pages["alex"], pages["phone"]
    al.evaluate("vc => window.llambleDebug.joinVoice(vc)", vc)
    wait(lambda: al.evaluate("() => window.llambleDebug.voice().status") == "connected", 30, "alex connected")
    # the phone joins muted: before this change no mic opened at all, so voices were media sound
    ph.evaluate("() => { localStorage.setItem('llamble.muted', '1'); window.llambleDebug.useVoice.setState({ muted: true }) }")
    ph.evaluate("vc => window.llambleDebug.joinVoice(vc)", vc)
    wait(lambda: ph.evaluate("() => window.llambleDebug.voice().status") == "connected", 30, "phone connected")
    l = log(ph)
    kinds = [e["t"] for e in l]
    assert "audio" in kinds and "rtc" in kinds, kinds
    assert kinds.index("audio") < kinds.index("rtc"), f"the mic must open before the call connects: {kinds}"
    live_mics = "() => window.__streams.flatMap(s => s.getAudioTracks()).filter(t => t.readyState === 'live').length"
    assert ph.evaluate(live_mics) >= 1, "muted, the mic is still held open (call sound)"
    print("call sound: the phone's mic opens before the call connects, and stays open while muted")

    # the overall voices slider sits on top of each person's own volume and mute
    phone_id = ph.evaluate("() => window.llambleDebug.getRoom().localParticipant.identity")
    vol = lambda: al.evaluate("id => window.llambleDebug.getRoom().remoteParticipants.get(id)?.getVolume('microphone')", phone_id)
    wait(lambda: al.evaluate("id => !!window.llambleDebug.getRoom().remoteParticipants.get(id)", phone_id), 15, "alex sees the phone")
    # the sliders live in the room (its round buttons), not in the voice bar
    assert al.locator(".voice-panel .voice-mix").count() == 0
    al.evaluate("([g, c]) => window.llambleDebug.selectChannel(g, c)", [gid, vc])
    al.click(".call-controls button[aria-label='Volume']")
    al.wait_for_selector(".mix-pop input[aria-label='Voices volume']")
    assert al.locator(".mix-pop input[aria-label='Stream sound volume']").count() == 1
    al.locator(".voice-mix input[aria-label='Voices volume']").fill("0.3")
    wait(lambda: abs((vol() or 0) - 0.3) < 0.01, 5, f"voices at 30%: {vol()}")
    al.screenshot(path="/tmp/voice-mix-room.png")
    ph.evaluate("([g, c]) => window.llambleDebug.selectChannel(g, c)", [gid, vc]); ph.wait_for_timeout(800)
    ph.click(".call-controls button[aria-label='Volume']"); ph.wait_for_selector(".mix-pop")
    ph.screenshot(path="/tmp/voice-mix-phone.png")
    ph.click(".call-controls button[aria-label='Volume']")
    al.evaluate("id => window.llambleDebug.setUserVolume(id, 0.5)", phone_id)
    wait(lambda: abs((vol() or 0) - 0.15) < 0.01, 5, f"his volume 50% x voices 30%: {vol()}")
    al.evaluate("id => window.llambleDebug.setUserMuted(id, true)", phone_id)
    wait(lambda: vol() == 0, 5, "muted him")
    al.evaluate("id => { window.llambleDebug.setUserMuted(id, false); window.llambleDebug.setUserVolume(id, 1) }", phone_id)
    al.locator(".voice-mix input[aria-label='Voices volume']").fill("1")
    wait(lambda: abs((vol() or 0) - 1) < 0.01, 5, "back to full")
    print("volume: the Voices slider (30%) times his own volume (50%) = 15%; muting him silences him")

    # camera on: the front camera, picked by its name
    ph.evaluate("() => window.llambleDebug.toggleCamera()")
    wait(lambda: ph.evaluate("() => window.llambleDebug.voice().camera"), 15, "camera on")
    assert videos(ph)[-1]["id"] == "cam-front", videos(ph)
    s1 = ph.evaluate(cam_sid)
    al.wait_for_function(sees_video, arg=s1, timeout=20000)
    # Flip: a new track from the back camera, and alex gets it
    n = len(videos(ph))
    ph.evaluate("() => window.llambleDebug.flipCamera()")
    wait(lambda: ph.evaluate(cam_sid) not in (None, s1) and ph.evaluate("() => window.llambleDebug.voice().camera"), 15, "flipped camera published")
    assert videos(ph)[n:] and videos(ph)[-1]["id"] == "cam-back", f"Flip must open the back camera: {videos(ph)[n:]}"
    s2 = ph.evaluate(cam_sid)
    al.wait_for_function(sees_video, arg=s2, timeout=20000)
    assert ph.evaluate("() => window.__streams.flatMap(s => s.getVideoTracks()).filter(t => t.readyState === 'live').length") == 1, "the front camera was let go"
    # and back to the front
    ph.evaluate("() => window.llambleDebug.flipCamera()")
    wait(lambda: ph.evaluate(cam_sid) not in (None, s2), 15, "flipped back")
    assert videos(ph)[-1]["id"] == "cam-front", videos(ph)
    print("Flip: front -> back -> front, each a new camera track that the other person receives")
    # flipped while the camera is off: turning it on opens the other camera, not the old one
    ph.evaluate("() => window.llambleDebug.toggleCamera()")
    wait(lambda: not ph.evaluate("() => window.llambleDebug.voice().camera"), 15, "camera off")
    ph.evaluate("() => window.llambleDebug.flipCamera()")
    n = len(videos(ph))
    ph.evaluate("() => window.llambleDebug.toggleCamera()")
    wait(lambda: ph.evaluate("() => window.llambleDebug.voice().camera"), 15, "camera on again")
    assert videos(ph)[n:] and videos(ph)[-1]["id"] == "cam-back", f"flipped while off: {videos(ph)[n:]}"
    al.wait_for_function(sees_video, arg=ph.evaluate(cam_sid), timeout=20000)
    print("Flip while the camera is off: turning it on opens the back camera")

    # leaving lets go of the mic
    ph.evaluate("() => window.llambleDebug.leaveVoice()")
    wait(lambda: ph.evaluate(live_mics) == 0, 10, "mic released after leaving")
    print("leaving the call closes the mic")
    br.close()
print("OK")
