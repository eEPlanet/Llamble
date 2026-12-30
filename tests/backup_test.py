#!/usr/bin/env python3
"""Backups, restoring and moving a whole instance, with real servers started here.

  LLAMBLE_BIN=... LLAMBLE_RESTIC=... LLAMBLE_RCLONE=... python3 backup_test.py [part ...]

Parts (default: all): local, places, setup, move, duty. Each uses its own ports and folders, so they
can run side by side. rclone plays the SFTP server and the cloud storage.
"""
import atexit, hashlib, json, os, signal, sqlite3, subprocess, sys, tempfile, time, urllib.parse
import requests

BIN = os.environ["LLAMBLE_BIN"]
RCLONE = os.environ.get("LLAMBLE_RCLONE", "rclone")
PW = "correct horse 1"
checks = 0
running = []


def ok(what, good, extra=""):
    global checks
    checks += 1
    print(("ok   " if good else "FAIL ") + what, extra if not good else "", flush=True)
    if not good:
        stop_all()
        sys.exit(1)


class Srv:
    def __init__(self, port, data=None, **env):
        self.port, self.url = port, f"http://127.0.0.1:{port}"
        self.data = data or tempfile.mkdtemp(prefix="llamble-bk-")
        self.log = open(self.data.rstrip("/") + ".log", "a")
        self.env = {**os.environ, "LLAMBLE_BIND": f"127.0.0.1:{port}", "LLAMBLE_DATA": self.data, "LLAMBLE_VOICE": "0", "LLAMBLE_BACKUP_TICK_MS": "500",
                    "LLAMBLE_HTTPS_PORT": str(port + 1000), "LLAMBLE_NO_CHECKIN": "1", "LLAMBLE_UNFURL": "0", **env}
        self.tok = None
        self.start()

    def start(self):
        self.p = subprocess.Popen([BIN], env=self.env, stdout=self.log, stderr=self.log)
        running.append(self.p)
        self.up()

    def up(self, t=60):
        end = time.time() + t
        while time.time() < end:
            try:
                if requests.get(self.url + "/api/info", timeout=2).ok:
                    return
            except requests.RequestException:
                pass
            time.sleep(0.2)
        ok("server came up", False, self.log.name)

    def stop(self):
        self.p.send_signal(signal.SIGTERM)
        self.p.wait(40)

    def call(self, m, path, body=None, tok=None, **kw):
        h = kw.pop("headers", {})
        t = tok or self.tok
        if t:
            h["authorization"] = "Bearer " + t
        return requests.request(m, self.url + path, json=body, headers=h, timeout=kw.pop("timeout", 90), **kw)

    def j(self, m, path, body=None, **kw):
        r = self.call(m, path, body, **kw)
        ok(f"{m} {path.split('?')[0][:60]}", r.ok, f"{r.status_code} {r.text[:300]}")
        return r.json()

    def info(self):
        return requests.get(self.url + "/api/info", timeout=5).json()

    def setup(self):
        r = self.j("POST", "/api/setup", {"username": "bran", "password": PW, "server_name": "Home"})
        self.tok, self.gid, self.uid = r["token"], r["guild_id"], r["user"]["id"]
        self.cid = self.scalar("SELECT id FROM channels WHERE guild_id = ? AND kind = 'text' LIMIT 1", self.gid)

    def scalar(self, q, *a):
        c = sqlite3.connect(f"{self.data}/llamble.db", timeout=20)
        r = c.execute(q, a).fetchone()
        c.close()
        return r and r[0]

    def say(self, t, files=None):
        b = {"content": t}
        if files:
            b["attachments"] = [{"id": f} for f in files]
        r = self.call("POST", f"/api/channels/{self.cid}/messages", b)
        ok("said " + t, r.ok, r.text[:300])

    def upload(self, name, data):
        r = self.call("POST", "/api/files", files={"file": (name, data)})
        ok("uploaded " + name, r.ok, r.text[:300])
        j = r.json()
        return (j[0] if isinstance(j, list) else j.get("files", [j])[0])["id"]

    def said(self):
        r = self.call("GET", f"/api/channels/{self.cid}/messages?limit=100")
        ok("read messages", r.ok, r.text[:200])
        v = r.json()
        return {m["content"] for m in (v if isinstance(v, list) else v["messages"])}

    def file(self, fid):
        return self.call("GET", f"/api/files/{fid}").content

    def page(self):
        return self.j("GET", "/api/admin/backups")

    def idle(self, t=60):
        end = time.time() + t
        while time.time() < end:
            v = self.call("GET", "/api/admin/backups")
            if v.ok and not v.json()["now"]:
                return v.json()
            time.sleep(0.2)
        ok("finished in time", False, self.log.name)

    def save_password(self):
        pw = self.j("POST", "/api/admin/backups/password", {})["password"]
        self.j("POST", "/api/admin/backups/password", {"saved": True})
        return pw

    def backup(self):
        self.j("POST", "/api/admin/backups/run")
        return self.idle()

    def restarted(self, was, t=60):
        """wait until a new start has answered (the process keeps its number)"""
        end = time.time() + t
        while time.time() < end:
            if open(self.log.name).read().count("starting again") > was:
                self.up()
                return
            time.sleep(0.1)
        ok("it started again", False, self.log.name)

    def starts(self):
        return open(self.log.name).read().count("starting again")


