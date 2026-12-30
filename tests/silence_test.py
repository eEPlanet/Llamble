# Silence, the bell: what's ticked makes no sound anywhere (calls, messages, other notices), it
# ends by itself, quiet times, Do Not Disturb, who gets through, a kid can't silence a parent.
# (Walkie under the bell: walkie_test.py.) Older Walkie settings moving in: silence.rs unit tests.
import datetime, json, sys, threading, time, requests
from websocket import create_connection
B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
n = 0
def check(x, why=""):
    global n
    n += 1
    assert x, why
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None
s = ok(requests.post(B + "/api/setup", json={"username": "maya", "password": "master-pass1", "server_name": "Family"}))
M, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 9}))["code"]
join = lambda u: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": u, "password": "pass-word-123"}))["token"]
D, S = join("dad"), join("sam")
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
m_id, d_id, s_id = uid(M), uid(D), uid(S)
dm_of = lambda t, o: ok(requests.post(B + "/api/users/@me/channels", headers=H(t), json={"recipient_id": o}))["id"]
dm, sdm = dm_of(M, d_id), dm_of(S, d_id)
party = ok(requests.post(B + "/api/parties", headers=H(M), json={"name": "Family", "user_ids": [d_id, s_id]}))["id"]

class Dev:
    """an open app and a listening phone"""
    def __init__(self, t):
        self.ev, self.phone = [], []
        self.ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t)
        self.ready = json.loads(self.ws.recv())
        r = requests.get(B + "/api/notify/stream", headers=H(t), stream=True, timeout=200)
        threading.Thread(target=self.read, daemon=True).start()
        threading.Thread(target=self.listen, args=(r,), daemon=True).start()
        time.sleep(0.3)
    def read(self):
        while True:
            try: m = json.loads(self.ws.recv())
            except Exception: return
            self.ev.append((m.get("t"), m.get("d")))
    def listen(self, r):
        ev = None
        for line in r.iter_lines(decode_unicode=True):
            if line.startswith("event:"): ev = line[6:].strip()
            elif line.startswith("data:") and ev == "notify": self.phone.append(json.loads(line[5:]))
    def clear(self): self.ev.clear(); self.phone.clear()
dad, maya = Dev(D), Dev(M)
sil = lambda t=D, **kw: ok(requests.patch(B + "/api/silence", headers=H(t), json=kw))
ALL = {"calls": True, "walkie": "save", "messages": True, "other": True}
NONE = {"calls": False, "walkie": "no", "messages": False, "other": False}

def call(t, cid, dev, urgent=False, end=True):
    """(rang on the open app, what the phone got)"""
    dev.clear(); ok(requests.post(f"{B}/api/channels/{cid}/voice", headers=H(t)))
    r = ok(requests.post(f"{B}/api/channels/{cid}/ring", headers=H(t), json={"urgent": urgent})); check(r["ringing"] >= 1, "the caller isn't told"); time.sleep(0.3)
    rang = [d for e, d in dev.ev if e == "CALL_RING"]; ph = [p for p in dev.phone if p.get("kind") == "call"]
    if end: ok(requests.post(f"{B}/api/channels/{cid}/ring/end", headers=H(t), json={"reason": "cancelled"})); ok(requests.post(f"{B}/api/voice/leave", headers=H(t))); time.sleep(0.3)
    check(len(rang) == len(ph), (rang, ph)); return ph[0] if ph else None
def text(t, cid, dev, **kw):
    dev.clear(); ok(requests.post(f"{B}/api/channels/{cid}/messages", headers=H(t), json={"content": "hello", **kw})); time.sleep(0.3); return bool(dev.phone)
msgs = lambda cid: [m["content"] for m in ok(requests.get(f"{B}/api/channels/{cid}/messages", headers=H(M)))]

