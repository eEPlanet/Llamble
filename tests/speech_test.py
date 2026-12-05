# The speech engine (tts) and games asking for speech (SPEECH_PROTOCOL.md), with
# tests/fake_ming.py as the Ming worker and tests/fake_rt_server.py as the game server:
# voice_status at the start and on changes (no voice, ready, slow, busy, budget, a server
# turning game voices off), the caption fallback, the model download (docs and pictures
# skipped), the GPU falling back to the CPU, styles (Llamble's presets, the game's own, refused
# ones), lines due now and made ahead (play, timing), the per-match cache, cancel, limits
# (length, lines per minute, budget), the kid check, a player's "Game voices" volume, live
# "Hey Llamble" speech falling back to Kokoro or text when the engine is slow (and recovering),
# presets (kid-safe only for kids, cloning needs it on and a permission), "Hear it", and
# voicemail greetings in Ming's voice.
# Needs LLAMBLE_MING_BIN=tests/fake_ming.py, FAKE_MING_RTF_FILE=/tmp/fake_ming_rtf,
# FAKE_MING_LOG=/tmp/fake_ming.log, FAKE_MING_NO_GPU=1, LLAMBLE_TTS_RECOVER_MS=1500,
# LLAMBLE_HF_ENDPOINT=http://127.0.0.1:8097 (mock_hf.py), LLAMBLE_VOICE_MODELS_URL=http://127.0.0.1:8094,
# LLAMBLE_TTS_BIN=tests/fake_tts.py, LLAMBLE_STORE_URL=http://127.0.0.1:8188 (run_all.sh sets them).
import base64, functools, io, json, os, sys, tarfile, threading, time, requests
from http.server import ThreadingHTTPServer, SimpleHTTPRequestHandler
from websocket import create_connection
import fake_store

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
HERE = os.path.dirname(os.path.abspath(__file__))
RTF = os.environ.get("FAKE_MING_RTF_FILE", "/tmp/fake_ming_rtf")
MLOG = os.environ.get("FAKE_MING_LOG", "/tmp/fake_ming.log")
open(RTF, "w").write("0.05")
open(MLOG, "w").close()

def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

# Kokoro's files (fake_tts.py speaks), served like GitHub's releases
root = "/tmp/voice-models-speech"
os.makedirs(f"{root}/tts-models", exist_ok=True)
with tarfile.open(f"{root}/tts-models/kokoro-int8-en-v0_19.tar.bz2", "w:bz2") as t:
    for f in ["model.int8.onnx", "voices.bin", "tokens.txt", "espeak-ng-data/x"]:
        data = b"x" * 1000
        ti = tarfile.TarInfo(f"kokoro-int8-en-v0_19/{f}"); ti.size = len(data); t.addfile(ti, io.BytesIO(data))
srv = ThreadingHTTPServer(("127.0.0.1", 8094), functools.partial(SimpleHTTPRequestHandler, directory=root))
threading.Thread(target=srv.serve_forever, daemon=True).start()

