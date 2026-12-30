# The staff log: every staff action adds one plain line; people see their own lines and those of
# people below them, then and now; private spaces stay private; no words of any message; nothing
# can be changed or cleared, not even in the database. Args: base_url data_dir
import sqlite3, sys, time
import staff_common as c
from staff_common import Place, check, no, ok

P = Place(sys.argv[1]); a, t, i, G = P.a, P.t, P.id, P.gid
texts = lambda l: [x["text"] for x in l["lines"]]

# ---- people, messages, spaces, roles
SECRET = "the launch code is walrus"
m = [P.say("pat", f"{SECRET} {k}") for k in range(4)]
for x in m[:3]:
    ok(a.dele(t["mo"], f"/api/messages/{x}"))
mine = P.say("mo", "my own"); ok(a.dele(t["mo"], f"/api/messages/{mine}"))  # your own: not staff work
r = ok(a.post(t["ada"], f"/api/guilds/{G}/roles", {"name": "Greeter", "permissions": 0}))
ok(a.put(t["ada"], f"/api/guilds/{G}/members/{i['cy']}/roles/{r['id']}"))
ok(a.put(t["ada"], f"/api/guilds/{G}/members/{i['cy']}/roles/{r['id']}"))  # already had it: no line
ok(a.dele(t["ada"], f"/api/guilds/{G}/members/{i['cy']}/roles/{r['id']}"))
ok(a.dele(t["mo"], f"/api/guilds/{G}/members/{i['cy']}?reason=spam%20links"))
ok(a.put(t["sue"], f"/api/guilds/{G}/bans/{i['pat']}", {"reason": "kept coming back"}))
room = ok(a.post(t["sue"], f"/api/guilds/{G}/channels", {"name": "Back Office", "kind": "voice", "access": "private"}))["id"]
ok(a.post(t["sue"], f"/api/channels/{room}/lock", {"locked": True}))
ok(a.patch(t["sue"], f"/api/channels/{P.chat}", {"topic": "hello"}))
ok(a.patch(t["sue"], f"/api/channels/{P.chat}", {"topic": "hello"}))  # nothing changed: no line
ok(a.dele(t["ada"], f"/api/guilds/{G}/bans/{i['pat']}"))
ok(a.patch(t["mom"], f"/api/guilds/{G}", {"name": "The Clubhouse", "join_mode": "request"}))

owner = P.log("mom")
T = texts(owner)
for want in ["Deleted 3 messages by Pat in general", "Kicked Cy", "Banned Pat", "Made the space Back Office", "Locked the space Back Office", "Changed how general looks",
             "Made the role Greeter", "Gave Cy the role Greeter", "Took the role Greeter from Cy", "Lifted the ban on Pat", "Renamed the server", "Changed how people join"]:
    check(T.count(want) == 1, want, T)
line = lambda l, s: next(x for x in l["lines"] if x["text"] == s)
check(line(owner, "Kicked Cy")["reason"] == "spam links" and line(owner, "Kicked Cy")["standing"] == "Moderator" and line(owner, "Kicked Cy")["by"]["display_name"] == "Mo")
check(owner["you"] == "Owner" and owner["keep_days"] == 365)
check("walrus" not in str(owner) and "walrus" not in str(P.log("mom", gid=False)), "message words in the log")

# ---- who sees what in the server
sees = lambda n: {x["by"]["display_name"] for x in P.log(n)["lines"] if x["by"]}
check(sees("mom") == {"Mom", "Ada", "Sue", "Mo"}, sees("mom"))
check(sees("ada") == {"Ada", "Sue", "Mo"}, sees("ada"))
check(sees("sue") == {"Sue", "Mo"}, sees("sue"))
check(sees("mo") == {"Mo"}, sees("mo"))
check(sees("max") == set(), sees("max"))  # level with Mo: not below
no(a.get(t["cy"], f"/api/guilds/{G}/staff-log"), 404)
P.join("ned"); no(a.get(t["ned"], f"/api/guilds/{G}/staff-log"), 403)
no(a.get(t["jo"], f"/api/guilds/{G}/staff-log"), 403)  # an instance admin with no role there uses the instance's page

