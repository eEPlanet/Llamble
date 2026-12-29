# Help -> Contact support (server/src/support.rs) against the REAL Llamble Store, with this Llamble
# NOT linked to it: the store gets the words and versions and no names; only that person reads the
# conversation back; an answer lands in their notifications once; kid accounts are turned away;
# nothing of what was written is kept in this Llamble's database.
# Args: base_url store_binary data_dir   (LLAMBLE_STORE_URL=http://127.0.0.1:8188 LLAMBLE_SUPPORT_POLL_S=1)
import json, os, sqlite3, subprocess, sys, tempfile, time
import requests

B, STORE_BIN, DATA = sys.argv[1], sys.argv[2], sys.argv[3]
S = "http://127.0.0.1:8188"
H = lambda t: {"Authorization": "Bearer " + t}


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:400])
    return r.json() if r.text else None


def until(f, what, secs=10):
    for _ in range(secs * 10):
        v = f()
        if v:
            return v
        time.sleep(0.1)
    raise AssertionError(what)


data = tempfile.mkdtemp()
env = dict(os.environ, STORE_DATA=data, STORE_BIND="127.0.0.1:8188", STORE_PUBLIC_URL=S, RUST_LOG="warn", NO_COLOR="1")
start = lambda: subprocess.Popen([STORE_BIN], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def up():
    try:
        return requests.get(S + "/api/health", timeout=1).text == "ok"
    except Exception:
        return False


store = start()
try:
    until(up, "the store starts", 20)
    s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom Smith", "server_name": "Family"}))
    MOM, gid = s["token"], s["guild_id"]
    inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 5}))["code"]
    DAD = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "dad", "display_name": "Dad Smith", "password": "pass-word-123"}))["token"]
    kid = ok(requests.post(B + "/api/kids", headers=H(MOM), json={"username": "tim", "display_name": "Tim", "password": "pass-word-123"}))
    KID = ok(requests.post(B + "/api/auth/login", json={"username": "tim", "password": "pass-word-123"}))["token"]

    assert requests.get(B + "/api/support").status_code == 401
    c = ok(requests.get(B + "/api/support", headers=H(DAD)))
    assert c["items"] == [] and len(c["topics"]) == 6 and c["linked"] is False and c["help_url"] == S + "/help", c
    ask = {"topic": "llamble", "subject": "Voice is quiet", "text": "Nobody hears my PURPLE microphone", "client": {"app": "0.2.110", "platform": "windows", "device": "secret laptop"}, "nonce": "a1"}
    assert requests.get(B + "/api/support", headers=H(KID)).status_code == 403 and requests.post(B + "/api/support", headers=H(KID), json=ask).status_code == 403
    r = requests.post(B + "/api/support", headers=H(DAD), json={**ask, "topic": "nope"})
    assert r.status_code == 400 and "Pick" in r.text, r.text
    t = ok(requests.post(B + "/api/support", headers=H(DAD), json=ask))
    assert ok(requests.post(B + "/api/support", headers=H(DAD), json=ask))["number"] == t["number"], "sent twice, one conversation"
    n = t["number"]
    db = sqlite3.connect(os.path.join(data, "store.db"), timeout=10)
    db.row_factory = sqlite3.Row
    row = dict(db.execute("SELECT * FROM tickets WHERE id = ?", (n,)).fetchone())
    assert row["source"] == "llamble" and row["user_id"] is None and json.loads(row["versions"])["platform"] == "windows", row
    assert not any(x in json.dumps(row).lower() for x in ("dad", "smith", "laptop", "family")), ("names nobody", row)
    print("sent: the store has the words and versions, and no names; kid accounts are turned away")

    assert requests.get(f"{B}/api/support/{n}", headers=H(MOM)).status_code == 404 and requests.post(f"{B}/api/support/{n}", headers=H(MOM), json={"text": "x"}).status_code == 404, "not even the admin, through the app"
    assert ok(requests.get(B + "/api/support", headers=H(MOM)))["items"] == []
    assert [x["number"] for x in ok(requests.get(B + "/api/support", headers=H(DAD)))["items"]] == [n]

    def answer(text):
        at = int(time.time()) + answer.n
        answer.n += 1
        db.execute("INSERT INTO ticket_messages (ticket, who, staff_name, ai, text, created) VALUES (?, 'staff', 'Hana', 'Helper', ?, ?)", (n, text, at))
        db.execute("UPDATE tickets SET status = 'answered', updated = ?, answered_at = ? WHERE id = ?", (at, at, n))
        db.commit()
    answer.n = 1
    notes = lambda tok: [x for x in ok(requests.get(B + "/api/notifications", headers=H(tok))) if x["kind"] == "support_answer"]
    answer("Pick your microphone under Voice.")
    until(lambda: notes(DAD), "a notification")
    time.sleep(2.5)
    got = notes(DAD)
    assert len(got) == 1 and got[0]["data"] == {"number": n} and not got[0]["read_at"] and notes(MOM) == [], got
    v = ok(requests.get(f"{B}/api/support/{n}", headers=H(DAD)))
    assert v["messages"][-1]["from"] == "support" and v["messages"][-1]["ai"] is True and "Hana" not in json.dumps(v), v
    assert notes(DAD)[0]["read_at"], "reading it clears the notification"
    v = ok(requests.post(f"{B}/api/support/{n}", headers=H(DAD), json={"text": "Works", "nonce": "a2"}))
    assert v["status"] == "open" and v["messages"][-1]["text"] == "Works", v
    answer("Good to hear.")
    until(lambda: [x for x in notes(DAD) if not x["read_at"]], "told again about the next answer")
    assert ok(requests.post(f"{B}/api/support/{n}/close", headers=H(DAD)))["status"] == "closed"
    print("answers: a notification once each, read when opened; nobody else here can open it")

    # the words aren't in this Llamble's database
    mine = sqlite3.connect(os.path.join(DATA, "llamble.db"), timeout=10)
    assert "PURPLE" not in "\n".join(mine.iterdump()) and mine.execute("SELECT COUNT(*) FROM support_tickets").fetchone()[0] == 1
    # the store is down: say so, and never look signed out
    store.terminate(); store.wait()
    r = requests.post(B + "/api/support", headers=H(DAD), json={**ask, "nonce": "a3"})
    assert r.status_code == 502 and "help desk" in r.text, (r.status_code, r.text)
    c = ok(requests.get(B + "/api/support", headers=H(DAD)))
    assert c["items"] == [] and "help desk" in c["error"] and c["topics"], c
    print("nothing written is kept here; with the store down it says so")
    print("SUPPORT OK")
finally:
    if store.poll() is None:
        store.terminate(); store.wait()
