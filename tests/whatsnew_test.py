# What's new notes, the server's side: when each came here, who has seen it, who isn't told, and
# the card's own switch. usage: whatsnew_test.py http://127.0.0.1:8099 <data dir>
import json, sqlite3, sys, requests, websocket
B, DATA = sys.argv[1], sys.argv[2]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r):
    assert r.status_code < 300, (r.status_code, r.text[:300]); return r.json() if r.text else None
s = ok(requests.post(B + "/api/setup", json={"username": "owner", "password": "demo-pass-123", "server_name": "Family"}))
O, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(O), json={"max_uses": 9}))["code"]
D = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "dad", "password": "demo-pass-123"}))["token"]
def ready(t):
    ws = websocket.create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t, timeout=10)
    while True:
        m = json.loads(ws.recv())
        if m.get("t") == "READY": return ws, m["d"]["whats_new"]
ids = [n["id"] for n in json.load(open(__file__.rsplit("/", 1)[0] + "/../client/src/whatsnew.json"))]
new = lambda w: sorted(i for i, n in w["notes"].items() if n["since"] and not n["seen"])

# a new instance: the notes were there before anyone, so nobody is told that old things are new
ws, w = ready(O); ws.close()
assert sorted(w["notes"]) == sorted(ids) and new(w) == [] and w["cards"] is True, w
# an instance that was here before the update
db = sqlite3.connect(DATA + "/llamble.db", timeout=10)
db.execute("UPDATE users SET created_at = created_at - 86400000 WHERE username IN ('owner', 'dad')"); db.commit()
ws, w = ready(D); assert new(w) == sorted(ids), w
# seen on one device: the other one hears it at once
r = ok(requests.patch(B + "/api/whats-new", headers=H(D), json={"seen": ["walkie"]}))
assert "walkie" not in new(r)
while True:
    m = json.loads(ws.recv())
    if m.get("t") == "WHATS_NEW": break
assert m["d"] == r; ws.close()
ws, w = ready(D); ws.close(); assert "walkie" not in new(w) and len(new(w)) == len(ids) - 1
# just for them
ws, w = ready(O); ws.close(); assert new(w) == sorted(ids)
# someone who joins after the update
N = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "newbie", "password": "demo-pass-123"}))["token"]
ws, w = ready(N); ws.close(); assert new(w) == [], w
# the card can be turned off, and back on
assert ok(requests.patch(B + "/api/whats-new", headers=H(D), json={"cards": False}))["cards"] is False
ws, w = ready(D); ws.close(); assert w["cards"] is False
assert ok(requests.patch(B + "/api/whats-new", headers=H(D), json={"cards": True}))["cards"] is True
# a note this instance doesn't have; and signed out
assert requests.patch(B + "/api/whats-new", headers=H(D), json={"seen": ["nope"]}).status_code == 400
assert requests.patch(B + "/api/whats-new", json={"seen": ["walkie"]}).status_code == 401
print("what's new: nothing for a new instance or a new person, once per person across devices, own switch")
