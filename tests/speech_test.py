# The speech engine (tts) and games asking for speech (SPEECH_PROTOCOL.md), with
# tests/fake_ming.py as the Ming worker and tests/fake_rt_server.py as the game server:
# voice_status at the start and on changes (no voice, ready, slow, busy, budget, a server
# turning game voices off), the caption fallback, the model download (docs and pictures
# skipped), the GPU falling back to the CPU, styles (Llamble's presets, the game's own, refused
# ones), lines due now and made ahead (play, timing), the per-match cache, cancel, limits
# (length, lines per minute, budget), the kid check, a player's "Game voices" volume, live
# "Hey Llamble" speech falling back to Kokoro or text when the engine is slow (and recovering),
# presets (kid-safe only for kids, cloning needs it on and a permission), "Hear it", and
# voicemail greetings in Ming's voice. Then (a second game, sp.quiz): warm-up of the game's fixed
# lines only when the engine is idle (and picking up where it paused), lines made in the lobby
# (voice_lobby) carried into the match, say_many, need_by_ms ordering, voice_progress (asked and
# pushed), the shared cache across matches (and cleared on update and removal), media_play
# only for clips the manifest names, and the owner's saved voice lines (warm-up off by default,
# each game's space, clear one or all, keep none: nothing written and warm-up blocked, keep
# days: lines not used expire).
# Needs LLAMBLE_MING_BIN=tests/fake_ming.py, FAKE_MING_RTF_FILE=/tmp/fake_ming_rtf,
# FAKE_MING_LOG=/tmp/fake_ming.log, FAKE_MING_NO_GPU=1, LLAMBLE_TTS_RECOVER_MS=1500,
# LLAMBLE_HF_ENDPOINT=http://127.0.0.1:8097 (mock_hf.py), LLAMBLE_VOICE_MODELS_URL=http://127.0.0.1:8094,
# LLAMBLE_TTS_BIN=tests/fake_tts.py, LLAMBLE_STORE_URL=http://127.0.0.1:8188,
# LLAMBLE_TTS_DAY_MS=6000, LLAMBLE_TTS_EXPIRE_POLL_MS=200 (run_all.sh sets them).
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
    def __init__(self, t, pkg=PKG):
        self.ev = []
        self.pkg = pkg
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
            if m.get("t") in ("GAME", "GAME_RT") and m["d"].get("package") == self.pkg:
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
        self.ws.send(json.dumps({"op": "game_rt", "package": self.pkg, "msg": msg}))

def call(t, msg, pkg=PKG):
    return ok(requests.post(B + "/api/games/call", headers=H(t), json={"package": pkg, "msg": msg}))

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

# warm-up is off by default (the owner turns it on); lines are kept until the cache is full
g0 = ok(requests.get(B + "/api/admin/voices", headers=H(A)))["settings"]
assert g0["warm_up"] is False and g0["keep_lines"] == "until_full" and g0["keep_days"] == 30, g0
assert requests.put(B + "/api/admin/voices", headers=H(A), json={"keep_lines": "forever"}).status_code == 400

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

# ======== a second game: warm-up, lobby time, batches, need_by, progress, shared, media
Q = "sp.quiz"
WARM = [{"line": f"q{i}", "text": f"Question {i}. Which planet is number {i} from the sun?", "style": "host"} for i in range(1, 7)]
def quiz(version):
    m = dict(manifest, id=Q, name="Quiz Night", version=version,
             games=[{"id": "quiz", "name": "Quiz", "slots": {"min": 1, "max": 4}, "kids_ok": True, "server": "dedicated"}],
             voices=[{"id": "quizhost", "name": "Quiz host", "mode": "description", "description": "A bright game show host."}],
             speech={"lobby": True, "warm": "speech/warm.json", "media": ["filler/sponsor1.ogg", "./filler/sponsor.webm"]})
    files = dict(FILES)
    files["speech/warm.json"] = json.dumps({"styles": {"host": "quizhost"}, "lines": WARM + [{"line": "bad", "text": "x", "style": "nope"}]}).encode()
    files["filler/sponsor1.ogg"] = b"OggS" + b"\0" * 100
    files["filler/secret.ogg"] = b"OggS" + b"\0" * 50
    return fake_store.signed_package(m, files)