PKG = "sp.talk"
manifest = {
    "id": PKG, "name": "Talk Race", "studio": "Test", "publisher": "Test", "version": "1.0.0", "protocol": 1,
    "games": [{"id": "race", "name": "Talk race", "slots": {"min": 1, "max": 4}, "kids_ok": True, "server": "dedicated",
               "spectate": {"allowed": True, "modes": ["feed"]}}],
    "client": {"web": "client/web/index.html"},
    "server": {"type": "dedicated", "protocol": "llamble-rt/1", "builds": {"linux-x64": "server/linux/talk-server"},
               "needs": {"ram_mb": 64}, "rt": {"input_hz": 10, "snap_hz": 10, "max_conns_per_match": 8}, "matches_per_process": 4, "warm": "on_start"},
    # the game's own voices (locked: used as shipped)
    "voices": [{"id": "gruff", "name": "Gruff", "mode": "description", "description": "A gruff old pirate captain, slow and growly."},
               {"id": "sneaky", "name": "Sneaky", "mode": "clone", "clone_file": "x"}],
}
FILES = {"server/linux/talk-server": open(os.path.join(HERE, "fake_rt_server.py"), "rb").read(), "client/web/index.html": b"<!doctype html>"}

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
W, X = reg("wren"), reg("xena")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
WID, XID = me(W), me(X)
kid = ok(requests.post(B + "/api/kids", headers=H(A), json={"username": "kiddo", "display_name": "Kiddo", "password": "kid-pass12"}))
KID = kid["user"]["id"]
ok(requests.post(f"{B}/api/kids/{KID}/guilds", headers=H(A), json={"guild_id": gid}))
K = ok(requests.post(B + "/api/auth/login", json={"username": "kiddo", "password": "kid-pass12"}))["token"]
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
requests.get(requests.get(link, allow_redirects=False).headers["location"])
ok(requests.post(B + "/api/games/packages", headers=H(A), data=fake_store.signed_package(manifest, FILES)))

def until(pred, what, timeout=10):
    end = time.time() + timeout
    while time.time() < end:
        v = pred()
        if v: return v
        time.sleep(0.1)
    raise AssertionError("timed out waiting for " + what)

class Ear:
    def __init__(self, t):
        self.ev = []
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t)
        self.ws.recv()
        threading.Thread(target=self.loop, daemon=True).start()
    def loop(self):
        while True:
            try:
                raw = self.ws.recv()
                if isinstance(raw, bytes): continue
                m = json.loads(raw)
            except Exception:
                return
            if m.get("t") in ("GAME", "GAME_RT"):
                self.ev.append(m)
    def game(self):
        return [e["d"]["msg"] for e in list(self.ev) if e["t"] == "GAME"]
    def rt(self):
        return [e["d"]["msg"] for e in list(self.ev) if e["t"] == "GAME_RT"]
    def wait(self, pred, what, timeout=10, rt=True):
        end = time.time() + timeout
        while time.time() < end:
            for m in (self.rt() if rt else self.game()):
                if pred(m): return m
            time.sleep(0.03)
        raise AssertionError(f"timed out waiting for {what}: {[m.get('op') for m in (self.rt() if rt else self.game())][-8:]}")
    def clips(self, line):
        return [m for m in self.rt() if m.get("op") in ("voice_clip", "voice_play", "voice_stop") and m.get("line") == line]
    def send(self, msg):
        self.ws.send(json.dumps({"op": "game_rt", "package": PKG, "msg": msg}))

def call(t, msg):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": PKG, "msg": msg}))

ew, ex, ek = Ear(W), Ear(X), Ear(K)
assert call(W, {"op": "host", "game": "race", "origin": {"guild": gid}, "join": "open"})["ok"]
LID = ew.wait(lambda m: m["op"] == "lobby" and m["lobby"]["members"], "lobby", rt=False)["lobby"]["id"]
assert call(X, {"op": "join", "id": LID})["ok"]
assert call(K, {"op": "join", "id": LID})["ok"]
call(X, {"op": "ready", "on": True}); call(K, {"op": "ready", "on": True})
assert call(W, {"op": "start"})["ok"]
SID = ew.wait(lambda m: m["op"] == "start", "start", rt=False)["session"]
ew.wait(lambda m: m["op"] == "rt_snap", "w snap"); ex.wait(lambda m: m["op"] == "rt_snap", "x snap"); ek.wait(lambda m: m["op"] == "rt_snap", "k snap")

def ask(e, d, pred, what):
    before = len([m for m in e.rt() if m["op"] == "rt_msg" and pred(m["d"])])
    e.send({"op": "rt_send", "session": SID, "d": d})
    end = time.time() + 10
    while time.time() < end:
        hits = [m for m in e.rt() if m["op"] == "rt_msg" and pred(m["d"])]
        if len(hits) > before: return hits[-1]["d"]
        time.sleep(0.03)
    raise AssertionError("timed out waiting for " + what)
