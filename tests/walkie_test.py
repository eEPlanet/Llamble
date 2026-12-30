# Walkie: on for everyone and it rings; each person picks who can reach them and how;
# mute times, quick mute, "in a row", urgent; a phone that was away; one device plays it;
# kids and their parents; restricted members; the instance switch and auto-delete.
import io, json, math, sqlite3, struct, sys, threading, time, wave, datetime, requests
B, DATA = sys.argv[1], sys.argv[2]
H = lambda t: {"Authorization": "Bearer " + t}
n = 0
def check(x, why=""):
    global n
    n += 1
    assert x, why
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None
def eventually(f, why="", secs=5):
    t = time.time()
    while time.time() - t < secs:
        if f(): return check(True)
        time.sleep(0.1)
    check(False, why)

s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "master-pass1", "server_name": "Family"}))
M, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 20}))["code"]
def join(u): return ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": u, "password": "pass-word-123"}))["token"]
D, S = join("dad"), join("sam")
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
m_id, d_id, s_id = uid(M), uid(D), uid(S)
def dm_of(t, other): return ok(requests.post(B + "/api/users/@me/channels", headers=H(t), json={"recipient_id": other}))["id"]
dm = dm_of(M, d_id)
sdm0 = dm_of(M, s_id)
party = ok(requests.post(B + "/api/parties", headers=H(M), json={"name": "Family", "user_ids": [d_id, s_id]}))["id"]