open(RTF, "w").write("0.05")
ok(requests.post(B + "/api/games/packages", headers=H(A), data=quiz("1.0.0")))
def warm():
    return next((w for w in ok(requests.get(B + "/api/admin/voices", headers=H(A)))["status"]["warm"] if w["package"] == Q), None)
w = until(warm, "warm entry")
assert w["total"] == 6 and w["done"] == 0 and w["skipped"] == 1 and w["state"] == "off" and w["name"] == "Quiz Night", w
time.sleep(1.5)
assert warm()["done"] == 0, "warm-up off: nothing made"

# ---- lobby time: the game server hears voice_lobby with the next match's id and makes names
qw, qx = Ear(W, Q), Ear(X, Q)
assert call(W, {"op": "host", "game": "quiz", "origin": {"guild": gid}, "join": "open"}, Q)["ok"]
QL = qw.wait(lambda m: m["op"] == "lobby" and m["lobby"]["members"], "quiz lobby", rt=False)["lobby"]["id"]
assert call(X, {"op": "join", "id": QL}, Q)["ok"]
until(lambda: len([l for l in ming_log() if l["text"] in ("wren is here!", "xena is here!")]) == 2, "names made in the lobby")
call(X, {"op": "ready", "on": True}, Q)
assert call(W, {"op": "start"}, Q)["ok"]
S2 = qw.wait(lambda m: m["op"] == "start", "quiz start", rt=False)["session"]
qw.wait(lambda m: m["op"] == "rt_snap", "quiz snap"); qx.wait(lambda m: m["op"] == "rt_snap", "quiz snap x")
def qask(d, pred, what):
    before = len([m for m in qw.rt() if m["op"] == "rt_msg" and pred(m["d"])])
    qw.send({"op": "rt_send", "session": S2, "d": d})
    end = time.time() + 10
    while time.time() < end:
        hits = [m for m in qw.rt() if m["op"] == "rt_msg" and pred(m["d"])]
        if len(hits) > before: return hits[-1]["d"]
        time.sleep(0.03)
    raise AssertionError("timed out waiting for " + what)
def qvoice():
    return qask({"ask": "voice"}, lambda d: "voice" in d, "quiz voice log")["voice"]
def qspeech(*events):
    qw.send({"op": "rt_send", "session": S2, "d": {"speech": list(events)}})
def qgot(pred, what, timeout=15, after=0):
    return until(lambda: next((v for v in qvoice()[after:] if pred(v)), None), what, timeout)
lob = [v for v in qvoice() if v["op"] == "voice_lobby"]
assert lob and all(v["match"] == S2 for v in lob), "voice_lobby carries the id the match got"
assert {"wren", "xena"} <= {p["name"] for p in lob[-1]["players"]}, lob[-1]
assert lob[0]["game"] == "quiz"
for n in ("wren", "xena"):
    assert qgot(lambda v: v["op"] == "voice_ready" and v.get("line") == f"name-{n}", f"name-{n} ready")
assert qgot(lambda v: v["op"] == "voice_status", "status in the lobby")["available"] is True
# made in the lobby, played in the match: the clip itself comes with the play
n = len(ming_log())
qspeech({"event": "play", "line": "name-xena", "at_ms": 200})
# (made before the match: the clip comes with the play; made as it started: kept, then voice_play)
c = qx.wait(lambda m: m.get("line") == "name-xena" and (m.get("op") == "voice_play" or (m.get("op") == "voice_clip" and m["play"])), "lobby line played")
assert any(m.get("data") and m["text"] == "xena is here!" for m in qx.clips("name-xena")), qx.clips("name-xena")
assert len(ming_log()) == n, "not made again"

# ---- say_many: one answer per line; past 64 lines, too_many
qspeech({"event": "voice_style", "style": "host", "preset": "quizhost"})
batch = [{"line": f"d{i}", "text": "Ding!", "priority": "ahead"} for i in range(66)] + [{"line": "long2", "text": "y" * 201}]
qspeech({"event": "say_many", "lines": batch})
qgot(lambda v: v["op"] == "voice_ready" and v.get("line") == "d63", "batch's last line")
vs = qvoice()
assert len({v["line"] for v in vs if v["op"] == "voice_ready" and v["line"].startswith("d")}) == 64
assert {v["line"] for v in vs if v["op"] == "voice_failed" and v.get("reason") == "too_many"} == {"d64", "d65", "long2"}
assert len([l for l in ming_log() if l["text"] == "Ding!"]) == 1, "the same words ride along: made once"