# filters
check(texts(P.log("mom", kind="roles")).count("Kicked Cy") == 0 and "Made the role Greeter" in texts(P.log("mom", kind="roles")))
check({x["by"]["id"] for x in P.log("mom", who=i["sue"])["lines"]} == {i["sue"]})
check({x["display_name"] for x in P.log("sue")["people"]} == {"Sue", "Mo"})
no(a.get(t["mom"], f"/api/guilds/{G}/staff-log?kind=nonsense"), 400)
no(a.get(t["mom"], f"/api/guilds/{G}/staff-log?format=csv&kind=nonsense"), 400)
# asking for someone above gives nothing, not an error that says more
check(P.log("mo", who=i["mom"])["lines"] == [])

# ---- moving up never opens old lines about people who were above or level
ok(a.put(t["mom"], f"/api/guilds/{G}/members/{i['max']}/roles/{P.roles['Admin']}"))
check("Sue" in sees("max") and "Ada" not in sees("max"), sees("max"))
# someone moved down: their old lines (made as an Admin) stay with the Owner
ok(a.dele(t["mom"], f"/api/guilds/{G}/members/{i['ada']}/roles/{P.roles['Admin']}"))
check("Ada" not in sees("sue") and "Ada" not in sees("max") and "Ada" in sees("mom"))
# someone moved up: lines from when they were a Moderator are no longer for the Supervisor
ok(a.put(t["mom"], f"/api/guilds/{G}/members/{i['mo']}/roles/{P.roles['Admin']}"))
check("Mo" not in sees("sue"), sees("sue"))
ok(a.dele(t["mom"], f"/api/guilds/{G}/members/{i['mo']}/roles/{P.roles['Admin']}"))
check("Mo" in sees("sue"))

# ---- a private space's name only for people who can see it
hi = ok(a.post(t["mom"], f"/api/guilds/{G}/roles", {"name": "Elder", "permissions": 1 << 10}))  # kicks, sees no private spaces
ok(a.patch(t["mom"], f"/api/guilds/{G}/roles/{hi['id']}", {"position": 35}))
P.join("eli"); ok(a.put(t["mom"], f"/api/guilds/{G}/members/{i['eli']}/roles/{hi['id']}"))
e = texts(P.log("eli"))
check("Locked the space a private space" in e and not any("Back Office" in x for x in e), e)
ok(a.dele(t["sue"], f"/api/channels/{room}"))
e = texts(P.log("eli")); check("Deleted the space a private space" in e and not any("Back Office" in x for x in e), e)
check("Deleted the space Back Office" in texts(P.log("mom")))

# ---- the instance
ok(a.post(t["jo"], f"/api/admin/users/{i['cy']}/reset-password"))
ok(a.put(t["mom"], "/api/admin/settings", {"max_upload_mb": 640, "jellyfin_key": "hunter2-key", "watch_party": False}))
ok(a.put(t["mom"], "/api/admin/smtp", {"host": "mail.example.com", "port": 587, "username": "u", "password": "hunter2", "from": ""}))
ok(a.put(t["jo"], f"/api/admin/users/{i['ned']}/restrict", {"limits": {"servers": {}, "text": "write", "find_servers": True}}))
no(a.put(t["ned"], "/api/admin/smtp", {"host": "x"}))  # refused: no line
og = ok(a.post(t["mom"], "/api/guilds", {"name": "Old test"}))["guild"]["id"]
ok(a.dele(t["jo"], f"/api/guilds/{og}?reason=asked%20by%20its%20owner"))
ok(a.put(t["mom"], "/api/admin/features", {"shows": False, "walkie": False}))
ok(a.put(t["mom"], "/api/admin/features", {"shows": True}))
I = P.log("mom", gid=False); T = texts(I)
for want in ["Turned off shows", "Turned off Walkie", "Turned on shows", "Made Jo an Admin", "Reset Cy's password", "Changed the biggest upload (MB)", "Turned off Watch Party", "Changed the email settings", "Set limits for Ned", "Deleted the server “Old test”", "Kicked Cy"]:
    check(T.count(want) == 1, want, T)
