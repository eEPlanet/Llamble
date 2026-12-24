# Calling someone rings them like a phone: answer, decline, the caller hanging up, and nobody
# answering (missed call). Their phone's listener gets the ring too, and is told when it stops.
import json, sys, threading, time, requests
from websocket import create_connection
B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None
s = ok(requests.post(B + "/api/setup", json={"username": "alex", "password": "master-pass1", "server_name": "Family"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 5}))["code"]
Bt = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "sam", "password": "pass-word-123"}))["token"]
a_id = ok(requests.get(B + "/api/users/@me", headers=H(A)))["id"]
b_id = ok(requests.get(B + "/api/users/@me", headers=H(Bt)))["id"]
dm = ok(requests.post(B + "/api/users/@me/channels", headers=H(A), json={"recipient_id": b_id}))["id"]

def gateway(tok):
    evs = []
    ws = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + tok)
    ws.recv()
    def rd():
        while True:
            try: m = json.loads(ws.recv())
            except Exception: return
            if m.get("t", "").startswith(("CALL_", "CHANNEL_")): evs.append((m["t"], m["d"]))
    threading.Thread(target=rd, daemon=True).start()
    return evs
ea, eb = gateway(A), gateway(Bt)
phone = []
def listen():
    with requests.get(B + "/api/notify/stream", headers=H(Bt), stream=True, timeout=120) as r:
        ev = None
        for line in r.iter_lines(decode_unicode=True):
            if line.startswith("event:"): ev = line[6:].strip()
            elif line.startswith("data:") and ev == "notify": phone.append(json.loads(line[5:]))
threading.Thread(target=listen, daemon=True).start()
time.sleep(0.5)

def wait(evs, t, cond=lambda d: True, secs=5):
    end = time.time() + secs
    while time.time() < end:
        for e in evs:
            if e[0] == t and cond(e[1]): evs.remove(e); return e[1]
        time.sleep(0.05)
    raise AssertionError(f"no {t} in {evs}")
def msgs():
    return [m["content"] for m in ok(requests.get(f"{B}/api/channels/{dm}/messages", headers=H(A)))]

# 0. an urgent call: marked so on screen and on the phone (which rings through Do Not Disturb)
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A)))
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A), json={"urgent": True}))
assert wait(eb, "CALL_RING")["urgent"] is True
time.sleep(0.3)
assert any(p.get("kind") == "call" and p.get("urgent") and p["title"] == "URGENT: alex" for p in phone), phone
ok(requests.post(f"{B}/api/channels/{dm}/ring/end", headers=H(Bt), json={"reason": "declined"}))
wait(eb, "CALL_RING_END")
ok(requests.post(f"{B}/api/voice/leave", headers=H(A)))
time.sleep(0.3); ea.clear(); eb.clear(); phone.clear()
print("urgent call: marked on screen and on the phone")

# 1. ring, then decline
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A)))
r = ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
assert r["ringing"] == 1, r
d = wait(eb, "CALL_RING"); assert d["from"] == a_id and d["channel_id"] == dm and d["urgent"] is False, d
time.sleep(0.3)
assert any(p.get("kind") == "call" and p["channel_id"] == dm and p["title"] == "alex" and not p["urgent"] for p in phone), phone
ok(requests.post(f"{B}/api/channels/{dm}/ring/end", headers=H(Bt), json={"reason": "declined"}))
assert wait(ea, "CALL_DECLINED")["by"] == b_id
assert wait(ea, "CALL_RING_END")["reason"] == "declined"
wait(eb, "CALL_RING_END")
time.sleep(0.3)
assert any(p.get("kind") == "call_end" for p in phone), phone
assert "📞 Missed call" not in msgs()
print("declined: caller told, ringing stopped on the phone, no missed-call note")

# 2. ring, then answer by joining
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
wait(eb, "CALL_RING")
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(Bt)))
assert wait(eb, "CALL_RING_END")["reason"] == "answered"
assert wait(ea, "CALL_RING_END")["reason"] == "answered"
# ringing someone already in the call rings nobody
assert ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))["ringing"] == 0
ok(requests.post(f"{B}/api/voice/leave", headers=H(Bt)))
print("answered: everyone's ringing stopped")

# 3. the caller hangs up first: missed call
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
wait(eb, "CALL_RING")
ok(requests.post(f"{B}/api/voice/leave", headers=H(A)))
assert wait(eb, "CALL_RING_END")["reason"] == "cancelled"
assert wait(ea, "CALL_RING_END")["reason"] == "cancelled"
time.sleep(0.3)
assert msgs().count("📞 Missed call") == 1, msgs()
print("caller hung up: ringing stopped, missed-call note in the chat")

# 4. nobody answers
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A)))
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
wait(eb, "CALL_RING")
assert wait(eb, "CALL_RING_END", secs=40)["reason"] == "missed"
assert wait(ea, "CALL_RING_END")["reason"] == "missed"
time.sleep(0.3)
assert msgs().count("📞 Missed call") == 2, msgs()
print("no answer in 30 s: missed call")