# ---- need_by_ms: made-ahead lines in the order they're needed; a missed one still comes
open(RTF, "w").write("0.4")
qspeech({"event": "say", "line": "blocker", "text": "A long line that keeps the engine busy for a moment.", "priority": "ahead"})
until(lambda: any(l["text"].startswith("A long line that keeps") for l in ming_log()), "blocker started")
m0 = len(qvoice())
qspeech({"event": "say_many", "lines": [
    {"line": "na", "text": "Reveal A.", "priority": "ahead", "need_by_ms": 9000},
    {"line": "nb", "text": "Reveal B.", "priority": "ahead"},
    {"line": "nc", "text": "Reveal C.", "priority": "ahead", "need_by_ms": 1},
    {"line": "nd", "text": "Reveal D.", "priority": "ahead", "need_by_ms": 5000}]})
p = qgot(lambda v: v["op"] == "voice_progress" and "missing" not in v and v["waiting"] > 0, "progress pushed while waiting", after=m0)
assert p["eta_ms"] > 0, p
qspeech({"event": "voice_progress_ask", "lines": ["na", "nb", "nc", "nd", "zz"]})
p = qgot(lambda v: v["op"] == "voice_progress" and "missing" in v, "progress asked", after=m0)
assert p["missing"] == 1 and p["waiting"] + p["ready"] == 4 and p["warm"] == {"ready": 0, "total": 6}, p
for l in ("na", "nb", "nc", "nd"):
    qgot(lambda v: v["op"] == "voice_ready" and v.get("line") == l, l + " ready", 30)
order = [l["text"] for l in ming_log() if l["text"].startswith("Reveal")]
assert order == ["Reveal C.", "Reveal D.", "Reveal A.", "Reveal B."], order
qgot(lambda v: v["op"] == "voice_progress" and "missing" not in v and v["waiting"] == 0, "progress: all done", after=m0)

# ---- warm-up: only when nothing else waits, and it picks up where it paused
qspeech({"event": "say_many", "lines": [{"line": f"g{i}", "text": f"Game line number {i} here.", "priority": "ahead"} for i in range(4)]})
until(lambda: any(l["text"] == "Game line number 0 here." for l in ming_log()), "game lines started")
admin(warm_up=True)
for i in range(4):
    qgot(lambda v: v["op"] == "voice_ready" and v.get("line") == f"g{i}", f"g{i}", 30)
until(lambda: warm()["done"] >= 1, "warm-up started", 30)
admin(warm_up=False)
time.sleep(2.5)
d1 = warm()["done"]
time.sleep(2)
assert warm()["done"] == d1 < 6 and warm()["state"] == "off", warm()
admin(warm_up=True)
until(lambda: warm()["done"] == 6, "warm-up finished", 60)
assert warm()["state"] == "done"
texts = [l["text"] for l in ming_log()]
first_warm = min(i for i, t in enumerate(texts) if t.startswith("Question "))
last_game = max(i for i, t in enumerate(texts) if t.startswith("Game line number"))
assert last_game < first_warm, "warm-up waited until the game's lines were made"
assert all(texts.count(x["text"]) == 1 for x in WARM), "resumed: none made twice"
assert "game show host" in ming_log()[first_warm]["style"], ming_log()[first_warm]
open(RTF, "w").write("0.05")
# a warmed line in a match: instant, from the shared cache
n = len(ming_log())
qspeech({"event": "say", "line": "q3", "text": WARM[2]["text"], "style": "host", "shared": True, "priority": "ahead"})
assert qgot(lambda v: v["op"] == "voice_ready" and v.get("line") == "q3", "warm line")["cached"] is True
assert len(ming_log()) == n
qspeech({"event": "voice_progress_ask"})
assert qgot(lambda v: v["op"] == "voice_progress" and v.get("warm", {}).get("ready") == 6, "warm counts")["warm"]["total"] == 6