def stop_all():
    for p in running:
        if p.poll() is None:
            p.kill()


# also when a check breaks off, so no server is left on its port
atexit.register(stop_all)


def fill(s):
    """things a backup must bring back"""
    s.blob = os.urandom(3_000_000)
    s.fid = s.upload("photo.bin", s.blob)
    s.say("first", [s.fid])
    # an app with a database of its own, still open and with changes not yet in its main file
    os.makedirs(f"{s.data}/app-data/t.app", exist_ok=True)
    s.app = sqlite3.connect(f"{s.data}/app-data/t.app/save.db", check_same_thread=False)
    s.app.execute("PRAGMA journal_mode = WAL")
    s.app.execute("CREATE TABLE IF NOT EXISTS score (n INTEGER)")
    s.app.execute("INSERT INTO score VALUES (42)")
    s.app.commit()
    os.makedirs(f"{s.data}/models", exist_ok=True)
    open(f"{s.data}/models/big.gguf", "wb").write(b"m" * 1000)
    s.key = open(f"{s.data}/secret.key", "rb").read()
    s.identity = s.scalar("SELECT value FROM settings WHERE key = 'instance.identity'")


def same(s, o):
    ok("same key", open(f"{s.data}/secret.key", "rb").read() == o.key)
    ok("same identity", s.scalar("SELECT value FROM settings WHERE key = 'instance.identity'") == o.identity)
    ok("the app's save came along", sqlite3.connect(f"{s.data}/app-data/t.app/save.db").execute("SELECT n FROM score").fetchone() == (42,))