# nothing silenced: it all sounds
p0 = dad.ready["d"]["silence"]; check(p0["until"] == 0 and p0["others"] == "never" and p0["pick"]["calls"], p0)
p = call(M, dm, dad); check(p and p["urgent"] is False and p["through"] is False, p); check(text(M, dm, dad))
# silence all: no ring, no notice, still a missed call; the other devices hear of it at once
dad.clear(); sil(until=-1, what=ALL); time.sleep(0.3); check([d for e, d in dad.ev if e == "SILENCE"][0]["until"] == -1)
k = len(msgs(dm)); check(call(M, dm, dad) is None); check(dad.phone == [] or all(x.get("kind") == "call_end" for x in dad.phone), dad.phone); check(msgs(dm).count("📞 Missed call") == 2 and len(msgs(dm)) == k + 1); check(not text(M, dm, dad))
# not even an urgent one, from someone they haven't let through
check(call(M, dm, dad, True) is None)
# answering still works: they see the call and join
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(M))); ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(M), json={})); maya.clear()
ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(D))); time.sleep(0.3); check(any(e == "CALL_RING_END" and d["reason"] == "answered" for e, d in maya.ev), maya.ev); ok(requests.post(f"{B}/api/voice/leave", headers=H(M)))
# only what's ticked
sil(what={**NONE, "messages": True}); check(call(M, dm, dad)); check(not text(M, dm, dad))
sil(what={**NONE, "calls": True}); dad.clear(); check(call(M, dm, dad) is None); check(not [x for x in dad.phone if "Missed" in str(x)], "what the call leaves is quiet too"); check(text(M, dm, dad))
# who gets through: urgent or always, by DM; in a party by the person's own DM until the party is picked
sil(what=ALL, through={dm: "urgent"}); check(call(M, dm, dad) is None); p = call(M, dm, dad, True); check(p["urgent"] and p["through"], p)
check(call(S, sdm, dad, True) is None, "Sam wasn't picked"); check(call(M, party, dad, True)["through"]); check(call(S, party, dad, True) is None)
sil(through={dm: "urgent", party: "never"}); check(call(M, party, dad, True) is None)
sil(through={dm: "always"}); check(call(M, dm, dad)["through"])
sil(others="urgent", through={}); check(call(S, sdm, dad, True)["through"]); sil(others="never")
# not silenced here: anyone's call rings, and says whether it may get through a silenced phone
sil(until=0); p = call(M, dm, dad, True); check(p["urgent"] and p["through"] is False, p)
# it ends by itself
sil(until=int(time.time() * 1000) + 1500, what=ALL); check(not text(M, dm, dad)); time.sleep(1.5); check(text(M, dm, dad)); check(call(M, dm, dad))
# quiet times, in their own time zone; turned off once for the one that's running
now = datetime.datetime.now(datetime.timezone.utc); hm = lambda o: (now + datetime.timedelta(minutes=o)).strftime("%H:%M")
T = lambda a, b, **k: {"name": "Nights", "on": True, "days": [0, 1, 2, 3, 4, 5, 6], "start": hm(a), "end": hm(b), "what": {**ALL, **k}}
sil(times=[T(-60, 60, messages=False)], tz="UTC"); check(call(M, dm, dad) is None); check(text(M, dm, dad))
sil(skip=int(time.time() * 1000) + 60000); check(call(M, dm, dad)); sil(skip=0); check(call(M, dm, dad) is None)
sil(tz="Asia/Tokyo"); check(call(M, dm, dad)); sil(times=[T(60, 120)], tz="UTC"); check(call(M, dm, dad)); sil(times=[])
# Do Not Disturb silences everything, calls too, until it's changed
dad.ws.send(json.dumps({"op": "presence", "status": "dnd"})); time.sleep(0.3); check(call(M, dm, dad) is None and not text(M, dm, dad))
sil(through={dm: "urgent"}); check(call(M, dm, dad, True)); sil(through={})
dad.ws.send(json.dumps({"op": "presence", "status": "online"})); time.sleep(0.3); check(call(M, dm, dad))
# others in the party still ring
sam = Dev(S); sil(until=-1, what=ALL); dad.clear(); check(call(M, party, sam)); check(not [1 for e, _ in dad.ev if e == "CALL_RING"])
sil(until=0)
# a kid can't silence a parent; anyone else, yes
kid = ok(requests.post(B + "/api/kids", headers=H(M), json={"username": "riley", "password": "kid-pass-123", "display_name": "Riley"})); kid_id = kid.get("user", kid)["id"]
K = ok(requests.post(B + "/api/auth/login", json={"username": "riley", "password": "kid-pass-123"}))["token"]
ok(requests.post(f"{B}/api/kids/{kid_id}/contacts", headers=H(M), json={"user": "dad"})); ok(requests.post(f"{B}/api/kids/{kid_id}/guilds", headers=H(M), json={"guild_id": gid}))
kdm, ddm = dm_of(M, kid_id), dm_of(D, kid_id); riley = Dev(K); sil(K, until=-1, what=ALL)
p = call(M, kdm, riley); check(p and not p["through"], p); check(call(M, kdm, riley, True)["through"]); check(call(D, ddm, riley) is None)
# a restricted member has a bell too; nonsense is refused; it's nobody else's
for bad in ({"others": "x"}, {"through": {dm: "loud"}}, {"times": [{"start": "9pm"}]}, {"until": -5}, {"until": -1, "what": NONE}, {"what": {"walkie": "loud"}}):
    check(requests.patch(B + "/api/silence", headers=H(D), json=bad).status_code == 400, bad)
check(ok(requests.get(B + "/api/silence", headers=H(S)))["through"] == {}); check(requests.get(B + "/api/silence").status_code == 401)
ok(requests.put(f"{B}/api/admin/users/{s_id}/restrict", headers=H(M), json={"limits": {"text": "write"}})); check(sil(S, until=-1, what=ALL)["until"] == -1)
print(f"silence ok ({n} checks)")