# ---- media_play: only clips the manifest names, for everyone, timed like play
qspeech({"event": "media_play", "path": "filler/sponsor1.ogg", "at_ms": 300}, {"event": "media_play", "path": "filler/secret.ogg"})
mp = qx.wait(lambda m: m.get("op") == "media_play", "media_play")
assert mp["path"] == "filler/sponsor1.ogg" and 200 <= mp["delay_ms"] <= 300 and mp["url"] == f"/api/games/media/{Q}/filler/sponsor1.ogg", mp
assert qgot(lambda v: v["op"] == "voice_failed" and v.get("media") == "filler/secret.ogg", "unnamed clip")["reason"] == "unknown_media"
time.sleep(0.3)
assert [m["path"] for m in qw.rt() if m.get("op") == "media_play"] == ["filler/sponsor1.ogg"]
r = requests.get(f"{B}/api/games/media/{Q}/filler/sponsor1.ogg", headers=H(W))
assert r.status_code == 200 and r.headers["content-type"] == "audio/ogg" and r.content[:4] == b"OggS"
assert requests.get(f"{B}/api/games/media/{Q}/filler/secret.ogg", headers=H(W)).status_code == 404
assert requests.get(f"{B}/api/games/media/{Q}/speech/warm.json", headers=H(W)).status_code == 404
qspeech({"event": "media_stop"})
qx.wait(lambda m: m.get("op") == "media_stop", "media_stop")

# ---- shared across matches: a line marked shared is there in another lobby's match
qspeech({"event": "say", "line": "w1", "text": "Welcome to Quiz Night!", "style": "host", "shared": True},
        {"event": "say", "line": "p1", "text": "Good luck, wren!", "style": "host"})
assert qgot(lambda v: v["op"] == "voice_ready" and v.get("line") == "w1", "shared line")["cached"] is False
qgot(lambda v: v["op"] == "voice_ready" and v.get("line") == "p1", "own line")
shared_before = ok(requests.get(B + "/api/admin/voices", headers=H(A)))["status"]["shared"]
assert shared_before["lines"] == 7 and shared_before["bytes"] > 0, shared_before
call(W, {"op": "leave"}, Q); call(X, {"op": "leave"}, Q)
qx2 = Ear(X, Q)
assert call(X, {"op": "host", "game": "quiz", "origin": {"guild": gid}, "join": "open"}, Q)["ok"]
assert call(X, {"op": "start"}, Q)["ok"]
S3 = qx2.wait(lambda m: m["op"] == "start", "second quiz start", rt=False)["session"]
assert S3 != S2
qx2.wait(lambda m: m["op"] == "rt_snap", "second quiz snap")
def x3(*events):
    qx2.send({"op": "rt_send", "session": S3, "d": {"speech": list(events)}})
def x3voice():
    before = len([m for m in qx2.rt() if m["op"] == "rt_msg" and "voice" in m["d"]])
    qx2.send({"op": "rt_send", "session": S3, "d": {"ask": "voice"}})
    return until(lambda: (lambda h: h[-1]["d"]["voice"] if len(h) > before else None)([m for m in qx2.rt() if m["op"] == "rt_msg" and "voice" in m["d"]]), "voice log 3")
n = len(ming_log())
x3({"event": "voice_style", "style": "host", "preset": "quizhost"},
   {"event": "say", "line": "w1", "text": "Welcome to Quiz Night!", "style": "host", "shared": True},
   {"event": "say", "line": "p1", "text": "Good luck, wren!", "style": "host"})
r1 = until(lambda: next((v for v in x3voice() if v["op"] == "voice_ready" and v.get("line") == "w1"), None), "w1 in another match")
r2 = until(lambda: next((v for v in x3voice() if v["op"] == "voice_ready" and v.get("line") == "p1"), None), "p1 in another match")
assert r1["cached"] is True and r2["cached"] is False, (r1, r2)
assert [l["text"] for l in ming_log()[n:] if not l["text"].endswith(" is here!")] == ["Good luck, wren!"], "only the line that wasn't shared was made again"

# ---- saved voice lines: each game's space, clear one, days, keep none, clear all
def sv():
    return ok(requests.get(B + "/api/admin/voices/saved", headers=H(A)))
def qsaved():
    return next((x for x in sv()["games"] if x["package"] == Q), None)
def x3ready(line):
    return until(lambda: next((v for v in x3voice() if v["op"] == "voice_ready" and v.get("line") == line), None), line + " in match 3", 15)