def voice():
    return ask(ew, {"ask": "voice"}, lambda d: "voice" in d, "voice log")["voice"]
def speech(*events):
    ew.send({"op": "rt_send", "session": SID, "d": {"speech": list(events)}})
def got(pred, what, timeout=10, after=0):
    return until(lambda: next((v for v in voice()[after:] if pred(v)), None), what, timeout)
mark = lambda: len(voice())
def status():
    return [v for v in voice() if v["op"] == "voice_status"][-1]
def ming_log():
    return [json.loads(l) for l in open(MLOG) if l.startswith("{")]
def admin(**kw):
    return ok(requests.put(B + "/api/admin/voices", headers=H(A), json=kw))

# ---- no voice installed: the game hears so at the start, and a line due now shows as words
st = got(lambda v: v["op"] == "voice_status", "first voice_status")
assert st == {"op": "voice_status", "match": SID, "available": False, "model": "none", "fast": False, "reason": "no_voice"}, st
speech({"event": "say", "line": "l0", "text": "Welcome to the race!"})
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "l0", "l0 failed")["reason"] == "no_voice"
c = ew.wait(lambda m: m.get("op") == "voice_clip" and m["line"] == "l0", "caption")
assert c["caption_only"] and c["play"] and c["text"] == "Welcome to the race!" and "data" not in c, c
assert requests.get(B + "/api/admin/voices", headers=H(W)).status_code == 403

# ---- the owner turns generated voices on: Ming downloads (docs and pictures skipped)
a = admin(enabled=True, kokoro=False, device="gpu")
assert a["settings"]["enabled"] and a["settings"]["engine"] == "ming"
until(lambda: ok(requests.get(B + "/api/admin/voices", headers=H(A)))["status"]["download"]["ming"] == "ready", "ming download")
g = ok(requests.get(B + "/api/admin/voices", headers=H(A)))
assert g["status"]["engine"] == "ming" and [p["id"] for p in g["defaults"]] == ["narrator", "announcer", "calm", "storyteller", "robot"], g["status"]
st = got(lambda v: v["op"] == "voice_status" and v["available"], "voice_status: ready")
assert st["model"] == "ming" and st["fast"] is True and "reason" not in st, st
# Kokoro (the light voice) is downloaded now, then left off for a while
admin(kokoro=True)
until(lambda: ok(requests.get(B + "/api/admin/voices", headers=H(A)))["status"]["kokoro_ready"], "kokoro download")
admin(kokoro=False)

# ---- styles: Llamble's preset, the game's own, refused ones
speech({"event": "voice_style", "style": "host", "preset": "announcer"},
       {"event": "voice_style", "style": "pirate", "preset": "gruff"},
       {"event": "voice_style", "style": "spy", "preset": "sneaky"},
       {"event": "voice_style", "style": "ghost", "preset": "nope"},
       {"event": "voice_style", "style": "bad style!", "preset": "narrator"})
fails = until(lambda: (lambda f: f if len(f) >= 3 else None)([v for v in voice() if v["op"] == "voice_failed" and "line" not in v]), "style refusals")
assert {(v.get("style"), v["reason"]) for v in fails} == {("spy", "unknown_preset"), ("ghost", "unknown_preset"), (None, "bad_style")}, fails

# ---- a line due now: made, then played for everyone (the GPU wasn't there: the CPU)
speech({"event": "say", "line": "l1", "style": "host", "text": "And they're off!", "priority": "now"})
r = got(lambda v: v["op"] == "voice_ready" and v["line"] == "l1", "l1 ready")
assert r["cached"] is False and r["ms"] > 500, r
for e in (ew, ex, ek):
    c = e.wait(lambda m: m.get("op") == "voice_clip" and m["line"] == "l1", "l1 clip")
    assert c["play"] and c["format"] == "ogg" and base64.b64decode(c["data"])[:4] == b"OggS" and c["volume"] == 1.0 and c["text"] == "And they're off!", {k: v for k, v in c.items() if k != "data"}