# 4b. tapping Answer after it ended (it went to voicemail): no, it's a missed call for them
r = ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(Bt)))
assert r == {"answered": False}, r
print("Answer tapped too late: told it was missed (no empty call)")

# 4c. tapping Answer counts at once, before their call connects: the ring is answered, not missed
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
wait(eb, "CALL_RING")
t0 = time.time()
assert ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(Bt))) == {"answered": True}
assert wait(ea, "CALL_RING_END")["reason"] == "answered"      # the caller's screen: connecting, not voicemail
assert wait(eb, "CALL_RING_END")["reason"] == "answered"      # their other devices stop ringing
time.sleep(0.3)
assert any(p.get("kind") == "call_end" for p in phone), phone  # and the phone's notification
# the same answer again (the phone's notification sent it, then the app): still yes
assert ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(Bt))) == {"answered": True}
# someone who wasn't rung can't "answer"
assert ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(A))) == {"answered": False}
# their call never connects: after 20 s the caller is told (and can leave a voicemail)
d = wait(ea, "CALL_NO_SHOW", secs=25); assert d == {"channel_id": dm, "by": b_id}, d
assert 19 < time.time() - t0 < 24
time.sleep(max(0, 31 - (time.time() - t0)))  # well past the 30 s ring: never called missed
assert not [e for e in ea + eb if e[0] == "CALL_RING_END"], (ea, eb)
# they never got in and nobody else did either: a missed call for them in the chat
assert msgs().count("📞 Missed call") == 3, msgs()
print("Answer counts on the tap: no voicemail while connecting; never connecting tells the caller after 20 s and leaves a missed call")

# 4d. tap Answer, then the call connects: nobody's told anything else
ok(requests.post(f"{B}/api/voice/leave", headers=H(A))); time.sleep(0.3)
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A)))
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
wait(eb, "CALL_RING")
assert ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(Bt))) == {"answered": True}
wait(ea, "CALL_RING_END")
time.sleep(1)
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(Bt)))
# a short call: they hang up before the 20 s are up. That isn't "never connected".
time.sleep(2)
ok(requests.post(f"{B}/api/voice/leave", headers=H(Bt))); ok(requests.post(f"{B}/api/voice/leave", headers=H(A)))
time.sleep(20)
assert not [e for e in ea if e[0] == "CALL_NO_SHOW"], ea
time.sleep(0.3); ea.clear(); eb.clear()
print("Answer, connected, hung up soon after: no 'never connected' note")

# 4d2. tap Answer, but the caller hangs up while their phone is still connecting (it took too
# long): their app is told the call ended, the app asking again isn't a yes, and it's a missed call
before = msgs().count("📞 Missed call")
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A)))
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
wait(eb, "CALL_RING")
assert ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(Bt))) == {"answered": True}
wait(ea, "CALL_RING_END"); wait(eb, "CALL_RING_END")
time.sleep(0.3); phone.clear()
t0 = time.time()
ok(requests.post(f"{B}/api/voice/leave", headers=H(A)))   # the caller gives up on "Answered, connecting…"
assert wait(eb, "CALL_RING_END")["reason"] == "cancelled"
time.sleep(0.3)
assert any(p.get("kind") == "call_end" for p in phone), phone
assert ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(Bt))) == {"answered": False}
assert msgs().count("📞 Missed call") == before + 1, msgs()
time.sleep(max(0, 21 - (time.time() - t0)))
assert not [e for e in ea if e[0] == "CALL_NO_SHOW"], ea       # already over: no second note
assert msgs().count("📞 Missed call") == before + 1, msgs()
time.sleep(0.3); ea.clear(); eb.clear(); phone.clear()
print("Answer tapped, caller hung up before it connected: told it ended, a missed call, never an empty call")

# 4e. a new call from the same person, missed: an answer to the last call doesn't count for it
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A)))
ok(requests.post(f"{B}/api/channels/{dm}/ring", headers=H(A)))
wait(eb, "CALL_RING")
assert wait(ea, "CALL_RING_END", secs=40)["reason"] == "missed"
assert ok(requests.post(f"{B}/api/channels/{dm}/ring/answer", headers=H(Bt))) == {"answered": False}
ok(requests.post(f"{B}/api/voice/leave", headers=H(A)))
time.sleep(0.3); ea.clear(); eb.clear(); phone.clear()
print("a new call missed: an answer to the last one doesn't count")