assert requests.get(B + "/api/admin/voices/saved", headers=H(W)).status_code == 403
assert requests.delete(f"{B}/api/admin/voices/saved/{Q}", headers=H(W)).status_code == 403
assert requests.delete(B + "/api/admin/voices/saved", headers=H(W)).status_code == 403
l0 = sv()
assert qsaved() == {"package": Q, "name": "Quiz Night", "bytes": shared_before["bytes"], "lines": 7}, l0
assert l0["lines"] == 7 and l0["bytes"] == shared_before["bytes"] and l0["keep_lines"] == "until_full", l0
# clear one game (warm-up off so it doesn't make them again): the match goes on, lines are made again
admin(warm_up=False)
r = ok(requests.delete(f"{B}/api/admin/voices/saved/{Q}", headers=H(A)))
assert r["lines"] == 7 and r["bytes"] == shared_before["bytes"], r
assert qsaved() is None and sv()["lines"] == 0
assert warm()["done"] == 0
n = len(ming_log())
x3({"event": "say", "line": "r2", "text": "Round two!", "style": "host", "shared": True},
   {"event": "say", "line": "w1b", "text": WARM[0]["text"], "style": "host", "shared": True})
assert x3ready("r2")["cached"] is False and x3ready("w1b")["cached"] is False
assert [l["text"] for l in ming_log()[n:]] == ["Round two!", WARM[0]["text"]], "cleared lines are made again"
until(lambda: (qsaved() or {}).get("lines") == 2, "made again and saved")
# a line the match already has still plays from its own cache
x3({"event": "say", "line": "w1c", "text": "Welcome to Quiz Night!", "style": "host", "shared": True})
assert x3ready("w1c")["cached"] is True

# keep days (a "day" is 6 s here): a line used since stays, the rest go
admin(warm_up=True)
until(lambda: warm()["done"] == 6, "warmed again", 30)
admin(warm_up=False)
assert sv()["lines"] == 7
s1 = admin(keep_lines="days", keep_days=0)["settings"]
assert s1["keep_lines"] == "days" and s1["keep_days"] == 1, s1
time.sleep(2)
x3({"event": "say", "line": "w2b", "text": WARM[1]["text"], "style": "host", "shared": True})
assert x3ready("w2b")["cached"] is True
until(lambda: sv()["lines"] == 1, "lines not used in a day gone", 15)
assert warm()["done"] == 1, warm()
until(lambda: sv()["lines"] == 0, "the used one goes a day after its use", 15)

# keep none: what's there is deleted, nothing new is written, warm-up can't run
admin(keep_lines="until_full", warm_up=True)
until(lambda: sv()["lines"] == 6, "warmed for keep none", 30)
s2 = admin(keep_lines="none")
assert s2["settings"]["keep_lines"] == "none" and s2["settings"]["warm_up"] is True
assert sv()["games"] == [] and sv()["lines"] == 0 and s2["status"]["shared"]["lines"] == 0
assert warm()["state"] == "not_kept" and warm()["done"] == 0, warm()
n = len(ming_log())
x3({"event": "say", "line": "r3", "text": "Round three!", "style": "host", "shared": True})
assert x3ready("r3")["cached"] is False
time.sleep(1.5)
assert [l["text"] for l in ming_log()[n:]] == ["Round three!"], "warm-up doesn't run"
assert sv()["lines"] == 0 and warm()["done"] == 0
pn = len([v for v in x3voice() if v["op"] == "voice_progress"])
x3({"event": "voice_progress_ask"})
pg = until(lambda: (lambda ps: ps[-1] if len(ps) > pn else None)([v for v in x3voice() if v["op"] == "voice_progress"]), "progress with keep none")
assert "warm" not in pg, pg

# clear all
admin(keep_lines="until_full")
until(lambda: sv()["lines"] == 6, "warmed for clear all", 30)
admin(warm_up=False)
r = ok(requests.delete(B + "/api/admin/voices/saved", headers=H(A)))
assert r["lines"] == 6 and r["bytes"] > 0, r
assert sv() == {"games": [], "bytes": 0, "lines": 0, "keep_lines": "until_full", "keep_days": 1}, sv()
call(X, {"op": "leave"}, Q)

# ---- an update clears the game's shared lines (and warms the new version); removal clears all
admin(warm_up=False)
ok(requests.post(B + "/api/games/packages", headers=H(A), data=quiz("1.0.1")))
w = until(lambda: (lambda x: x if x and x["version"] == "1.0.1" else None)(warm()), "warm for 1.0.1")
assert w["done"] == 0 and w["total"] == 6, w
assert ok(requests.get(B + "/api/admin/voices", headers=H(A)))["status"]["shared"]["lines"] == 0
ok(requests.delete(B + "/api/games/packages/" + Q, headers=H(A)))
until(lambda: warm() is None, "warm entry gone")
admin(warm_up=True)
print("speech ok")