check(line(I, "Changed the biggest upload (MB)")["note"].startswith("640, was "))
check(line(I, "Deleted the server “Old test”")["reason"] == "asked by its owner" and line(I, "Deleted the server “Old test”")["note"] == "It had 1 member")
check("hunter2" not in str(I), "a password in the log")
# the admin sees members' work in servers and their own, not the Master Admin's
by = {x["by"]["display_name"] for x in P.log("jo", gid=False)["lines"] if x["by"]}
check("Mom" not in by and {"Jo", "Sue", "Mo", "Ada"} <= by, by)
no(a.get(t["mo"], "/api/admin/staff-log"), 403)
check({x["guild"] and x["guild"]["id"] for x in P.log("mom", gid=False, place=G)["lines"]} == {G})
check({x["guild"] and x["guild"]["id"] for x in P.log("mom", gid=False, place="here")["lines"]} == {None})
check("The Clubhouse" in [p["name"] for p in I["places"]])
# my own lines, from anywhere
m = ok(a.get(t["mo"], "/api/staff-log/mine")); check({x["by"]["display_name"] for x in m["lines"]} == {"Mo"} and "Kicked Cy" in texts(m))

# ---- the card behind a name
p = ok(a.get(t["mom"], f"/api/guilds/{G}/staff-log/people/{i['mo']}"))
s = {x["text"]: x["note"] for x in p["sums"]}
check(s.get("1 person kicked") == "1 for “spam links”" and s.get("3 messages deleted") == "In general" and p["standing"] == "Moderator" and p["can_give"], p)
no(a.get(t["mo"], f"/api/guilds/{G}/staff-log/people/{i['sue']}"), 403)
no(a.get(t["mo"], f"/api/guilds/{G}/staff-log/people/{i['max']}"), 403)
ok(a.get(t["mo"], f"/api/guilds/{G}/staff-log/people/{i['mo']}"))
no(a.get(t["jo"], f"/api/admin/staff-log/people/{i['mom']}"), 403)

# ---- a file, with names that can't run as formulas
ok(a.patch(t["mo"], "/api/users/@me", {"display_name": "=HYPERLINK(1)"}))
r = a.get(t["mom"], f"/api/guilds/{G}/staff-log?format=csv&days=0"); f = r.content.decode("utf-8-sig")
check(r.status_code == 200 and f.startswith("When (UTC),Who") and "\"'=HYPERLINK(1)\"" in f and "Kicked Cy" in f and "walrus" not in f, f[:400])
check("Saved the staff log as a file" in texts(P.log("mom")))
check("Kicked Cy" not in a.get(t["max"], f"/api/guilds/{G}/staff-log?format=csv&who={i['mom']}").text)

# ---- an erased account: its lines stay, its name doesn't
ok(a.dele(t["mom"], f"/api/admin/users/{i['cy']}"))
T = texts(P.log("mom")); check("Kicked Deleted User" in T and not any("Cy" in x for x in T), T)

# ---- how long it's kept, and nothing changed or cleared
no(a.put(t["jo"], "/api/admin/staff-log/keep", {"days": 400}), 403)
no(a.put(t["mom"], "/api/admin/staff-log/keep", {"days": 30}), 400)
ok(a.put(t["mom"], "/api/admin/staff-log/keep", {"days": 730})); check(P.log("mom")["keep_days"] == 730)
no(a.dele(t["mom"], "/api/admin/staff-log"), 405)
db = sqlite3.connect(sys.argv[2] + "/llamble.db", timeout=10)
for q in ("UPDATE staff_log SET text = 'nothing'", "DELETE FROM staff_log"):
    try:
        db.execute(q); check(False, q)
    except sqlite3.IntegrityError as e:
        check("staff log" in str(e))
    db.rollback()
db.execute("INSERT INTO staff_log (at, kind, text) VALUES (?, 'settings', 'old')", (int((time.time() - 91 * 86400) * 1000),)); db.commit()
check(db.execute("DELETE FROM staff_log WHERE text = 'old'").rowcount == 1); db.commit()

# ---- many lines: pages
for k in range(70):
    ok(a.patch(t["mom"], f"/api/guilds/{G}", {"description": f"d{k}"}))
p1 = P.log("mom"); check(p1["more"] and len(p1["lines"]) == 60)
p2 = P.log("mom", before=p1["next"]); check(not {x["id"] for x in p1["lines"]} & {x["id"] for x in p2["lines"]} and p2["lines"])
print(f"staff log: {c.n_checks} checks OK")
