# Kicked, banned or deleted: out of voice for real. Taking someone out of a server (kick,
# ban, leaving it) or deleting their account takes them out of its voice rooms on the voice
# server too (RemoveParticipant), tells their own app, and if they come back into the room
# with the token they still hold, the voice watcher puts them out again.
# Needs the external voice server settings (LIVEKIT_URL, key and secret) and
# LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087 (run_all.sh sets them).
import json, sys, threading, time, requests
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from websocket import create_connection

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

# ---- the voice server's room service, recording what it's asked
CALLS = []
ROOMS = {}  # room -> [identity]
lock = threading.Lock()
class LK(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        op = self.path.rsplit("/", 1)[1]
        with lock:
            CALLS.append((op, body))
            out = {}
            if op == "ListParticipants":
                out = {"participants": [{"identity": u} for u in ROOMS.get(body["room"], [])]}
            elif op == "RemoveParticipant":
                ROOMS[body["room"]] = [u for u in ROOMS.get(body["room"], []) if u != body["identity"]]
        b = json.dumps(out).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.end_headers(); self.wfile.write(b)
threading.Thread(target=ThreadingHTTPServer(("127.0.0.1", 8087), LK).serve_forever, daemon=True).start()

def removed(room, who):
    with lock:
        return sum(1 for (o, b) in CALLS if o == "RemoveParticipant" and b["room"] == room and b["identity"] == who)
def until(pred, what, timeout=8):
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
        self.ready = json.loads(self.ws.recv())["d"]
        threading.Thread(target=self.loop, daemon=True).start()
    def loop(self):
        while True:
            try:
                m = json.loads(self.ws.recv())
            except Exception:
                return
            if m.get("t") == "VOICE_STATE_UPDATE": self.ev.append(m["d"])
    def got(self, pred, what):
        return until(lambda: any(pred(d) for d in list(self.ev)), what)

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Town"}))
A, gid = s["token"], s["guild_id"]
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 9}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123"}))["token"]
K, N, D = reg("kim"), reg("ned"), reg("dot")
me = lambda t: ok(requests.get(B + "/api/users/@me", headers=H(t)))["id"]
AID, KID, NID, DID = me(A), me(K), me(N), me(D)
ea, ek, en = Ear(A), Ear(K), Ear(N)
room = next(c["id"] for g in ea.ready["guilds"] for c in g["channels"] if c["kind"] == "voice")
join = lambda t: requests.post(f"{B}/api/channels/{room}/voice", headers=H(t))
for t in (A, K, N, D):
    ok(join(t))
ROOMS[room] = [AID, KID, NID, DID]

# ---- kim is kicked: out of the room on the voice server, out of the list, told herself
ok(requests.delete(f"{B}/api/guilds/{gid}/members/{KID}", headers=H(A)))
until(lambda: removed(room, KID), "kim removed from the voice server's room")
ea.got(lambda d: d["user_id"] == KID and d["channel_id"] is None, "everyone sees kim leave")
ek.got(lambda d: d["user_id"] == KID and d["channel_id"] is None, "kim's own app hears she's out")
assert join(K).status_code in (403, 404), "no new token for someone who isn't in the server"
assert KID not in ROOMS[room] and AID in ROOMS[room] and NID in ROOMS[room]

# ---- she comes back into the room with the token she still holds: put out again
ROOMS[room].append(KID)
until(lambda: removed(room, KID) >= 2, "kim put out again by the voice watcher", timeout=40)

# ---- ned is banned: the same
ok(requests.put(f"{B}/api/guilds/{gid}/bans/{NID}", headers=H(A), json={"reason": "spam"}))
until(lambda: removed(room, NID), "ned removed from the voice server's room")
ea.got(lambda d: d["user_id"] == NID and d["channel_id"] is None, "everyone sees ned leave")
en.got(lambda d: d["user_id"] == NID and d["channel_id"] is None, "ned's own app hears he's out")

# ---- someone kicked and invited back can join again (the bar is for old tokens only)
inv2 = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 1}))["code"]
ok(requests.post(f"{B}/api/invites/{inv2}", headers=H(K)))
ok(join(K))
ROOMS[room] = [u for u in ROOMS[room] if u != KID] + [KID]
n = removed(room, KID)
time.sleep(20)
assert removed(room, KID) == n, "back the proper way: left alone"

# ---- dot's account is deleted by the admin: out of voice too
ok(requests.delete(f"{B}/api/admin/users/{DID}", headers=H(A)))
until(lambda: removed(room, DID), "dot removed from the voice server's room")
ea.got(lambda d: d["user_id"] == DID and d["channel_id"] is None, "everyone sees dot leave")
assert AID in ROOMS[room], "the others stay"
print("voice kick ok")