starts = [l for l in open(MLOG) if l.startswith("start")]
assert starts[:2] == ["start gpu\n", "start cpu\n"], starts
assert ok(requests.get(B + "/api/admin/voices", headers=H(A)))["status"]["download"]["device"] == "cpu"
req = ming_log()[-1]
assert req["task"] == "VOICE_DESIGN" and "announcer" in req["style"] and req["text"] == "And they're off!", req
# the game's own voice
speech({"event": "say", "line": "l2", "style": "pirate", "text": "And they're off!"})
assert got(lambda v: v["op"] == "voice_ready" and v["line"] == "l2", "l2 ready")["cached"] is False
assert "pirate" in ming_log()[-1]["style"]
# the same voice and words again: from the match's cache, instantly
n = len(ming_log())
speech({"event": "say", "line": "l3", "style": "host", "text": "And they're off!"})
assert got(lambda v: v["op"] == "voice_ready" and v["line"] == "l3", "l3 cached")["cached"] is True
assert len(ming_log()) == n
# no style: the narrator
speech({"event": "say", "line": 7, "text": "Lap one."})
got(lambda v: v["op"] == "voice_ready" and v["line"] == "7", "numbered line")
assert ming_log()[-1]["task"] == "IP" and ming_log()[-1]["ip"] == "UK_George"

# ---- made ahead, played later with timing
speech({"event": "say", "line": "l4", "style": "host", "text": "Final lap!", "priority": "ahead"})
got(lambda v: v["op"] == "voice_ready" and v["line"] == "l4", "l4 ready")
c = ex.wait(lambda m: m.get("op") == "voice_clip" and m["line"] == "l4", "l4 kept")
assert c["play"] is False and c["data"], "made ahead: players keep it"
speech({"event": "play", "line": "l4", "at_ms": 400}, {"event": "play", "line": "nope"})
p = ex.wait(lambda m: m.get("op") == "voice_play" and m["line"] == "l4", "l4 play")
assert 300 <= p["delay_ms"] <= 400 and "data" not in p, p
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "nope", "unknown line")["reason"] == "unknown_line"

# ---- kids: a line that isn't for them never reaches them; one only for them isn't made
speech({"event": "say", "line": "l5", "text": "What the fuck was that"})
ew.wait(lambda m: m.get("op") == "voice_clip" and m["line"] == "l5", "adult hears it")
time.sleep(0.5)
assert ek.clips("l5") == [], "the kid gets nothing"
kconn = ask(ek, {"info": True}, lambda d: "conn" in d, "kid conn")["conn"]
speech({"event": "say", "line": "l6", "text": "What the fuck", "to": kconn})
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "l6", "kid only")["reason"] == "kid_safe"

# ---- a player's "Game voices" volume: 0 means captions only
assert ok(requests.put(B + "/api/users/@me/game-voices", headers=H(X), json={"volume": 0}))["volume"] == 0
speech({"event": "say", "line": "l7", "text": "Muted for xena"})
c = ex.wait(lambda m: m.get("op") == "voice_clip" and m["line"] == "l7", "x caption")
assert c["caption_only"] and "data" not in c and c["volume"] == 0
assert ew.wait(lambda m: m.get("op") == "voice_clip" and m["line"] == "l7", "w audio")["data"]
ok(requests.put(B + "/api/users/@me/game-voices", headers=H(X), json={"volume": 60}))
assert ok(requests.get(B + "/api/users/@me/game-voices", headers=H(X)))["volume"] == 60

