# Shared by staff_log_test.py and duties_test.py: small helpers and a server with a ladder of staff.
import json
import requests
from websocket import create_connection

n_checks = 0


class Api:
    def __init__(s, base): s.B = base

    def call(s, m, t, path, j=None):
        return requests.request(m, s.B + path, headers={"Authorization": "Bearer " + t}, json=j)

    get = lambda s, t, p: s.call("GET", t, p)
    post = lambda s, t, p, j=None: s.call("POST", t, p, j if j is not None else {})
    put = lambda s, t, p, j=None: s.call("PUT", t, p, j)
    patch = lambda s, t, p, j=None: s.call("PATCH", t, p, j)
    dele = lambda s, t, p: s.call("DELETE", t, p)


def ok(r):
    global n_checks; n_checks += 1
    assert r.status_code < 300, (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.json() if r.text else None


def no(r, *codes):
    global n_checks; n_checks += 1
    assert r.status_code in (codes or (400, 403, 404)), (r.request.method, r.request.url, r.status_code, r.text[:300]); return r.text


def check(c, *why):
    global n_checks; n_checks += 1
    assert c, why


class Place:
    """mom (Master Admin, owns Clubhouse), jo (instance Admin), and in Clubhouse: ada (Admin),
    sue (Supervisor), mo and max (Moderators), pat and cy (no role)."""

    def __init__(s, B):
        a = s.a = Api(B)
        r = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom", "server_name": "Clubhouse"}))
        s.t, s.id = {"mom": r["token"]}, {}
        s.gid = r["guild_id"]
        s.id["mom"] = ok(a.get(r["token"], "/api/users/@me"))["id"]
        s.code = ok(a.post(r["token"], f"/api/guilds/{s.gid}/invites", {"max_uses": 50}))["code"]
        for n in ("jo", "ada", "sue", "mo", "max", "pat", "cy"):
            s.join(n)
        roles = {x["name"]: x["id"] for x in s.guild()["roles"]}
        s.roles = roles
        for n, role in (("ada", "Admin"), ("sue", "Supervisor"), ("mo", "Moderator"), ("max", "Moderator")):
            ok(a.put(r["token"], f"/api/guilds/{s.gid}/members/{s.id[n]}/roles/{roles[role]}"))
        ok(a.post(r["token"], f"/api/admin/users/{s.id['jo']}/role", {"role": "admin"}))
        s.chat = next(c["id"] for c in s.guild()["channels"] if c["kind"] == "text")

    def guild(s):
        w = create_connection(s.a.B.replace("http", "ws") + "/api/gateway?access_token=" + s.t["mom"], timeout=5, http_no_proxy=["127.0.0.1"])
        d = json.loads(w.recv())["d"]; w.close()
        return next(g for g in d["guilds"] if g["guild"]["id"] == s.gid)

    def join(s, n, code=None):
        r = ok(requests.post(s.a.B + "/api/auth/register", json={"invite": code or s.code, "username": n, "display_name": n.title(), "password": "pass-word-123"}))
        s.t[n], s.id[n] = r["token"], r["user"]["id"]

    def say(s, n, text, ch=None):
        return ok(s.a.post(s.t[n], f"/api/channels/{ch or s.chat}/messages", {"content": text}))["id"]

    def log(s, n, gid=True, **q):
        p = f"/api/guilds/{s.gid}/staff-log" if gid else "/api/admin/staff-log"
        return ok(s.a.get(s.t[n], p + "?" + "&".join(f"{k}={v}" for k, v in q.items())))
