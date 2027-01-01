# Talk: quick dial (seeded from the DMs you had, pins in your order), the Inbox, and what the
# Walkie screen is told. And what happens to voicemail when Calls are switched off.
import io, math, struct, sys, time, wave, requests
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
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(M), json={"max_uses": 20}))["code"]
def join(u): return ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": u, "password": "pass-word-123"}))["token"]
D, S, X = join("dad"), join("sam"), join("stranger")
uid = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
m_id, d_id, s_id, x_id = uid(M), uid(D), uid(S), uid(X)
def dm_of(t, other): return ok(requests.post(B + "/api/users/@me/channels", headers=H(t), json={"recipient_id": other}))["id"]
def send(t, cid, text): return ok(requests.post(f"{B}/api/channels/{cid}/messages", headers=H(t), json={"content": text}))["id"]
dm = dm_of(M, d_id)
send(M, dm, "hello")
party = ok(requests.post(B + "/api/parties", headers=H(M), json={"name": "Family", "user_ids": [d_id]}))["id"]

def dial(t): return {x["id"]: x for x in ok(requests.get(B + "/api/talk", headers=H(t)))["dial"]}
def put(t, who, **kw): return requests.put(f"{B}/api/talk/dial/{who}", headers=H(t), json=kw)

# the first time: the people you already had a DM with
d = dial(M); check(list(d) == [d_id] and d[d_id]["on"] and d[d_id]["pinned"] is None, d)
# a DM started later doesn't add itself
send(M, dm_of(M, x_id), "hi"); check(x_id not in dial(M))
ok(put(M, s_id, on=True)); check(dial(M)[s_id]["on"])
# pins: in the order pinned, then in the order asked; off the list is off the pins
ok(put(M, s_id, pinned=True)); ok(put(M, party, pinned=True)); ok(put(M, d_id, pinned=True))
pins = lambda: [i for i, x in sorted(dial(M).items(), key=lambda p: p[1]["pinned"] or 0) if x["pinned"] is not None]
check(pins() == [s_id, party, d_id], pins())
ok(put(M, s_id, pinned=True)); check(pins() == [s_id, party, d_id], "pinning again doesn't move it")
ok(requests.put(B + "/api/talk/pins", headers=H(M), json={"ids": [d_id, s_id, party]})); check(pins() == [d_id, s_id, party])
ok(put(M, s_id, on=False)); check(not dial(M)[s_id]["on"] and dial(M)[s_id]["pinned"] is None)
ok(put(M, party, pinned=False)); check(pins() == [d_id])
# how much you use them
for _ in range(3): ok(requests.post(f"{B}/api/talk/dial/{d_id}/used", headers=H(M)))
check(dial(M)[d_id]["uses"] == 3)
# yours alone; not yourself, not nobody, not a party you aren't in
check(dial(D).keys() == {m_id})
check(put(M, m_id, on=True).status_code == 404); check(put(M, "nobody", on=True).status_code == 404)
check(put(S, party, pinned=True).status_code == 404)

# ---------------------------------------------------------------- inbox
buf = io.BytesIO()
with wave.open(buf, "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000)
    w.writeframes(b"".join(struct.pack("<h", int(8000 * math.sin(i / 16000 * 2 * math.pi * 440))) for i in range(16000)))
def voice(t, cid, **v):
    f = ok(requests.post(B + "/api/files", headers=H(t), files={"file": ("v.wav", buf.getvalue(), "audio/wav")}))
    return ok(requests.post(f"{B}/api/channels/{cid}/messages", headers=H(t), json={"content": "", "attachments": [{"id": f["id"]}], "voice": {"duration_ms": 2000, **v}}))["id"]
def inbox(t): return {x["channel_id"]: x for x in ok(requests.get(B + "/api/talk/inbox", headers=H(t)))["inbox"]}

i = inbox(D); check(set(i) == {dm} and i[dm]["last"]["type"] == "text" and i[dm]["last"]["text"] == "hello", i)
w1 = voice(M, dm, walkie=True); w2 = voice(M, dm, walkie=True); vm = voice(M, dm, voicemail=True); vn = voice(M, dm)
send(M, dm, "and text")
i = inbox(D)[dm]
check(i["new_walkie"] == 2 and i["new_voicemail"] == 1, i)
check(i["last"]["text"] == "and text" and i["walkie"]["id"] == w2 and i["voicemail"]["id"] == vm and i["voice"]["id"] == vn, i)
check(inbox(M)[dm]["new_walkie"] == 0 and inbox(M)[dm]["new_voicemail"] == 0, "my own don't wait for me")
check(dm not in inbox(S))

# ---------------------------------------------------------------- the Walkie screen
def screen(t, cid, open_=False): return requests.get(f"{B}/api/talk/walkie/{cid}?open={'true' if open_ else 'false'}", headers=H(t))
r = ok(screen(D, dm)); check([m["id"] for m in r["history"]] == [w1, w2] and r["here"] == [] and r["me"] == d_id, r)
ok(screen(M, dm, True)); check(ok(screen(D, dm))["here"] == [m_id])
check(ok(screen(M, dm))["here"] == [], "looking without the screen open doesn't count")
check(screen(S, dm).status_code == 404)
ok(requests.post(f"{B}/api/walkie/{w1}/state", headers=H(D), json={"state": "heard"}))
check(w1 in ok(screen(D, dm))["heard"] and inbox(D)[dm]["new_walkie"] == 1)

# ---------------------------------------------------------------- switching things off
def features(**kw): return ok(requests.put(B + "/api/admin/features", headers=H(M), json=kw))
r = ok(requests.get(B + "/api/admin/features", headers=H(M)))["recordings"]
check(r["walkie"] == 2 and r["voicemail"] == 1 and r["voicemail_days"] == 30, r)
features(walkie=False)
i = inbox(D)[dm]; check("walkie" not in i and i["new_walkie"] == 0, i); check(screen(D, dm).status_code == 404)
features(walkie=True); check(inbox(D)[dm]["walkie"]["id"] == w2, "back again")
def messages(): return [m["id"] for m in ok(requests.get(f"{B}/api/channels/{dm}/messages", headers=H(D)))]
features(calls=False); i = inbox(D)[dm]; check("voicemail" not in i and i["new_voicemail"] == 0, i)
time.sleep(1.5); check(vm in messages(), "not deleted at once")
features(calls=True); time.sleep(5); check(vm in messages(), "switched back on: kept")
features(calls=False)
for _ in range(60):
    if vm not in messages(): break
    time.sleep(0.25)
check(vm not in messages(), "deleted once Calls were off that long")
check(vn in messages(), "ordinary voice messages stay")
print(f"{n} checks passed")