# ---- limits: length, empty, lines per minute
speech({"event": "say", "line": "long", "text": "x" * 201}, {"event": "say", "line": "empty", "text": "  "}, {"event": "say", "line": "dup1", "text": "Same id", "priority": "ahead"})
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "long", "too long")["reason"] == "too_long"
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "empty", "empty")["reason"] == "empty"
got(lambda v: v["op"] == "voice_ready" and v.get("line") == "dup1", "dup1")
admin(lines_per_min=1)
speech({"event": "say", "line": "rl", "text": "One more new line"})
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "rl", "rate limited")["reason"] == "rate_limited"
speech({"event": "say", "line": "rl2", "style": "host", "text": "And they're off!"})
assert got(lambda v: v["op"] == "voice_ready" and v.get("line") == "rl2", "cached lines are free")["cached"]
admin(lines_per_min=120)

# ---- cancel: a queued line never comes
open(RTF, "w").write("0.3")
speech({"event": "say", "line": "c1", "text": "A slower line that takes a moment to make.", "priority": "ahead"},
       {"event": "say", "line": "c2", "text": "This one gets canceled before it is made.", "priority": "ahead"},
       {"event": "cancel", "line": "c2"})
got(lambda v: v["op"] == "voice_ready" and v.get("line") == "c1", "c1 ready")
time.sleep(1.5)
assert not [v for v in voice() if v.get("line") == "c2"], "canceled: no answer"
assert not ew.clips("c2")
assert not any("canceled before" in r["text"] for r in ming_log())

# ---- a slow engine: games hear it's busy (captions), Llamble's own speech falls back
open(RTF, "w").write("6.0")
m0 = mark()
speech({"event": "say", "line": "s1", "text": "Slow now."})
got(lambda v: v["op"] == "voice_ready" and v.get("line") == "s1", "s1 ready", 20)
st = got(lambda v: v["op"] == "voice_status" and not v["available"], "status: busy", after=m0)
assert st["reason"] == "busy" and st["fast"] is False and st["model"] == "ming", st
speech({"event": "say", "line": "s2", "text": "Can't now."})
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "s2", "s2 refused")["reason"] == "busy"
assert ew.wait(lambda m: m.get("op") == "voice_clip" and m["line"] == "s2", "s2 caption")["caption_only"]
lt = ok(requests.post(B + "/api/admin/voices/live-test", headers=H(A), json={"text": "Hello there"}))
assert lt["engine"] == "none" and "text" in lt["note"] and lt["ms"] is None, lt
# with Kokoro on, the light voice answers
admin(kokoro=True)
lt = ok(requests.post(B + "/api/admin/voices/live-test", headers=H(A), json={"text": "Hello there"}))
assert lt["engine"] == "kokoro" and "light voice" in lt["note"] and lt["ms"] > 0, lt
# it gets fast again by itself
open(RTF, "w").write("0.05")
m0 = mark()
st = got(lambda v: v["op"] == "voice_status" and v["available"] and v["fast"], "status: recovered", 40, after=m0)
lt = ok(requests.post(B + "/api/admin/voices/live-test", headers=H(A), json={"text": "Hello again"}))
assert lt["engine"] == "ming" and lt["note"] is None, lt

# ---- priorities and the share are the owner's
a = admin(first="llamble", games_max_share=40)
assert a["settings"]["first"] == "llamble" and a["settings"]["games_max_share"] == 40
assert requests.put(B + "/api/admin/voices", headers=H(A), json={"first": "kids"}).status_code == 400
admin(first="games", games_max_share=70)

# ---- the budget: past it, the game hears so
admin(match_budget_s=1)
st = got(lambda v: v["op"] == "voice_status" and v.get("reason") == "budget", "status: budget")
speech({"event": "say", "line": "b1", "text": "Over budget"})
assert got(lambda v: v["op"] == "voice_failed" and v.get("line") == "b1", "b1")["reason"] == "budget"
m0 = mark()
admin(match_budget_s=300)
got(lambda v: v["op"] == "voice_status" and v["available"], "budget back", after=m0)