def part_local():
    s = Srv(18110)
    s.setup()
    fill(s)
    v = s.page()
    ok("off to begin with", v["on"] is False and not v["backups"] and v["can"]["master"])
    ok("no backup before the password is saved", s.call("POST", "/api/admin/backups/run").status_code == 409)
    ok("can't turn on before the password is saved", s.call("PUT", "/api/admin/backups", {"on": True}).status_code == 409)
    pw = s.save_password()
    ok("six words", len(pw.split("-")) == 6)
    ok("after that it takes the account password", s.call("POST", "/api/admin/backups/password", {}).status_code == 403)
    ok("and shows it again", s.j("POST", "/api/admin/backups/password", {"password": PW})["password"] == pw)

    # someone else, even an admin, gets nothing
    inv = s.j("POST", f"/api/guilds/{s.gid}/invites", {})["code"]
    kim = s.j("POST", "/api/auth/register", {"username": "kim", "password": PW, "invite": inv, "invite_code": inv, "code": inv})["token"]
    c = sqlite3.connect(f"{s.data}/llamble.db", timeout=20)
    c.execute("UPDATE users SET is_admin = 1, instance_role = 'admin' WHERE username = 'kim'")
    c.commit()
    for m, p in [("GET", ""), ("POST", "/run"), ("POST", "/password"), ("POST", "/download"), ("POST", "/restore"), ("POST", "/move"), ("GET", "/move"), ("DELETE", "/move"), ("PUT", ""), ("POST", "/places"), ("DELETE", "/places/here"), ("PUT", "/restore-file")]:
        r = s.call(m, "/api/admin/backups" + p, {"password": PW, "id": ""} if m != "GET" else None, tok=kim)
        ok(f"an admin can't {m} {p or '/'}", r.status_code == 403, r.text)
    ok("nobody signed out can look", requests.get(s.url + "/api/admin/backups").status_code == 401)

    v = s.backup()
    ok("one backup", len(v["backups"]) == 1 and v["places"][0]["ok_at"] > 0 and not v["places"][0]["error"], v)
    ok("nothing left lying around", not os.path.exists(f"{s.data}/backup-snapshot"))
    raw = subprocess.run(["grep", "-rlE", "SQLite format|bran", f"{s.data}/backups"], capture_output=True, text=True).stdout
    ok("the store is locked", raw == "", raw)
    first = v["backups"][0]["id"]

    # the schedule
    v = s.j("PUT", "/api/admin/backups", {"on": True, "every": "week", "weekday": 3, "at": 600, "tz": "America/New_York"})
    ok("schedule saved", (v["on"], v["every"], v["weekday"], v["at"]) == (True, "week", 3, 600))
    ok("nonsense refused", s.call("PUT", "/api/admin/backups", {"at": 5000}).status_code == 400 and s.call("PUT", "/api/admin/backups", {"tz": "Mars/Base"}).status_code == 400)
    time.sleep(1.5)
    ok("turning it on doesn't start one", len(s.idle()["backups"]) == 1)
    s.say("second")
    c = sqlite3.connect(f"{s.data}/llamble.db", timeout=20)
    st = json.loads(c.execute("SELECT value FROM settings WHERE key = 'backup.state'").fetchone()[0])
    st["slot"] = 0
    c.execute("UPDATE settings SET value = ? WHERE key = 'backup.state'", (json.dumps(st),))
    c.commit()
    end = time.time() + 40
    while time.time() < end and len(s.page()["backups"]) < 2:
        time.sleep(0.5)
    v = s.idle()
    ok("the schedule made one by itself", len(v["backups"]) == 2, v)

    # the file people download
    s.fresh = s.j("POST", "/api/admin/backups/download", {"id": first})
    ok("a made-up link doesn't work", requests.get(s.url + "/api/backups/file/nope").status_code == 410)
    r = requests.get(s.url + s.fresh["url"])
    ok("downloaded", r.ok and r.content[:21] == b"age-encryption.org/v1" and "attachment" in r.headers["content-disposition"], r.text[:100] if not r.ok else "")
    s.dl = r.content
    ok("nothing readable in it", b"SQLite format" not in s.dl and b"bran" not in s.dl)
    t2 = s.j("POST", "/api/auth/login", {"username": "bran", "password": PW})["token"]
    link = s.call("POST", "/api/admin/backups/download", {"id": first}, tok=t2).json()["url"]
    s.call("POST", "/api/auth/logout", {}, tok=t2)
    ok("the link stops when you sign out", requests.get(s.url + link).status_code == 410)

    # going back
    s.say("third")
    extra = s.upload("later.bin", b"later" * 1000)
    c = sqlite3.connect(f"{s.data}/llamble.db", timeout=20)
    c.execute("UPDATE settings SET value = json_set(value, '$.lan_ip', '192.168.1.77') WHERE key = 'server'")
    c.commit()
    ok("restoring takes the account password", s.call("POST", "/api/admin/backups/restore", {"id": first, "password": "no"}).status_code == 403)
    was = s.starts()
    s.j("POST", "/api/admin/backups/restore", {"id": first, "password": PW})
    s.restarted(was)
    v = s.idle()
    ok("the page says what happened", v["note"].startswith("restored:"), v["note"])
    ok("still signed in, back to the first message", s.said() == {"first"}, s.said())
    ok("the file is back", s.file(s.fid) == s.blob)
    same(s, s)
    ok("models stayed", os.path.exists(f"{s.data}/models/big.gguf"))
    ok("the later file went", not any(extra in f for _, _, fs in os.walk(f"{s.data}/files") for f in fs))
    time.sleep(1)
    ok("old data tidied", not any(os.path.exists(f"{s.data}/{n}") for n in ("restore-old", "restore-incoming", "restore.json")))
    ok("a way back was made first", [b["before"] for b in v["backups"]].count(True) == 1 and len(v["backups"]) == 3, v["backups"])
    undo = next(b["id"] for b in v["backups"] if b["before"])
    was = s.starts()
    s.j("POST", "/api/admin/backups/restore", {"id": undo, "password": PW})
    s.restarted(was)
    s.idle()
    ok("and forward again", s.said() == {"first", "second", "third"}, s.said())

    # from the downloaded file, on a running instance
    q = lambda x: urllib.parse.quote(x)
    r = requests.put(s.url + "/api/admin/backups/restore-file", data=s.dl, headers={"authorization": "Bearer " + s.tok, "x-account-password": q(PW), "x-backup-password": "wrong"})
    ok("the wrong backup password is refused", r.status_code == 400 and "password" in r.text, r.text)
    r = requests.put(s.url + "/api/admin/backups/restore-file", data=s.dl[:-1000], headers={"authorization": "Bearer " + s.tok, "x-account-password": q(PW), "x-backup-password": pw})
    ok("a cut-off file is refused", r.status_code == 400, r.text)
    ok("and nothing changed", s.said() == {"first", "second", "third"})
    was = s.starts()
    r = requests.put(s.url + "/api/admin/backups/restore-file", data=s.dl, headers={"authorization": "Bearer " + s.tok, "x-account-password": q(PW), "x-backup-password": q(pw.upper().replace("-", " "))})
    ok("the file is taken", r.ok, r.text)
    s.restarted(was)
    s.idle()
    ok("restored from the file", s.said() == {"first"})
    s.stop()


