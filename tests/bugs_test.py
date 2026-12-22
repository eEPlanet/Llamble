# "Report a bug" (server/src/bugs.rs) against the REAL Llamble Store, with this Llamble NOT
# linked to it (beta testers run their own new Llambles): the preview is exactly what's sent and
# names nobody; the store takes it signed with this Llamble's own key; the person sees the
# store's updates; "This Llamble server" reports show to admins; 5 an hour per person.
# Args: base_url store_binary   (the Llamble runs with LLAMBLE_STORE_URL=http://127.0.0.1:8188)
import json, os, sqlite3, subprocess, sys, tempfile, time
import requests

B, STORE_BIN = sys.argv[1], sys.argv[2]
S = "http://127.0.0.1:8188"
H = lambda t: {"Authorization": "Bearer " + t}


def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:400])
    return r.json() if r.text else None


data = tempfile.mkdtemp()
store = subprocess.Popen([STORE_BIN], env=dict(os.environ, STORE_DATA=data, STORE_BIND="127.0.0.1:8188", STORE_PUBLIC_URL=S, RUST_LOG="warn", NO_COLOR="1"), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
try:
    for _ in range(80):
        try:
            if requests.get(S + "/", timeout=1).status_code < 500:
                break
        except Exception:
            pass
        time.sleep(0.25)

    s = ok(requests.post(B + "/api/setup", json={"username": "mom", "password": "master-pass1", "display_name": "Mom Smith", "server_name": "Family"}))
    MOM, gid = s["token"], s["guild_id"]
    inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(MOM), json={"max_uses": 5}))["code"]
    DAD = ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": "dad", "display_name": "Dad Smith", "password": "pass-word-123"}))["token"]
    me = ok(requests.get(B + "/api/instance"))

    ctx = ok(requests.get(B + "/api/bugs/context", headers=H(DAD)))
    assert ctx["linked"] is False and ctx["per_hour"] == 5 and any(a["id"] == "voice" for a in ctx["areas"]), ctx
    assert requests.get(B + "/api/bugs/context").status_code == 401
    print("context: versions, areas and games for the form; this Llamble isn't linked to the store")

    client = {"app": "0.2.90", "platform": "android", "device": "Mozilla/5.0 (Linux; Android 15) LlambleAndroid/0.2.90"}
    draft = {"kind": "bug", "about": {"kind": "app", "area": "voice"}, "title": "Mic cuts out", "what": "After 10 minutes nobody hears me.", "expected": "It keeps working",
             "steps": "1. Join voice\n2. Wait", "client": client, "logs": "06:01:02 error voice: track ended"}
    assert requests.post(B + "/api/bugs/preview", headers=H(DAD), json={**draft, "title": " "}).status_code == 400
    assert requests.post(B + "/api/bugs/preview", headers=H(DAD), json={**draft, "about": {"kind": "game", "game": "no.such"}}).status_code == 400
    pv = ok(requests.post(B + "/api/bugs/preview", headers=H(DAD), json=draft))["body"]
    txt = json.dumps(pv)
    assert pv["about"] == {"kind": "app", "area": "voice"} and pv["versions"]["platform"] == "android" and pv["logs"].endswith("track ended"), pv
    assert pv["reporter"].startswith("r-") and "dad" not in txt.lower() and "smith" not in txt.lower(), ("names nobody", pv)
    idea = ok(requests.post(B + "/api/bugs/preview", headers=H(DAD), json={**draft, "kind": "idea"}))["body"]
    assert "logs" not in idea and "steps" not in idea, "ideas carry no logs or steps"
    print("preview: exactly what will be sent; no name or account, only an opaque reporter ID")

    r1 = ok(requests.post(B + "/api/bugs", headers=H(DAD), json=draft))
    assert r1["number"] and r1["update"] == "Received", r1
    db = sqlite3.connect(os.path.join(data, "store.db"))
    row = db.execute("SELECT kind, about, area, title, reporter, llamble_uid, instance_id, logs, versions FROM reports WHERE id = ?", (r1["number"],)).fetchone()
    assert row[:5] == ("bug", "app", "voice", "Mic cuts out", pv["reporter"]) and row[5] == me["id"] and row[6] is None, row
    assert json.loads(row[8])["platform"] == "android" and "track ended" in row[7], row
    print("sent: the store took it from an unlinked Llamble, signed with that Llamble's key, as previewed")

    r2 = ok(requests.post(B + "/api/bugs", headers=H(DAD), json={**draft, "about": {"kind": "server"}, "title": "Uploads fail over 1 GB"}))
    db.execute("UPDATE reports SET status = 'fixed', fixed_in = '0.2.95', reporter_update = 'Fixed in version 0.2.95' WHERE id = ?", (r1["number"],))
    db.commit()
    mine = {x["number"]: x for x in ok(requests.get(B + "/api/bugs/mine", headers=H(DAD)))["items"]}
    assert mine[r1["number"]]["update"] == "Fixed in version 0.2.95" and mine[r1["number"]]["status"] == "fixed", mine
    assert mine[r2["number"]]["about"] == "server" and mine[r2["number"]]["update"] == "Received"
    assert ok(requests.get(B + "/api/bugs/mine", headers=H(MOM)))["items"] == [], "only your own"
    print("updates: the person sees what the store says about each report")

    assert requests.get(B + "/api/bugs/server", headers=H(DAD)).status_code == 403
    srv = ok(requests.get(B + "/api/bugs/server", headers=H(MOM)))["items"]
    assert [x["number"] for x in srv] == [r2["number"]] and srv[0]["by"] == "Dad Smith" and "1 GB" in srv[0]["title"], srv
    print("server reports: the Llamble's admins see reports about their server, and who sent them")

    for i in range(3):
        ok(requests.post(B + "/api/bugs", headers=H(DAD), json={**draft, "title": f"More {i}"}))
    r = requests.post(B + "/api/bugs", headers=H(DAD), json={**draft, "title": "One too many"})
    assert r.status_code == 429 and "5 reports" in r.text, (r.status_code, r.text)
    ok(requests.post(B + "/api/bugs", headers=H(MOM), json={**draft, "title": "Mom's own"}))
    print("limit: 5 an hour per person")
    print("BUGS OK")
finally:
    store.terminate()
    store.wait()