# ---- a server's managers turn game voices off there
assert requests.put(f"{B}/api/guilds/{gid}/game-voices", headers=H(W), json={"game_voices": False}).status_code == 403
ok(requests.put(f"{B}/api/guilds/{gid}/game-voices", headers=H(A), json={"game_voices": False}))
assert got(lambda v: v["op"] == "voice_status" and v.get("reason") == "off_here", "off here")["available"] is False
assert ok(requests.get(f"{B}/api/guilds/{gid}/game-voices", headers=H(W)))["game_voices"] is False
m0 = mark()
ok(requests.put(f"{B}/api/guilds/{gid}/game-voices", headers=H(A), json={"game_voices": True}))
got(lambda v: v["op"] == "voice_status" and v["available"], "on again", after=m0)
call(W, {"op": "leave"}); call(X, {"op": "leave"}); call(K, {"op": "leave"})

# ---- presets: kid-safe only for kids; your own; the instance's; cloning needs it on and a yes
mine = ok(requests.post(B + "/api/voices/presets", headers=H(W), json={"scope": "personal", "preset": {"name": "Whisper", "mode": "description", "description": "A soft whisper", "kid_safe": False}}))
assert mine["preset"]["id"].startswith("p:")
assert requests.post(B + "/api/voices/presets", headers=H(W), json={"scope": "instance", "preset": {"mode": "builtin", "voice": "US_Emma"}}).status_code == 403
inst = ok(requests.post(B + "/api/voices/presets", headers=H(A), json={"scope": "instance", "preset": {"name": "Coach", "mode": "builtin", "voice": "UK_George", "emotion": "happy", "test_line": "Great job, team!"}}))
names = lambda t: [p["preset"]["name"] for p in ok(requests.get(B + "/api/voices/presets", headers=H(t)))["presets"]]
assert names(W) == ["Narrator", "Announcer", "Calm assistant", "Storyteller", "Robot", "Whisper", "Coach"], names(W)
assert "Whisper" not in names(A) and "Whisper" not in names(K)
f = ok(requests.post(B + "/api/files", headers=H(W), files={"file": ("me.wav", b"RIFF" + b"0" * 4000, "audio/wav")}))
f = f[0] if isinstance(f, list) else f
clone = {"scope": "personal", "preset": {"name": "Me", "mode": "clone", "clone_file": f["id"], "clone_text": "hello"}}
assert "cloning is off" in requests.post(B + "/api/voices/presets", headers=H(W), json=clone).text
admin(cloning=True)
assert "permission" in requests.post(B + "/api/voices/presets", headers=H(W), json=clone).text
cl = ok(requests.post(B + "/api/voices/presets", headers=H(W), json=dict(clone, permission=True)))
assert cl["preset"]["kid_safe"] is False
assert requests.post(B + "/api/voices/presets", headers=H(K), json=dict(clone, permission=True)).status_code in (400, 403)
# "Hear it"
w = requests.post(B + "/api/voices/hear", headers=H(W), json={"id": inst["preset"]["id"]})
assert w.status_code == 200 and w.content[:4] == b"RIFF" and w.headers["x-voice-engine"] == "ming"
assert ming_log()[-1]["text"] == "Great job, team!" and ming_log()[-1]["task"] == "IP"
w = requests.post(B + "/api/voices/hear", headers=H(W), json={"id": cl["preset"]["id"], "text": "Cloned"})
assert w.status_code == 200 and ming_log()[-1]["prompt_wav_path"][0].endswith(f["id"]) and ming_log()[-1]["prompt_text"] == "hello"
assert requests.post(B + "/api/voices/hear", headers=H(K), json={"id": mine["preset"]["id"]}).status_code == 404
assert requests.delete(B + "/api/voices/presets/" + mine["preset"]["id"], headers=H(X)).status_code == 403
ok(requests.delete(B + "/api/voices/presets/" + mine["preset"]["id"], headers=H(W)))

# ---- voicemail greetings in Ming's voice
g = ok(requests.get(f"{B}/api/users/{WID}/greeting", headers=H(A)))
assert g["kind"] == "default" and g["file_id"], g
assert ming_log()[-1]["task"] == "IP" and ming_log()[-1]["text"].startswith("wren can't answer")
print("speech ok")