def serve(*args):
    p = subprocess.Popen([RCLONE, "serve", *args], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env={**os.environ, "RCLONE_CONFIG": ""})
    running.append(p)
    time.sleep(1)
    return p


def part_places():
    d = tempfile.mkdtemp(prefix="llamble-pl-")
    os.makedirs(d + "/cloud/bucket")
    os.makedirs(d + "/server")
    os.makedirs(d + "/usb")
    sftp_args = ("sftp", d + "/server", "--addr", "127.0.0.1:18222", "--user", "u", "--pass", "p w")
    sftp = serve(*sftp_args)
    s3_args = ("s3", d + "/cloud", "--addr", "127.0.0.1:18223", "--auth-key", "AKID,SECRET")
    s3 = serve(*s3_args)
    s = Srv(18120)
    s.setup()
    fill(s)
    pw = s.save_password()
    A = "/api/admin/backups/places"
    server = {"kind": "sftp", "name": "Rented server", "host": "127.0.0.1", "port": 18222, "user": "u", "secret": "p w", "path": "keep/llamble"}
    r = s.call("POST", A, {**server, "secret": "wrong"})
    ok("a wrong password is explained", r.status_code == 400 and "refused" in r.text, r.text)
    r = s.call("POST", A, {**server, "port": 18299})
    ok("so is a server that's off", r.status_code == 400 and "reached" in r.text, r.text)
    ok("bad input refused", all(s.call("POST", A, x).status_code == 400 for x in [{"kind": "ftp"}, {"kind": "smb", "host": "PC"}, {"kind": "local", "path": "relative"}, {**server, "host": "a\nb"}, {"kind": "s3", "bucket": "a/b", "user": "x"}]))
    sid = s.j("POST", A, server)["id"]
    cloud = {"kind": "s3", "name": "Cloud", "endpoint": "http://127.0.0.1:18223", "bucket": "bucket", "user": "AKID", "secret": "SECRET", "region": "us-east-1"}
    r = s.call("POST", A, {**cloud, "secret": "nope"})
    ok("a wrong key is refused", r.status_code == 400, r.text)
    cid = s.j("POST", A, cloud)["id"]
    s.j("POST", A, {"kind": "local", "name": "USB drive", "path": d + "/usb"})
    v = s.page()
    ok("nothing secret on the page", "SECRET" not in json.dumps(v) and "secret" not in json.dumps(v) and pw not in json.dumps(v))
    v = s.backup()
    ok("saved in all four", len(v["backups"]) == 1 and len(v["backups"][0]["places"]) == 4 and all(not p["error"] for p in v["places"]), v["places"])

    # edit without typing the password again, but never send it to another address
    s.j("POST", A, {**server, "id": sid, "name": "The server", "secret": ""})
    r = s.call("POST", A, {**server, "id": sid, "host": "localhost", "secret": ""})
    ok("another address needs the password again", r.status_code == 400 and "again" in r.text, r.text)

    # off for a while: says so, keeps the rest, catches up
    sftp.kill()
    v = s.backup()
    p = next(p for p in v["places"] if p["id"] == sid)
    ok("one place off, the others fine", p["away"] and p["error"] and sum(not p["error"] for p in v["places"]) == 3, v["places"])
    ok("no alarm for that yet", not s.scalar("SELECT COUNT(*) FROM notifications WHERE kind = 'backup_failed'"))
    sftp = serve(*sftp_args)
    time.sleep(0.5)
    v = s.backup()
    p = next(p for p in v["places"] if p["id"] == sid)
    ok("it catches up once it's back", not p["error"] and p["ok_at"] > 0, p)

    # cloud storage that lost something is an alarm
    for r, _, fs in os.walk(d + "/cloud/bucket/llamble/data"):
        for f in fs:
            os.remove(f"{r}/{f}")
    # (it remembers what it listed, so it starts afresh)
    s3.kill()
    s3 = serve(*s3_args)
    v = s.backup()
    p = next(p for p in v["places"] if p["id"] == cid)
    ok("damage is noticed", p["error"] and not p["away"], p)
    ok("and told once", s.scalar("SELECT COUNT(*) FROM notifications WHERE kind = 'backup_failed'") == 1)
    # a disk that flips bits, on this machine
    big = max((os.path.join(r, f) for r, _, fs in os.walk(f"{s.data}/backups/data") for f in fs), key=os.path.getsize)
    os.chmod(big, 0o600)
    with open(big, "r+b") as f:
        f.seek(os.path.getsize(big) // 2)
        f.write(b"\0" * 64)
    v = s.backup()
    v2 = {p["id"]: p["error"] for p in v["places"]}
    ok("the next backup repaired the cloud", not v2[cid], v2)
    # (this machine reads a seventh of its backups each day, so it may not have come by this one yet)
    if v2["here"]:
        v = s.backup()
        ok("and this machine's", not v["places"][0]["error"], v["places"][0])
    ok("the alarm is gone", not s.scalar("SELECT COUNT(*) FROM notifications WHERE kind = 'backup_failed'"))
    s.j("DELETE", f"{A}/{cid}")
    s.j("PUT", f"{A}/here", {"on": False})
    v = s.backup()
    ok("a place can be turned off", set(v["backups"][0]["places"]) >= {"USB drive"} and "This machine" not in v["backups"][0]["places"], v["backups"][0])

    # a new install, from the server
    n = Srv(18121)
    h = {"x-setup-claim": n.j("POST", "/api/setup/claim")["claim"]}
    ok("a second browser has to wait", requests.post(n.url + "/api/setup/claim").status_code == 409)
    ok("and can't join in", requests.post(n.url + "/api/setup/restore/look", json={"place": server, "password": pw}).status_code == 403)
    src = server
    r = n.call("POST", "/api/setup/restore/look", {"place": src, "password": "a-b-c"}, headers=dict(h))
    ok("the wrong backup password is explained", r.status_code == 400 and "password" in r.text, r.text)
    v = n.j("POST", "/api/setup/restore/look", {"place": src, "password": pw}, headers=dict(h))
    ok("backups found", len(v["backups"]) >= 2, v)
    s.stop()
    was = n.starts()
    n.j("POST", "/api/setup/restore/place", {"place": src, "password": pw, "snap": v["backups"][0]["snap"]}, headers=dict(h))
    ok("setup is held while it works", requests.post(n.url + "/api/setup", json={"username": "x1", "password": PW}).status_code == 409)
    n.restarted(was)
    ok("set up now", n.info()["setup_required"] is False)
    ok("setup is over", requests.post(n.url + "/api/setup/claim").status_code == 409)
    ok("devices sign in again", n.call("GET", "/api/users/@me", tok=s.tok).status_code == 401)
    n.tok = n.j("POST", "/api/auth/login", {"username": "bran", "password": PW})["token"]
    n.cid = s.cid
    ok("messages and files are there", n.said() == {"first"} and n.file(s.fid) == s.blob)
    same(n, s)
    ok("it knows its places", len(n.page()["places"]) == 3)
    n.stop()


def part_setup():
    s = Srv(18130)
    s.setup()
    fill(s)
    pw = s.save_password()
    s.backup()
    s.j("PUT", "/api/admin/backups", {"daily": 7})
    blob = requests.get(s.url + s.j("POST", "/api/admin/backups/download", {})["url"]).content
    s.stop()
    n = Srv(18131, LLAMBLE_SETUP_MINUTES="1")
    h = {"x-setup-claim": n.j("POST", "/api/setup/claim")["claim"], "x-backup-password": "wrong"}
    r = requests.put(n.url + "/api/setup/restore/file", data=blob, headers=h)
    ok("wrong password", r.status_code == 400 and "password" in r.text, r.text)
    r = requests.put(n.url + "/api/setup/restore/file", data=b"hello" * 1000, headers=h)
    ok("not a backup", r.status_code == 400 and "isn't a Llamble backup" in r.text, r.text)
    h["x-backup-password"] = pw
    was = n.starts()
    r = requests.put(n.url + "/api/setup/restore/file", data=blob, headers=h)
    ok("the file is taken", r.ok, r.text)
    t = requests.get(n.url + "/api/setup/restore", headers=h).json()
    ok("the last page knows what came", t["finished"] and t["info"]["accounts"] == 1 and t["info"]["servers"] == 1, t)
    n.restarted(was)
    n.tok = n.j("POST", "/api/auth/login", {"username": "bran", "password": PW})["token"]
    n.cid = s.cid
    ok("it's all there", n.said() == {"first"} and n.file(s.fid) == s.blob)
    same(n, s)
    n.stop()

    # a backup from a newer Llamble isn't forced into an older one
    o = Srv(18132, LLAMBLE_VERSION="0.2.200")
    o.setup()
    pw = o.save_password()
    o.backup()
    blob = requests.get(o.url + o.j("POST", "/api/admin/backups/download", {})["url"]).content
    o.stop()
    n = Srv(18133, LLAMBLE_VERSION="0.2.100")
    h = {"x-setup-claim": n.j("POST", "/api/setup/claim")["claim"], "x-backup-password": pw}
    r = requests.put(n.url + "/api/setup/restore/file", data=blob, headers=h)
    ok("newer to older is refused", r.status_code == 400 and "Update this one first" in r.text, r.text)
    ok("setup still works after that", n.j("POST", "/api/setup/claim", headers=dict(h))["claim"] == h["x-setup-claim"])
    n.stop()


def part_move():
    s = Srv(18140, LLAMBLE_MOVE_QUIET_MS="6000")
    s.setup()
    fill(s)
    M = "/api/admin/backups/move"
    ok("nothing to move yet", requests.get(s.url + "/api/move/hello").status_code == 410)
    ok("a code takes the account password", s.call("POST", M, {"password": "x"}).status_code == 403)
    code = s.j("POST", M, {"password": PW})["code"]
    ok("the code", len(code) == 19)
    ok("no proof, no data", requests.post(s.url + "/api/move/info").status_code == 403)

    n = Srv(18141)
    h = {"x-setup-claim": n.j("POST", "/api/setup/claim")["claim"]}

    def go(c, addr="127.0.0.1:18140"):
        n.j("POST", "/api/setup/restore/move", {"address": addr, "code": c, "here": n.url}, headers=dict(h))

    def end(t=60):
        stop = time.time() + t
        while time.time() < stop:
            v = requests.get(n.url + "/api/setup/restore", headers=h, timeout=5).json()
            if not v["working"]:
                return v
            time.sleep(0.05)
        ok("ended in time", False, n.log.name)

    go("AAAA-BBBB-CCCC-DDDD")
    ok("a wrong code", "isn't right" in end()["error"])
    go(code, "127.0.0.1:18199")
    ok("nobody there", "Couldn't reach" in end()["error"])
    for _ in range(9):
        go("AAAA-BBBB-CCCC-DDDD")
        end()
    ok("too many wrong codes end it", s.j("GET", M)["on"] is False)

    # the new one vanishes at the worst moment: the old one opens again by itself
    code = s.j("POST", M, {"password": PW})["code"]
    import hmac as H
    def op(name, body):
        nonce = requests.get(s.url + "/api/move/hello").json()["nonce"]
        mac = H.new(code.replace("-", "").encode(), f"llamble-move/1\n{name}\n{nonce}\n".encode() + body, hashlib.sha256).hexdigest()
        return requests.post(s.url + "/api/move/" + name, data=body, headers={"x-llamble-move": f"{nonce}.{mac}"})
    r = op("info", b"")
    ok("info is locked", r.ok and r.content[:21] == b"age-encryption.org/v1")
    ok("closing early is refused", op("commit", b"").status_code in (400, 403, 409, 500))
    s.j("DELETE", M)
    ok("cancelled", op("info", b"").status_code == 410 if requests.get(s.url + "/api/move/hello").ok else True)

    # the real thing, with people still writing
    code = s.j("POST", M, {"password": PW})["code"]
    s.say("just before")
    was_s, was_n = s.starts(), n.starts()
    go(code.lower().replace("-", " "))
    v = end()
    ok("moved", v["finished"] and not v["error"], v)
    ok("the last page", v["info"]["accounts"] == 1 and v["info"]["after"]["ports"] == [], v)
    n.restarted(was_n)
    s.restarted(was_s)
    i = s.info()
    ok("the old one says where it went", i["moved"]["to"] == [n.url] and not i["setup_required"], i)
    ok("and does nothing else", s.call("GET", "/api/users/@me").status_code == 410)
    n.tok, n.cid = s.tok, s.cid
    ok("everyone's still signed in, nothing missing", n.said() == {"first", "just before"} and n.file(s.fid) == s.blob, n.said())
    same(n, s)
    ok("models aren't copied", not os.path.exists(f"{n.data}/models/big.gguf"))
    ok("wrong password doesn't open the old one", requests.post(s.url + "/api/moved/reopen", json={"password": "nope"}).status_code == 403)
    was = s.starts()
    ok("the master can", requests.post(s.url + "/api/moved/reopen", json={"password": PW}).ok)
    s.restarted(was)
    ok("the old one works again", s.said() == {"first", "just before"})

    # the new one dies while the old one is paused
    code = s.j("POST", M, {"password": PW})["code"]
    n.stop()
    n = Srv(18142)
    h = {"x-setup-claim": n.j("POST", "/api/setup/claim")["claim"]}
    was = s.starts()
    go(code)
    while not s.info().get("moving"):
        time.sleep(0.02)
    n.p.kill()
    r = s.call("POST", f"/api/channels/{s.cid}/messages", {"content": "lost?"})
    ok("closed while it's paused", r.status_code == 503, f"{r.status_code} {r.text[:100]}")
    s.restarted(was)
    s.say("we're back")
    ok("the old one carried on", s.said() == {"first", "just before", "we're back"} and not s.info().get("moved"))
    s.stop()


def part_duty():
    s = Srv(18250)
    s.setup()
    code = s.j("POST", f"/api/guilds/{s.gid}/invites", {"max_uses": 5})["code"]
    who = {}
    for n in ("sam", "pat"):
        r = s.j("POST", "/api/auth/register", {"invite": code, "username": n, "display_name": n.title(), "password": "pass-word-123"})
        who[n] = (r["token"], r["user"]["id"])
    sam, sid = who["sam"]
    pat, pid = who["pat"]
    B = "/api/admin/backups"
    ok("a member sees nothing of backups", s.call("GET", B, tok=sam).status_code == 403)
    give = {"kind": "backups", "who": sid, "every": "week", "on_day": 0, "time": "21:00", "tz": "UTC", "late_days": 2, "opens": {"see": False, "download": False, "restore": True}}
    s.j("POST", f"/api/admin/users/{pid}/role", {"role": "admin"})
    ok("an admin who isn't the Master Admin can't give it", s.call("POST", "/api/admin/duties", give, tok=pat).status_code == 403)
    d = s.j("POST", "/api/admin/duties", give)
    ok("the duty's switches are only the ones there are", d["opens"] == {"see": True, "download": True, "run": True, "change": False}, d["opens"])
    p = s.j("GET", B, tok=sam)
    ok("now sam sees the page", p["can"] == {"run": True, "download": True, "change": False, "master": False}, p["can"])
    ok("an admin without the duty doesn't", s.call("GET", B, tok=pat).status_code == 403)
    ok("no backup before the password is saved", s.call("POST", B + "/run", tok=sam).status_code == 409)
    s.j("POST", B + "/password", {})
    s.j("POST", B + "/password", {"saved": True})

    s.j("POST", B + "/run", tok=sam)
    for _ in range(120):
        p = s.j("GET", B, tok=sam)
        if p["backups"] and not p["now"]:
            break
        time.sleep(0.5)
    ok("sam backed it up", len(p["backups"]) == 1 and "edit" not in p["places"][0], p)
    bid = p["backups"][0]["id"]
    for m, path, body in (("POST", "/password", {}), ("POST", "/password", {"saved": True}), ("POST", "/restore", {"id": bid, "password": "pass-word-123"}), ("PUT", "", {"daily": 1}),
                          ("PUT", "", {"on": True}), ("PUT", "", {"clear_note": True}), ("POST", "/places", {"kind": "local", "path": "/tmp"}), ("PUT", "/places/here", {"on": False}),
                          ("DELETE", "/places/here", None), ("POST", "/move", {}), ("PUT", "/restore-file", None)):
        r = s.call(m, B + path, body, tok=sam)
        ok(f"sam can't {m} {path or 'the schedule'} {body or ''}", r.status_code in (403, 404, 405), f"{r.status_code} {r.text[:200]}")

    s.j("POST", f"/api/duties/{d['id']}/remind")
    n = [x for x in s.j("GET", "/api/notifications", tok=sam) if x["kind"] == "duty_due"]
    ok("the reminder says how new the backup is", len(n) == 1 and n[0]["data"]["duty"] == "backups" and n[0]["data"]["newest_at"] == p["backups"][0]["at"] and n[0]["data"]["newest_bytes"] > 0, n)

    t = s.j("POST", B + "/download", {}, tok=sam)
    f = s.call("GET", t["url"], tok="x")
    ok("the copy sam gets is locked", f.ok and f.content.startswith(b"age-encryption.org"), f.content[:60])
    for _ in range(40):
        me = s.j("GET", "/api/duties/mine", tok=sam)["duties"][0]
        if me["status"] == "done":
            break
        time.sleep(0.25)
    ok("downloading it ticks the duty off", me["status"] == "done" and me["last_done_at"], me)
    ok("and the reminder is gone", not [x for x in s.j("GET", "/api/notifications", tok=sam) if x["kind"] == "duty_due"])
    lines = s.j("GET", f"/api/admin/staff-log?kind=backups&who={sid}")["lines"]
    ok("the Master Admin sees what sam did", [x["text"] for x in lines] == ["Downloaded a backup", "Backed up now"] and lines[0]["duty"], lines)

    s.j("PATCH", f"/api/duties/{d['id']}", {**give, "opens": {"run": False, "change": True}})
    ok("sam can't back up now any more", s.call("POST", B + "/run", tok=sam).status_code == 403)
    s.j("PUT", B, {"daily": 14}, tok=sam)
    ok("but can't turn backups on by themselves", s.call("PUT", B, {"on": True}, tok=sam).status_code == 403)
    ok("or use a folder on the machine", s.call("POST", B + "/places", {"kind": "local", "path": tempfile.gettempdir()}, tok=sam).status_code == 403)

    late = s.j("POST", B + "/download", {}, tok=sam)
    s.j("DELETE", f"/api/duties/{d['id']}")
    ok("without the duty the page is closed", s.call("GET", B, tok=sam).status_code == 403)
    ok("and so is a link from before", s.call("GET", late["url"]).status_code == 403)


for p in [] if sys.argv[1:] == ["none"] else sys.argv[1:] or ["local", "places", "setup", "move", "duty"]:
    globals()["part_" + p]()
if __name__ == "__main__":
    stop_all()
    print(f"backup: all {checks} checks passed")
