# Restricted members: an account an admin limits. Every switch is tried from the account itself,
# over the API and the live connection (what the app hides doesn't count): chat, links, uploads,
# storage, voice, servers, DMs, parties, "Only here", games, apps, inviting, accounts made to get
# around it, then moving, pausing and ending. Args: base_url
import base64, json, sys, time
import requests
from websocket import create_connection, WebSocketTimeoutException

B = sys.argv[1]
H = lambda t: {"Authorization": "Bearer " + t}
n_checks = 0


def ok(r):
    global n_checks; n_checks += 1
    assert r.status_code < 300, (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.json() if r.text else None


def no(r, *codes):
    global n_checks; n_checks += 1
    assert r.status_code in (codes or (400, 403, 404)), (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.text


def call(m, t, path, **k):
    return requests.request(m, B + path, headers=H(t), **k)


get, post, put, patch, dele = (lambda m: lambda t, p, **k: call(m, t, p, **k))("GET"), (lambda t, p, j=None, **k: call("POST", t, p, json=j, **k)), (lambda t, p, j=None: call("PUT", t, p, json=j)), (lambda t, p, j=None: call("PATCH", t, p, json=j)), (lambda t, p: call("DELETE", t, p))


class WS:
    def __init__(s, t):
        s.w = create_connection(B.replace("http", "ws") + "/api/gateway?access_token=" + t, timeout=5)
        s.ready = json.loads(s.w.recv())["d"]

    def drain(s, wait=0.7):
        out = []; end = time.time() + wait
        while time.time() < end:
            s.w.settimeout(max(0.05, end - time.time()))
            try:
                m = s.w.recv()
            except WebSocketTimeoutException:
                break
            except Exception:
                out.append({"t": "CLOSED"}); break
            if not m:
                out.append({"t": "CLOSED"}); break
            out.append(json.loads(m))
        return out

    def op(s, **k): s.w.send(json.dumps(k))
    def close(s): s.w.close()


def png(n=0):
    import struct, zlib
    raw = b"".join(b"\0" + bytes([n % 256, 9, 9]) * 4 for _ in range(4))
    ch = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + ch(b"IHDR", struct.pack(">IIBBBBB", 4, 4, 8, 2, 0, 0, 0)) + ch(b"IDAT", zlib.compress(raw)) + ch(b"IEND", b"")


up = lambda t, name, data, mime: requests.post(B + "/api/files", headers=H(t), files={"file": (name, data, mime)})
say = lambda t, c, text, **k: post(t, f"/api/channels/{c}/messages", {"content": text, **k})

s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Family"}))
MOM, FAM = s["token"], s["guild_id"]
mom = ok(get(MOM, "/api/users/@me"))["id"]


def join(name, invite):
    r = requests.post(B + "/api/auth/register", json={"invite": invite, "username": name, "display_name": name.title(), "password": "pass-word-123"})
    j = ok(r); return j["token"], j["user"]["id"]


SAM, sam = join("sam", ok(post(MOM, f"/api/guilds/{FAM}/invites", {"max_uses": 5}))["code"])
ok(put(MOM, "/api/admin/settings", {"guild_create": "all"}))
GN = ok(post(MOM, "/api/guilds", {"name": "Game Night", "spaces": [{"kind": k, "name": n} for k, n in (("text", "general"), ("text", "plans"), ("voice", "Lounge"), ("forum", "Forum"), ("watch", "Movies"))]}))
gn = GN["guild"]["id"]; sp = {c["name"]: c["id"] for c in GN["channels"]}
WK = ok(post(MOM, "/api/guilds", {"name": "Work Projects"})); wk = WK["guild"]["id"]; wkc = {c["kind"]: c["id"] for c in WK["channels"]}
ok(patch(MOM, f"/api/guilds/{wk}", {"join_mode": "open"}))
ok(post(SAM, "/api/invites/" + ok(post(MOM, f"/api/guilds/{gn}/invites", {}))["code"]))
old = ok(say(MOM, sp["general"], "before anyone came, secret"))["id"]
oldpic = ok(up(MOM, "old.png", png(1), "image/png"))["id"]; ok(say(MOM, sp["general"], "old pic", attachments=[{"id": oldpic}]))
oldpost = ok(say(MOM, sp["Forum"], "old post", title="Old"))["id"]

# ---- only admins make or change limits
opts = ok(get(MOM, "/api/admin/restrict")); sets = {x["id"]: x["limits"] for x in opts["sets"]}
assert set(sets) == {"both", "chat", "voice", "look"} and {x["name"] for x in opts["servers"]} == {"Family", "Game Night", "Work Projects"}, opts
no(get(SAM, "/api/admin/restrict")); no(post(SAM, "/api/admin/restrict/invites", {"limits": sets["chat"]}))
no(put(SAM, f"/api/admin/users/{sam}/restrict", {"limits": sets["chat"]})); no(put(MOM, f"/api/admin/users/{mom}/restrict", {"limits": sets["chat"]}), 400)
L = lambda base, **k: {**sets[base], **k}
mk = lambda lim, **k: post(MOM, "/api/admin/restrict/invites", {"limits": lim, **k})
no(mk(sets["chat"]), 400)  # nowhere to go
no(mk(L("chat", text="loud", servers={gn: None})), 400); no(mk(L("chat", servers={"nope": None})), 400); no(mk(L("chat", servers={gn: [wkc["text"]]})), 400)
no(mk(L("chat", servers={gn: None}), until=1), 400); no(mk(L("chat", servers={gn: None}), people=99), 400)

# ================================================= Riley: Chat only, one server, DMs with Mom
code = ok(mk(L("chat", servers={gn: None}, dms="these", dm_people=[mom])))["code"]
assert ok(requests.get(B + "/api/invites/" + code))["restricted"] is True
no(post(SAM, "/api/invites/" + code), 400)  # it makes accounts; it isn't for people who have one
no(requests.post(B + "/api/auth/register", json={"invite": code, "username": "spam.com", "password": "pass-word-123"}), 400)
RI, ri = join("riley", code)
no(requests.post(B + "/api/auth/register", json={"invite": code, "username": "riley2", "password": "pass-word-123"}), 400)  # used up
w = WS(RI); r = w.ready
assert [g["guild"]["name"] for g in r["guilds"]] == ["Game Night"] and r["limits"]["text"] == "write" and r["limits"]["voice"] == "off", r["limits"]
assert {c["name"] for c in r["guilds"][0]["channels"]} == {"general", "plans", "Forum", "Movies"}, "no voice rooms"
assert len(r["dms"]) == 1 and WS(SAM).ready["limits"] is None
dm = r["dms"][0]["id"]
# chat works, both ways, live
m1 = ok(say(RI, sp["general"], "Works for me. See you at 8.30!"))["id"]; ok(say(RI, dm, "hi mom")); ok(say(MOM, dm, "hi riley"))
ok(put(RI, f"/api/messages/{m1}/reactions/👍")); w.drain(0.3)
ok(say(MOM, sp["general"], "live one")); assert any(e["t"] == "MESSAGE_CREATE" for e in w.drain())
# links, everywhere text can go
for t in ("https://example.com/x", "look at example.com", "www.example.org", "exam\u200bple.com/a"):
    assert "Links are turned off" in no(say(RI, sp["general"], t), 403)
no(patch(RI, f"/api/messages/{m1}", {"content": "now https://example.com"}), 403); ok(patch(RI, f"/api/messages/{m1}", {"content": "now fine"}))
no(patch(RI, "/api/users/@me", {"display_name": "evil.com"})); no(patch(RI, "/api/users/@me/profile", {"bio": "see https://e.com"})); no(patch(RI, f"/api/guilds/{gn}/members/@me", {"nickname": "www.evil.com"}))
no(say(RI, sp["Forum"], "body", title="go to evil.com")); no(say(RI, sp["Forum"], "body", title="ok", tags=["evil.com"])); no(post(RI, f"/api/guilds/{gn}/notes", {"content": "https://e.com"}))
mine = ok(say(RI, sp["Forum"], "body", title="Mine"))["id"]; no(patch(RI, f"/api/forum/{mine}", {"title": "evil.com"}))
linked = ok(say(MOM, sp["general"], "my https://example.com link"))["id"]; no(post(RI, f"/api/messages/{linked}/share", {"channel_id": sp["plans"]}), 403)
# uploads: every way in
for name, data, mime in (("a.png", png(), "image/png"), ("a.wav", b"RIFF" + b"\0" * 60, "audio/wav"), ("a.txt", b"hello", "text/plain")):
    assert "Uploading" in no(up(RI, name, data, mime), 403)
pic = ok(up(MOM, "p.png", png(2), "image/png"))["id"]
no(say(RI, sp["general"], "x", attachments=[{"id": pic}])); no(patch(RI, "/api/users/@me", {"avatar_file_id": pic})); no(post(RI, "/api/gifs", {"url": "https://example.com/a.gif"})); no(put(RI, "/api/users/@me/greeting", {"kind": "voice", "text": "hi"}))
picmsg = ok(say(MOM, sp["general"], "pic", attachments=[{"id": pic}]))["id"]; no(post(RI, f"/api/messages/{picmsg}/share", {"channel_id": sp["plans"]}), 403)
assert get(RI, f"/api/files/{pic}").status_code == 200
ok(post(MOM, "/api/gifs", {"file_id": pic})); ok(say(RI, sp["general"], "", attachments=[{"id": pic}]))  # a GIF from the library is fine
# messages from before they came
seen = json.dumps(ok(get(RI, f"/api/channels/{sp['general']}/messages"))); assert "secret" not in seen and "live one" in seen
assert "secret" not in json.dumps(ok(get(RI, f"/api/channels/{sp['general']}/messages?around={old}"))) and ok(get(RI, f"/api/channels/{sp['general']}/search?q=secret")) == []
no(get(RI, f"/api/files/{oldpic}")); no(post(RI, f"/api/messages/{old}/share", {"channel_id": sp["plans"]})); no(put(RI, f"/api/messages/{old}/reactions/👍"))
q = ok(say(RI, sp["general"], "re", reply_to=old)); assert "secret" not in json.dumps(q), q
assert [p["id"] for p in ok(get(RI, f"/api/channels/{sp['Forum']}/forum"))["posts"]] == [mine]; no(get(RI, f"/api/channels/{sp['Forum']}/forum/{oldpost}"))
w.drain(0.3); ok(patch(MOM, f"/api/messages/{old}", {"content": "edited secret"})); assert "secret" not in json.dumps(w.drain())
ok(post(MOM, f"/api/guilds/{gn}/highlights", {"message_id": old})); assert "secret" not in json.dumps(ok(get(RI, f"/api/guilds/{gn}/highlights"))) + json.dumps(ok(get(RI, "/api/home"))) + json.dumps(w.drain())
# other servers don't exist for them
for p in (f"/api/channels/{wkc['text']}/messages", f"/api/guilds/{wk}/notes", f"/api/guilds/{wk}/highlights", "/api/discover", f"/api/discover/{wk}", "/api/admin/users"):
    no(get(RI, p))
no(post(RI, f"/api/discover/{wk}/join")); no(post(RI, "/api/guilds", {"name": "Mine"}))
no(post(RI, "/api/invites/" + ok(post(MOM, f"/api/guilds/{wk}/invites", {}))["code"]), 403)
card = ok(post(MOM, f"/api/guilds/{wk}/invite-people", {"user_ids": [ri]})); assert wk not in json.dumps([g["guild"]["id"] for g in WS(RI).ready["guilds"]])
cid = card.get("card", {}).get("id") or card.get("id")
if cid: no(post(RI, f"/api/invite-cards/{cid}/join"))
# people: DMs with Mom only; nobody else, from either side
no(post(RI, "/api/users/@me/channels", {"recipient_id": sam})); no(post(SAM, "/api/users/@me/channels", {"recipient_id": ri})); ok(post(MOM, "/api/users/@me/channels", {"recipient_id": ri}))
no(post(RI, "/api/friends", {"username": "sam"})); no(post(SAM, "/api/friends", {"username": "riley"})); no(post(RI, "/api/parties", {"user_ids": [mom]})); no(post(SAM, "/api/parties", {"user_ids": [ri]}))
no(post(RI, f"/api/guilds/{gn}/notes", {"content": "psst", "to": [sam]})); ok(post(RI, f"/api/guilds/{gn}/notes", {"content": "hi all"}))
LEE, lee = join("lee", ok(post(MOM, f"/api/guilds/{wk}/invites", {"max_uses": 1}))["code"])
no(get(RI, f"/api/users/{lee}/profile"), 404); ok(get(RI, f"/api/users/{sam}/profile")); no(get(RI, f"/api/users/{lee}/greeting"), 404)
# no accounts to get around it
for p, j in (("/api/invites/llamble", {}), (f"/api/guilds/{gn}/invites", {}), (f"/api/guilds/{gn}/invite-people", {"user_ids": [lee]}), ("/api/kids", {"username": "alt", "password": "pass-word-123", "display_name": "Alt"}), ("/api/admin/restrict/invites", {"limits": sets["both"]}), ("/api/admin/invites", {})):
    no(post(RI, p, j))
adm = ok(post(MOM, "/api/admin/invites", {"grants_admin": True}))["code"]; no(post(RI, "/api/invites/" + adm)); no(put(RI, f"/api/admin/users/{ri}/restrict", {"limits": sets["both"]}))
no(dele(RI, f"/api/admin/users/{ri}/restrict")); no(post(MOM, f"/api/admin/users/{ri}/role", {"role": "admin"}), 400)
# a role can't give anything back
role = ok(post(MOM, f"/api/guilds/{gn}/roles", {"name": "Boss", "permissions": 1 << 30})); ok(put(MOM, f"/api/guilds/{gn}/members/{ri}/roles/{role['id']}"))
no(patch(RI, f"/api/guilds/{gn}", {"name": "Hacked"})); no(post(RI, f"/api/guilds/{gn}/channels", {"name": "x", "kind": "text"})); no(say(RI, sp["general"], "https://e.com")); no(dele(RI, f"/api/messages/{linked}"))
# voice, games, apps, AI, watch, recording
no(post(RI, f"/api/channels/{sp['Lounge']}/voice")); no(post(RI, f"/api/channels/{dm}/voice"), 403); no(post(RI, f"/api/channels/{dm}/ring"), 403)
no(post(RI, f"/api/channels/{sp['Movies']}/watch/queue", {"url": "https://youtu.be/x"}), 403); no(post(RI, "/api/bot/dm")); no(post(RI, f"/api/channels/{sp['general']}/imagine", {"prompt": "x"})); no(post(RI, "/api/apps/x/open", {}))
no(post(RI, f"/api/channels/{sp['general']}/shows", {})); no(post(RI, f"/api/channels/{sp['Lounge']}/soundboard", {"sound": "builtin:airhorn"}))
t = no(post(RI, "/api/games/call", {"package": "x", "msg": {"op": "host"}})); w.op(op="worker_register", gpu="x", available=True); assert any(e["t"] == "WORKER_REJECTED" for e in w.drain())

# ================================================= moving and editing, while they're online
acc = lambda u: next(x for x in ok(get(MOM, "/api/admin/users")) if x["id"] == u)["restricted"]
a = acc(ri); assert a["servers"][0]["name"] == "Game Night" and a["used_bytes"] == 0 and acc(sam) is None
lim = {**a["limits"], "servers": {wk: None}, "voice": "listen"}
no(put(MOM, f"/api/admin/users/{ri}/restrict", {"limits": {**lim, "parties": "these", "party_ids": ["nope"]}}), 400)
ok(put(MOM, f"/api/admin/users/{ri}/restrict", {"limits": lim})); ev = w.drain(); assert ev[-1]["t"] == "CLOSED", [e["t"] for e in ev]
w = WS(RI); assert [g["guild"]["name"] for g in w.ready["guilds"]] == ["Work Projects"]
no(get(RI, f"/api/channels/{sp['general']}/messages"), 404); ok(say(RI, wkc["text"], "new place")); assert "now fine" in json.dumps(ok(get(MOM, f"/api/channels/{sp['general']}/messages?limit=100"))), "old messages stay"
tok = lambda j: json.loads(base64.urlsafe_b64decode(j["token"].split(".")[1] + "==="))["video"]
v = tok(ok(post(RI, f"/api/channels/{wkc['voice']}/voice"))); assert v["canPublish"] is False and v["canSubscribe"], v
no(post(RI, f"/api/channels/{wkc['voice']}/soundboard", {"sound": "builtin:airhorn"}))
for lims, want in ((dict(voice="talk"), ["microphone"]), (dict(voice="talk", camera=True), ["microphone", "camera"]), (dict(voice="talk", screen=True), ["microphone", "screen_share", "screen_share_audio"])):
    ok(put(MOM, f"/api/admin/users/{ri}/restrict", {"limits": {**lim, **lims}})); j = ok(post(RI, f"/api/channels/{wkc['voice']}/voice")); assert tok(j)["canPublishSources"] == want, (lims, j)
    assert (j["can_camera"], j["can_screen"]) == (bool(lims.get("camera")), bool(lims.get("screen")))
ws = WS(SAM); LW = WS(LEE)
ok(put(MOM, f"/api/admin/users/{ri}/restrict", {"limits": {**lim, "voice": "off"}})); assert any(e["t"] == "VOICE_STATE_UPDATE" and e["d"].get("channel_id") is None for e in LW.drain()), "out of the call at once"

# ================================================= Voice only: no chat, not even in a voice room or a DM
VO, vo = join("vera", ok(mk(L("voice", servers={gn: None}, dms="servers", links=True, ai=True)))["code"]); w = WS(VO)
assert {c["name"] for c in w.ready["guilds"][0]["channels"]} == {"Lounge", "Movies"}, w.ready["guilds"][0]["channels"]
ok(post(VO, f"/api/channels/{sp['Lounge']}/voice")); MW = WS(MOM); MW.op(op="viewing", channel_id=sp["Lounge"]); w.op(op="viewing", channel_id=sp["Lounge"]); time.sleep(.3); w.drain(0.3)
lm = ok(say(MOM, sp["Lounge"], "room chat secret"))["id"]; d2 = ok(post(MOM, "/api/users/@me/channels", {"recipient_id": vo}))["id"]; ok(say(MOM, d2, "dm secret")); ok(post(MOM, f"/api/channels/{sp['Lounge']}/typing"))
ev = w.drain(); assert "secret" not in json.dumps(ev) and not any(e["t"].startswith(("MESSAGE", "TYPING")) for e in ev), ev
for c in (sp["Lounge"], d2):
    no(get(VO, f"/api/channels/{c}/messages")); no(get(VO, f"/api/channels/{c}/search?q=secret")); no(say(VO, c, "hi")); no(put(VO, f"/api/messages/{lm}/reactions/👍"))
no(post(VO, f"/api/guilds/{gn}/notes", {"content": "x"})); assert ok(get(VO, "/api/home"))["notes"] == []; ok(post(VO, f"/api/channels/{d2}/voice")); ok(post(VO, "/api/voice/leave"))
# Just look
LO, lo = join("lou", ok(mk(L("look", servers={gn: [sp["general"], sp["Lounge"]]})))["code"])
assert {c["name"] for c in WS(LO).ready["guilds"][0]["channels"]} == {"general", "Lounge"}, "only the picked spaces"
no(say(LO, sp["general"], "x")); ok(say(MOM, sp["general"], "for lou")); assert "for lou" in json.dumps(ok(get(LO, f"/api/channels/{sp['general']}/messages"))); no(get(LO, f"/api/channels/{sp['plans']}/messages")); no(put(LO, f"/api/messages/{lm}/reactions/👍"))
assert tok(ok(post(LO, f"/api/channels/{sp['Lounge']}/voice")))["canPublish"] is False
lw = WS(LO); ok(say(MOM, sp["plans"], "not for lou")); ok(post(MOM, f"/api/guilds/{gn}/channels", {"name": "brand-new", "kind": "text"})); ev = json.dumps(lw.drain()); assert "not for lou" not in ev and "brand-new" not in ev, ev

# ================================================= uploads on, with a storage limit
ST, st = join("stan", ok(mk(L("chat", servers={gn: None}, upload=True, storage_mb=1, open_files=False)))["code"])
f = ok(up(ST, "a.bin", b"x" * 700_000, "application/octet-stream"))["id"]; ok(say(ST, sp["general"], "file", attachments=[{"id": f}])); assert "storage" in no(up(ST, "b.bin", b"x" * 700_000, "application/octet-stream"), 403); ok(up(ST, "c.bin", b"x" * 200_000, "application/octet-stream"))
assert acc(st)["used_bytes"] == 900_000; ok(get(ST, f"/api/files/{f}").__class__ and get(ST, "/api/users/@me")); other = ok(up(MOM, "q.txt", b"hello there", "text/plain"))["id"]; ok(say(MOM, sp["general"], "q", attachments=[{"id": other}])); no(get(ST, f"/api/files/{other}"), 404)
# voice messages without uploads: the recording and nothing else
VM, vm = join("vic", ok(mk(L("chat", servers={gn: None}, voice_messages=True)))["code"])
rec = ok(up(VM, "v.wav", b"RIFF\x24\0\0\0WAVEfmt " + b"\0" * 60, "audio/wav"))["id"]; ok(say(VM, sp["general"], "", attachments=[{"id": rec}], voice={"duration_ms": 900})); no(say(VM, sp["general"], "", attachments=[{"id": rec}])); no(up(VM, "a.png", png(), "image/png"))

# ================================================= three people, a new server, a party, "Only here"
g = ok(mk(L("both", dms="servers", parties="any", friends=True, only_here=True, make_parties=True), people=3, server={"name": "Friday Games", "spaces": [{"kind": "text", "name": "chat"}, {"kind": "voice", "name": "Talk"}]}, party="Friday Crew"))
fg, party = g["made"]["server"]["id"], g["made"]["party"]["id"]
P = [join(n, g["code"]) for n in ("ann", "ben", "cat")]
no(requests.post(B + "/api/auth/register", json={"invite": g["code"], "username": "dan", "password": "pass-word-123"}), 400)
(A, an), (BE, be), (C, ca) = P
for t, _ in P:
    r = WS(t).ready; assert [x["guild"]["name"] for x in r["guilds"]] == ["Friday Games"] and [d["name"] for d in r["dms"]] == ["Friday Crew"], r["dms"]
    ok(say(t, party, "hello crew"))
fchat = next(c["id"] for c in WS(A).ready["guilds"][0]["channels"] if c["name"] == "chat"); ok(say(A, fchat, "hi")); assert ok(get(MOM, f"/api/channels/{party}/messages"))[0]["content"] == "hello crew"
apart = lambda: (no(post(A, "/api/users/@me/channels", {"recipient_id": be})), no(post(A, "/api/friends", {"username": "ben"})), no(post(A, "/api/parties", {"user_ids": [be]})), no(post(MOM, "/api/parties", {"user_ids": [an, be]})), no(post(A, f"/api/guilds/{fg}/notes", {"content": "psst", "to": [be]})))
apart(); ok(post(A, "/api/users/@me/channels", {"recipient_id": mom})); p1 = ok(post(MOM, "/api/parties", {"user_ids": [an]})); ok(say(A, p1["id"], "fine"))
# off for one person, then on again, then off for everyone; no other limit moves
grp = acc(an); assert grp["group_others"] == 2
ok(put(MOM, f"/api/admin/users/{an}/restrict", {"limits": {**grp["limits"], "only_here": False}})); ab = ok(post(A, "/api/users/@me/channels", {"recipient_id": be}))["id"]; ok(say(A, ab, "now we can")); no(post(BE, "/api/users/@me/channels", {"recipient_id": ca}))
ok(put(MOM, f"/api/admin/restrict/groups/{grp['group']}", {"only_here": True})); no(say(A, ab, "again?")); no(get(BE, f"/api/channels/{ab}/messages"), 404); no(post(A, f"/api/channels/{ab}/voice")); apart()
ok(put(MOM, f"/api/admin/restrict/groups/{grp['group']}", {"only_here": False})); ok(say(BE, ab, "back")); no(say(BE, ab, "https://e.com"), 403); no(up(BE, "a.png", png(), "image/png"))
# with DMs at None, "Only here" off gives nothing
none = lambda u: put(MOM, f"/api/admin/users/{u}/restrict", {"limits": {**acc(u)["limits"], "dms": "none", "parties": "none"}}); ok(none(be)); no(say(A, ab, "x")); no(say(BE, party, "x")); assert WS(BE).ready["dms"] == []
# only a party, no server
PO, po = join("pat", ok(mk(L("chat"), party="Just Us"))["code"]); r = WS(PO).ready; assert r["guilds"] == [] and [d["name"] for d in r["dms"]] == ["Just Us"]; ok(say(PO, r["dms"][0]["id"], "hey"))
ok(put(MOM, f"/api/admin/users/{po}/restrict", {"limits": {**acc(po)["limits"], "party_ids": [party], "parties": "these"}})); r = WS(PO).ready; assert [d["name"] for d in r["dms"]] == ["Friday Crew"]; assert ok(get(PO, f"/api/channels/{party}/messages")) == [], "what was said before stays hidden"

# ================================================= allowed to invite: newcomers get the same limits
IN, iv = join("ivy", ok(mk(L("chat", servers={gn: None}, invite=True, create_servers=True, find_servers=True)))["code"])
XX, xx = join("xena", ok(post(IN, "/api/invites/llamble", {}))["code"]); assert acc(xx) and acc(xx)["limits"]["voice"] == "off" and not acc(xx)["limits"]["invite"]; no(say(XX, sp["general"], "x"))
own = ok(post(IN, "/api/guilds", {"name": "Ivy's"}))["guild"]["id"]; ok(patch(IN, f"/api/guilds/{own}", {"name": "Ivy's place"})); no(post(IN, f"/api/guilds/{own}/news", {"title": "x", "body": "https://e.com"}), 403); no(patch(IN, f"/api/guilds/{own}", {"description": "evil.com"}), 403); no(post(IN, f"/api/guilds/{own}/channels", {"name": "x", "kind": "text", "topic": "www.evil.com"}), 403)
ok(post(IN, f"/api/discover/{wk}/join")); assert wk in acc(iv)["limits"]["servers"]
no(put(MOM, f"/api/admin/users/{iv}/restrict", {"limits": {**acc(iv)["limits"], "servers": {gn: None}}}), 400)  # owns a server

# ================================================= pause, end date, full member, restrict an existing one
w = WS(RI); ok(post(MOM, f"/api/admin/users/{ri}/pause", {"paused": True})); assert w.drain()[-1]["t"] == "CLOSED"
assert "paused" in no(get(RI, "/api/users/@me"), 401); assert "paused" in no(requests.post(B + "/api/auth/login", json={"username": "riley", "password": "pass-word-123"}), 403)
try: WS(RI); assert False, "a paused account connected"
except AssertionError: raise
except Exception: pass
ok(post(MOM, f"/api/admin/users/{ri}/pause", {"paused": False})); ok(get(RI, "/api/users/@me")); no(post(MOM, f"/api/admin/users/{sam}/pause", {"paused": True}), 400)
ok(put(MOM, f"/api/admin/users/{ri}/restrict", {"limits": acc(ri)["limits"], "until": int(time.time() * 1000) + 1500})); ok(get(RI, "/api/users/@me")); time.sleep(1.7); assert "ended" in no(get(RI, "/api/users/@me"), 401) and acc(ri)["ended"]
ok(dele(MOM, f"/api/admin/users/{ri}/restrict")); ok(say(RI, wkc["text"], "https://example.com")); ok(up(RI, "a.png", png(), "image/png")); assert acc(ri) is None
ok(put(MOM, f"/api/admin/users/{sam}/restrict", {"limits": L("look", servers={gn: None})})); r = WS(SAM).ready; assert [x["guild"]["name"] for x in r["guilds"]] == ["Game Night"]; no(say(SAM, sp["general"], "x")); assert "secret" in json.dumps(ok(get(SAM, f"/api/channels/{sp['general']}/messages?limit=100"))), "they were here for these"
sv = ok(post(MOM, "/api/admin/restrict/sets", {"name": "Cousins", "limits": L("chat", links=True, servers={gn: None})})); assert sv["limits"]["servers"] == {} and "Cousins" in [x["name"] for x in ok(get(MOM, "/api/admin/restrict"))["sets"]]; ok(dele(MOM, f"/api/admin/restrict/sets/{sv['id']}"))
print("restricted ok:", n_checks, "checks")