buf = io.BytesIO()
with wave.open(buf, "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000)
    w.writeframes(b"".join(struct.pack("<h", int(8000 * math.sin(i / 16000 * 2 * math.pi * 440))) for i in range(16000)))
def up(t): return requests.post(B + "/api/files", headers=H(t), files={"file": ("Walkie.wav", buf.getvalue(), "audio/wav")})
def post_voice(t, cid, voice, **more):
    f = up(t)
    if f.status_code != 200: return f
    return requests.post(f"{B}/api/channels/{cid}/messages", headers=H(t), json={"content": "", "attachments": [{"id": f.json()["id"]}], "voice": voice, **more})
def say(t, cid, urgent=False, ms=2000, **more): return post_voice(t, cid, {"duration_ms": ms, "urgent": urgent, "walkie": True}, **more)
def settings(t, **kw): return ok(requests.patch(B + "/api/walkie", headers=H(t), json=kw))
def get(t): return ok(requests.get(B + "/api/walkie", headers=H(t)))
def state(t, cid, mid): return [x for x in ok(requests.get(f"{B}/api/channels/{cid}/messages", headers=H(t))) if x["id"] == mid][0]["voice"]["walkie"]

become = lambda t, i, st, live=False: requests.post(f"{B}/api/walkie/{i}/state", headers=H(t), json={"state": st, "live": live})

class Phone:
    def __init__(self, t):
        self.got, self.t = [], t
        self.r = requests.get(B + "/api/notify/stream", headers=H(t), stream=True, timeout=120)
        threading.Thread(target=self.run, daemon=True).start()
        time.sleep(0.3)
    def run(self):
        ev = None
        try:
            for line in self.r.iter_lines(decode_unicode=True):
                if line.startswith("event:"): ev = line[6:].strip()
                elif line.startswith("data:") and ev == "notify": self.got.append(json.loads(line[5:]))
        except Exception: pass
    def off(self):
        import socket
        try: self.r.raw._fp.fp.raw._sock.shutdown(socket.SHUT_RDWR)
        except Exception: pass
        self.r.close(); time.sleep(0.4)
    def of(self, mid): return [p for p in self.got if p.get("tag") == "walkie:" + mid and p["kind"] == "walkie"]
    def wait(self, mid, how):
        eventually(lambda: self.of(mid), "no notice")
        p = self.of(mid)[-1]; check(p["how"] == how, p); return p

# everyone starts with it on, and it only rings: nobody plays out loud until they're picked
f = get(D); check(f["prefs"]["mode"] == "on" and f["prefs"]["others"] == "ring" and f["prefs"]["in_a_row"] == 0 and dm in f["reach"], f)
check(dm in get(M)["reach"] and party in get(M)["reach"])
p0 = Phone(D); a = p0.wait(ok(say(M, dm))["id"], "ring"); check(not a["through"]); check(not p0.wait(ok(say(M, dm, urgent=True))["id"], "ring")["through"]); p0.off()
for x in ok(requests.get(f"{B}/api/channels/{dm}/messages", headers=H(M))): ok(become(D, x["id"], "heard")); ok(requests.delete(f"{B}/api/messages/{x['id']}", headers=H(M)))
# off: neither reached nor reaching
settings(D, mode="off"); check(get(D)["reach"] == {} and dm not in get(M)["reach"])
r = say(D, dm); check(r.status_code == 403 and "Turn Walkie on first" in r.text, r.text)
r = say(M, dm); check(r.status_code == 409 and "voice message instead" in r.text, r.text)
check(len(ok(requests.get(f"{B}/api/channels/{dm}/messages", headers=H(M)))) == 0, "nothing is stored when it's off for them")
# on, but everyone blocked: told the same
settings(D, mode="on", others="block"); r2 = say(M, dm); check(r2.status_code == 409 and r2.text == r.text, r2.text)
check(dm not in get(M)["reach"])
# saved by the first version: its starting points become the new ones, choices stay
def raw(uid, **v):
    c = sqlite3.connect(DATA + "/llamble.db", timeout=20); c.execute("INSERT OR REPLACE INTO walkie_prefs VALUES (?,?)", (uid, json.dumps(v))); c.commit(); c.close()
raw(s_id, mode="on", others="block", in_a_row=3, places={sdm0: {"how": "block", "through": "never"}}); o = get(S)["prefs"]
check(o["others"] == "ring" and o["in_a_row"] == 0 and o["places"][sdm0]["how"] == "block", o)
settings(S, others="block"); check(get(S)["prefs"]["others"] == "block", "chosen since: it stays")
raw(s_id, mode="off", others="block"); check(get(S)["prefs"]["mode"] == "off", "off stays off")
# the rest starts from everyone blocked
settings(M, others="block", in_a_row=3); settings(D, in_a_row=3)

phone = Phone(D)
P = lambda how, through="urgent": {"how": how, "through": through}
settings(D, places={dm: P("loud")}, max_secs=20, tz="UTC")
check(get(M)["reach"] == {dm: 20}, get(M))
m = ok(say(M, dm)); mid = m["id"]
p = phone.wait(mid, "loud")
check(p["through"] is False and p["volume"] == 70 and p["file_id"] == m["attachments"][0]["id"] and p["title"] == "maya" and p["follow_phone"] and p["can_talk"] is False, p)
check(not [x for x in phone.got if x.get("tag") == "m:" + mid], "no ordinary notification as well")
check(state(M, dm, mid)["to"] == {d_id: "sent"})
# the phone can fetch the recording
check(requests.get(f"{B}/api/files/{p['file_id']}", headers=H(D)).status_code == 200)
# one device plays it
claim = lambda t, i: ok(requests.post(f"{B}/api/walkie/{i}/claim", headers=H(t)))["play"]
check(claim(D, mid) is True and claim(D, mid) is False)
check(requests.post(f"{B}/api/walkie/{mid}/claim", headers=H(S)).status_code == 404)
check(become(S, mid, "heard").status_code == 404)
ok(become(D, mid, "heard", True))
check(state(M, dm, mid)["to"] == {d_id: "played"})
ok(become(D, mid, "rang")); check(state(M, dm, mid)["to"] == {d_id: "played"}, "never goes back")
eventually(lambda: any(x["kind"] == "walkie_end" for x in phone.got if "kind" in x), "other devices stop")
box = lambda t: [x["id"] for x in ok(requests.get(B + "/api/voicemail", headers=H(t)))]
check(box(D) == [], "heard at once: not in Voicemail")

# ring; tapped later: heard, and still in Voicemail until removed
settings(D, places={dm: P("ring")})
mid = ok(say(M, dm))["id"]; phone.wait(mid, "ring"); check(box(D) == [mid] and box(M) == [])
ok(become(D, mid, "rang")); check(state(M, dm, mid)["to"][d_id] == "rang")
ok(requests.post(f"{B}/api/channels/{dm}/messages/{mid}/ack", headers=H(D)))
check(state(M, dm, mid)["to"][d_id] == "heard" and box(D) == [mid])
ok(requests.delete(f"{B}/api/voicemail/{mid}", headers=H(D))); check(box(D) == [])

def quiet(why, urgent=False):
    i = ok(say(M, dm, urgent))["id"]; time.sleep(0.3)
    check(not phone.of(i), why); check(state(M, dm, i)["to"][d_id] == "saved", why); check(i in box(D), why); return i
ME = lambda: ok(requests.post(f"{B}/api/channels/{dm}/messages", headers=H(D), json={"content": "ok"}))  # (answers, so "in a row" starts over)
settings(D, places={dm: P("loud")})
# in a row
ME(); [phone.wait(ok(say(M, dm))["id"], "loud") for _ in range(3)]; quiet("a 4th in a row is saved")
i = ok(say(M, dm, True))["id"]; check(phone.wait(i, "loud")["through"] is True, "urgent isn't counted out")
ME(); phone.wait(ok(say(M, dm))["id"], "loud"); settings(D, in_a_row=0)
# silent until turned on, quick mute: urgent gets through, unless they said never
settings(D, mode="silent"); quiet("silent")
i = ok(say(M, dm, True))["id"]; p = phone.wait(i, "loud"); check(p["through"] and p["title"] == "URGENT: maya" and p["urgent"], p)
settings(D, places={dm: P("loud", "never")}); quiet("never means never", True)
settings(D, places={dm: P("loud", "always")}); check(phone.wait(ok(say(M, dm))["id"], "loud")["through"])
settings(D, mode="on", places={dm: P("loud")}, muted_until=int(time.time() * 1000) + 60000); quiet("quick mute")
settings(D, muted_until=int(time.time() * 1000) - 1); phone.wait(ok(say(M, dm))["id"], "loud")
# mute times, in their own time zone
now = datetime.datetime.now(datetime.timezone.utc)
hm = lambda off: (now + datetime.timedelta(minutes=off)).strftime("%H:%M")
def mute(then, a=-60, b=60, tz="UTC"): return settings(D, tz=tz, mutes=[{"name": "Work", "on": True, "days": [0, 1, 2, 3, 4, 5, 6], "start": hm(a), "end": hm(b), "then": then}])
mute("save"); quiet("mute time")
check(phone.wait(ok(say(M, dm, True))["id"], "loud")["through"])
mute("ring"); phone.wait(ok(say(M, dm))["id"], "ring")
mute("headphones"); check(phone.wait(ok(say(M, dm))["id"], "loud")["headphones"])
settings(D, headphones=True, places={dm: P("loud", "always")}); q = phone.wait(ok(say(M, dm))["id"], "loud"); check(q["through"] and q["headphones"], "headphones only, even for the ones that get through"); settings(D, headphones=False, places={dm: P("loud", "urgent")})
mute("save", 60, 120); phone.wait(ok(say(M, dm))["id"], "loud")
mute("save", tz="Asia/Tokyo"); phone.wait(ok(say(M, dm))["id"], "loud"); settings(D, mutes=[], tz="UTC")
# longer than they take unasked: rings. Far too long: refused
phone.wait(ok(say(M, dm, ms=60000))["id"], "ring")
check(say(M, dm, ms=300000).status_code == 400)
for bad in ({"mode": "loud"}, {"others": "loud"}, {"places": {dm: {"how": "x"}}}, {"mutes": [{"start": "9pm"}]}, {"mutes": [{"then": "x"}]}):
    check(requests.patch(B + "/api/walkie", headers=H(D), json=bad).status_code == 400, bad)

# the phone was away: from the last minute it still plays, urgent plays, older rings, heard or muted ones don't come back
phone.off()
db = sqlite3.connect(DATA + "/llamble.db", timeout=20)
db.execute("UPDATE walkie_to SET state = 'heard'"); db.commit()
a = ok(say(M, dm))["id"]; b = ok(say(M, dm))["id"]; c = ok(say(M, dm, True))["id"]; h = ok(say(M, dm))["id"]; ok(become(D, h, "heard"))
for i in (a, c): db.execute("UPDATE messages SET created_at = created_at - 3600000 WHERE id = ?", (i,))
db.commit()
phone = Phone(D)
check(phone.wait(a, "ring")["late"]); phone.wait(b, "loud"); check(phone.wait(c, "loud")["through"]); check(not phone.of(h))
phone.off(); settings(D, mode="silent"); phone = Phone(D); time.sleep(0.3)
check(not phone.of(b) and phone.of(c), "muted since: only the urgent one")
for i in (a, b, c): ok(become(D, i, "heard"))
phone.off(); settings(D, mode="on"); phone = Phone(D); check(not phone.got)

# a party: each person by their own settings; people with it off aren't reached
i = say(M, party); check(i.status_code == 409 and "Nobody here" in i.text)
settings(D, places={dm: P("loud"), party: P("ring")})
mm = ok(say(M, party)); p = phone.wait(mm["id"], "ring"); check(p["title"] == "maya to Family" and set(mm["voice"]["walkie"]["to"]) == {d_id}, p)
ps = Phone(S); settings(S, mode="on", others="ring"); mm = ok(say(M, party)); ps.wait(mm["id"], "ring"); check(set(mm["voice"]["walkie"]["to"]) == {d_id, s_id})
# not in servers, not with words, not to someone who blocked you
general = [c for c in ok(requests.post(B + "/api/guilds", headers=H(M), json={"name": "Test"}))["channels"] if c["kind"] == "text"][0]["id"]
check(say(M, general).status_code == 400)
check(say(M, dm, content="hello").status_code == 400)
ok(requests.put(f"{B}/api/blocks/{m_id}", headers=H(S)))
check(s_id not in ok(say(M, party))["voice"]["walkie"]["to"], "blocked people aren't reached")

# keep and auto-delete
k = ok(say(M, dm))["id"]; g = ok(say(M, dm))["id"]
check(ok(requests.post(f"{B}/api/walkie/{k}/keep", headers=H(D), json={"on": True}))["voice"]["walkie"]["kept"] is True)
check(requests.post(f"{B}/api/walkie/{k}/keep", headers=H(S), json={"on": False}).status_code == 404)
w = state(M, dm, g); check(abs(w["until"] - time.time() * 1000 - 72 * 3600000) < 60000 and not w["kept"], w)

# kids: a parent turns it on and picks whose voice plays; quiet hours let parents through
kid = ok(requests.post(B + "/api/kids", headers=H(M), json={"username": "riley", "password": "kid-pass-123", "display_name": "Riley"}))
kid_id = kid.get("user", kid)["id"]
K = ok(requests.post(B + "/api/auth/login", json={"username": "riley", "password": "kid-pass-123"}))["token"]
ok(requests.post(f"{B}/api/kids/{kid_id}/contacts", headers=H(M), json={"user": "dad"}))
ok(requests.post(f"{B}/api/kids/{kid_id}/guilds", headers=H(M), json={"guild_id": gid}))
kdm, ddm = dm_of(M, kid_id), dm_of(D, kid_id)
k0 = get(K)["kid"]; check(k0["on"] and k0["loud"] == "none" and not k0["parents_through"], k0); kp0 = Phone(K); check(not kp0.wait(ok(say(M, kdm))["id"], "ring")["through"], "a kid's phone only rings too"); kp0.off()
ks = lambda **kw: ok(requests.post(f"{B}/api/kids/{kid_id}/settings", headers=H(M), json=kw))
W = {"on": True, "loud": "parents", "parents_through": True, "can_turn_off": False}
ks(walkie=W); kp = Phone(K)
settings(D, others="ring"); settings(M, others="ring")
check(settings(K, mode="off", volume=40)["prefs"]["volume"] == 40)
p = kp.wait(ok(say(M, kdm))["id"], "loud"); check(p["volume"] == 40 and p["can_talk"] and p["through"], "the kid can't turn it off")
kp.wait(ok(say(D, ddm))["id"], "ring")
ks(walkie={**W, "loud": "approved"}); kp.wait(ok(say(D, ddm))["id"], "loud")
ks(quiet={"enabled": True, "start": hm(-60), "end": hm(60), "days": [0, 1, 2, 3, 4, 5, 6], "utc_offset_min": 0})
kp.wait(ok(say(M, kdm))["id"], "loud"); i = ok(say(D, ddm)); check(i["voice"]["walkie"]["to"][kid_id] == "saved")
ok(say(K, kdm)); r = say(K, ddm); check(r.status_code == 400 and "quiet hours" in r.text, "only their parents")
check(requests.post(f"{B}/api/channels/{kdm}/messages", headers=H(K), json={"content": "hi"}).status_code == 400, "typing still waits")
ks(walkie={**W, "parents_through": False}); check(say(K, kdm).status_code == 400)
check(ok(say(M, kdm))["voice"]["walkie"]["to"][kid_id] == "saved")
ks(quiet={"enabled": False}, walkie={**W, "can_turn_off": True}); settings(K, mode="off"); check(say(M, kdm).status_code == 409)
check(requests.post(f"{B}/api/kids/{kid_id}/settings", headers=H(M), json={"walkie": {**W, "loud": "x"}}).status_code == 400)
ks(walkie={**W, "on": False}); check(say(K, kdm).status_code == 403 and get(K)["kid"]["on"] is False)

# restricted members: off unless the admin says, then listen or talk
def limit(w, text="write", **more):
    return ok(requests.put(f"{B}/api/admin/users/{s_id}/restrict", headers=H(M), json={"limits": {"text": text, "walkie": w, "dms": "servers", "parties": "any", "servers": {gid: None}, "see_people": "everyone", "history": True, "open_files": True, **more}}))
ok(requests.delete(f"{B}/api/blocks/{m_id}", headers=H(S)))
settings(S, mode="on", others="ring"); settings(M, others="ring")
sdm = dm_of(M, s_id); ps = Phone(S)
limit("off"); check(say(M, sdm).status_code == 409); r = say(S, sdm); check(r.status_code == 403, r.text)
check(requests.patch(B + "/api/walkie", headers=H(S), json={"volume": 50}).status_code == 403)
limit("listen"); i = ok(say(M, sdm))["id"]; p = ps.wait(i, "ring"); check(p["can_talk"] is False)
check(requests.get(f"{B}/api/files/{p['file_id']}", headers=H(S)).status_code == 200); ok(become(S, i, "heard"))
r = say(S, sdm); check(r.status_code == 403, r.text)
limit("talk", "read"); ok(say(S, sdm)); check(sdm in get(S)["reach"])
r = requests.post(f"{B}/api/channels/{sdm}/messages", headers=H(S), json={"content": "typed"}); check(r.status_code == 403, "talking isn't writing")
r = post_voice(S, sdm, {"duration_ms": 900}); check(r.status_code == 403, "nor a voice message")
limit("talk", "off"); check(say(S, sdm).status_code == 403 and say(M, sdm).status_code == 409)

# recordings nobody kept delete themselves; kept ones don't (run_all: the janitor runs every 2 s)
for i in (k, g): db.execute("UPDATE messages SET created_at = created_at - 73 * 3600000 WHERE id = ?", (i,))
db.commit()
ids = lambda: [x["id"] for x in ok(requests.get(f"{B}/api/channels/{dm}/messages?limit=100", headers=H(M)))]
eventually(lambda: g not in ids(), "old ones go", 8); check(k in ids(), "kept ones stay")

# the instance switch: gone for everyone
ok(requests.put(B + "/api/admin/settings", headers=H(M), json={"walkie_keep_hours": 0}))
feat = lambda **kw: ok(requests.put(B + "/api/admin/features", headers=H(M), json=kw))
vm = lambda t: requests.get(B + "/api/voicemail", headers=H(t))
# calls off: Voicemail is still there for missed Walkie messages
settings(D, mode="silent"); missed = ok(say(M, dm))["id"]; feat(calls=False); check(missed in str(ok(vm(D)))); feat(calls=True)
# off for the whole instance (Settings, Features)
feat(dms=False, parties=False); check(ok(requests.get(B + "/api/admin/features", headers=H(M)))["on"]["walkie"]); check(requests.patch(B + "/api/walkie", headers=H(M), json={"mode": "on"}).status_code == 403); feat(dms=True, parties=True)
feat(walkie=False); check(missed not in str(ok(vm(D))))
check(get(M).get("off") is True and get(M)["reach"] == {})
r = say(M, dm); check(r.status_code == 403 and "on this instance" in r.text, r.text)
check(requests.patch(B + "/api/walkie", headers=H(M), json={"mode": "on"}).status_code == 403)
check(ok(requests.get(B + "/api/admin/settings", headers=H(M)))["settings"]["walkie_keep_hours"] == 1)
print(f"walkie ok ({n} checks)")