# 5. adding a friend to a call (3-way): rung as a guest, joins the call but not the chat
Ct = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "casey", "password": "pass-word-123"}))["token"]
c_id = ok(requests.get(B + "/api/users/@me", headers=H(Ct)))["id"]
ec = gateway(Ct)
time.sleep(0.3)
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A)))
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(Bt)))
r = requests.post(f"{B}/api/channels/{dm}/call/add", headers=H(A), json={"user_ids": [c_id]})
assert r.status_code == 400 and "friends" in r.text, r.text  # not friends yet
r = requests.post(f"{B}/api/channels/{dm}/voice", headers=H(Ct))
assert r.status_code >= 400, r.text  # can't just walk in
ok(requests.post(f"{B}/api/friends", headers=H(A), json={"user_id": c_id}))
ok(requests.put(f"{B}/api/friends/{a_id}", headers=H(Ct)))
# adding a friend makes a new party: everyone on the call + them, named after them, not kept yet
r = ok(requests.post(f"{B}/api/channels/{dm}/call/add", headers=H(A), json={"user_ids": [c_id]}))
pid = r["party_id"]
assert r["ringing"] == 1 and pid != dm, r
mv = wait(ea, "CALL_MOVED"); assert mv == {"from": dm, "to": pid}, mv
assert wait(eb, "CALL_MOVED")["to"] == pid
cc = wait(ec, "CHANNEL_CREATE"); assert cc["id"] == pid and cc["unsaved"] is True and {u["id"] for u in cc["recipients"]} == {a_id, b_id, c_id}, cc
assert "&" in cc["name"], cc["name"]  # e.g. "bo & cy"
d = wait(ec, "CALL_RING"); assert d["channel_id"] == pid and set(d["with"]) == {a_id, b_id}, d
for t in (A, Bt, Ct):
    ok(requests.post(f"{B}/api/channels/{pid}/voice", headers=H(t)))
assert wait(ec, "CALL_RING_END")["reason"] == "answered"
# writing in its chat keeps it
ok(requests.post(f"{B}/api/channels/{pid}/messages", headers=H(Ct), json={"content": "here's the link"}))
up = wait(ea, "CHANNEL_UPDATE", lambda d: d["id"] == pid and d["unsaved"] is False); assert up["id"] == pid and up["unsaved"] is False, up
# the DM itself never changed
assert {u["id"] for u in ok(requests.post(f"{B}/api/users/@me/channels", headers=H(A), json={"recipient_id": b_id}))["recipients"]} == {a_id, b_id}
for t in (A, Bt, Ct):
    ok(requests.post(f"{B}/api/voice/leave", headers=H(t)))
print("added a friend: a new party with everyone, the call moved there, writing in it keeps it")

# a call's party can be kept with a name, or left (deleted for you)
ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(A))); ok(requests.post(f"{B}/api/channels/{dm}/voice", headers=H(Bt)))
p2 = ok(requests.post(f"{B}/api/channels/{dm}/call/add", headers=H(A), json={"user_ids": [c_id]}))["party_id"]
k = ok(requests.post(f"{B}/api/parties/{p2}/keep", headers=H(Bt), json={"name": "Saturday crew"}))
assert k["name"] == "Saturday crew" and k["unsaved"] is False, k
for t in (A, Bt):
    ok(requests.post(f"{B}/api/voice/leave", headers=H(t)))
ok(requests.post(f"{B}/api/channels/{p2}/ring/end", headers=H(A), json={"reason": "cancelled"}))
print("a call's party kept with its own name")

# nobody can be reached (no app open, no phone listening): no fake ringing, a missed call note,
# and the caller is told straight away
Dt = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "dee", "password": "pass-word-123"}))["token"]
d_id = ok(requests.get(B + "/api/users/@me", headers=H(Dt)))["id"]
dm_d = ok(requests.post(B + "/api/users/@me/channels", headers=H(A), json={"recipient_id": d_id}))["id"]
ok(requests.post(f"{B}/api/channels/{dm_d}/voice", headers=H(A)))
r = ok(requests.post(f"{B}/api/channels/{dm_d}/ring", headers=H(A)))
assert r["ringing"] == 0 and r["unreachable"] == [d_id], r
assert not any(e[0] == "CALL_RING" for e in ea)
assert "📞 Missed call" in [m["content"] for m in ok(requests.get(f"{B}/api/channels/{dm_d}/messages", headers=H(A)))]
ok(requests.post(f"{B}/api/voice/leave", headers=H(A)))
print("nobody reachable: told at once, no ringing, a missed call left")

# a phone opened only to show a ringing call doesn't make its person look online until it's used
pres = []
wa = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + A)
wa.recv()
def rd_pres():
    while True:
        try: m = json.loads(wa.recv())
        except Exception: return
        if m.get("t") == "PRESENCE_UPDATE": pres.append(m["d"])
threading.Thread(target=rd_pres, daemon=True).start()
time.sleep(0.3)
wq = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + Dt + "&quiet=1")
ready = json.loads(wq.recv())
assert ready["t"] == "READY"
time.sleep(0.8)
assert not [p for p in pres if p["user_id"] == d_id], pres
# others don't see them as online in a fresh connection either
r2 = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + Bt)
rb = json.loads(r2.recv())["d"]
assert d_id not in [p["user_id"] for p in rb["presences"]], rb["presences"]
r2.close()
# they answer / start using it: now they're online
wq.send(json.dumps({"op": "awake"}))
end = time.time() + 3
while time.time() < end and not [p for p in pres if p["user_id"] == d_id]: time.sleep(0.05)
assert [p for p in pres if p["user_id"] == d_id and p["status"] == "online"], pres
print("ringing-only phone stays hidden; shows online once it's used")
print("ALL CALLS OK")
