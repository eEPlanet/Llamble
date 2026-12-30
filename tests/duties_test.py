# Staff duties: who may give what to whom, ready-made ones that tick themselves off, marking one
# done, "can't do it this time" and cover, reminders, late notices, and holders who leave. The
# clock is moved by changing when things are due in the database. Needs LLAMBLE_DUTIES_TICK_MS.
# Args: base_url data_dir
import sqlite3, sys, time
import staff_common as c
from staff_common import Place, check, no, ok

P = Place(sys.argv[1]); a, t, i, G = P.a, P.t, P.id, P.gid
db = sqlite3.connect(sys.argv[2] + "/llamble.db", timeout=10, isolation_level=None)
DAY, HOUR = 86_400_000, 3_600_000
now = lambda: int(time.time() * 1000)
D = f"/api/guilds/{G}/duties"
base = lambda who, title="Water the plants", **k: {"kind": "custom", "title": title, "who": i[who], "every": "day", "time": "21:00", "tz": "America/New_York", **k}
notes = lambda n, kind: [x for x in ok(a.get(t[n], "/api/notifications")) if x["kind"] == kind]
one = lambda n, d: next(x for x in ok(a.get(t[n], "/api/duties/mine"))["duties"] if x["id"] == d)
turns = lambda d: ok(a.get(t["mom"], f"/api/duties/{d}/history"))["turns"]


def wait(f, why, secs=6):
    end = time.time() + secs
    while time.time() < end:
        v = f()
        if v: check(True); return v
        time.sleep(0.1)
    check(False, why, db.execute("SELECT * FROM duty_turns").fetchall()[-6:])


def shift(d, days=0.0, hours=0.0):
    """As if that much time had passed for this duty."""
    ms = int(days * DAY + hours * HOUR)
    db.execute("UPDATE duty_turns SET opens_at = opens_at - ?, due_at = due_at - ?, reminded_at = reminded_at - ?, late_at = late_at - ?, late_reminded_at = late_reminded_at - ?, told_at = told_at - ?, done_at = done_at - ? WHERE duty_id = ?", (*[ms] * 7, d))


due_in = lambda d, ms: db.execute("UPDATE duty_turns SET due_at = ?, opens_at = MIN(opens_at, ?) WHERE duty_id = ? AND state = 'open'", (now() + ms, now() - DAY, d))

# ---- who may give
no(a.post(t["mo"], D, base("cy")), 403)               # a Moderator runs nothing
no(a.post(t["cy"], D, base("cy")), 403)
no(a.post(t["sue"], D, base("ada")), 403)              # someone above
no(a.post(t["ada"], D, base("mom")), 403)
no(a.post(t["sue"], D, {**base("mo"), "every": "sometimes"}), 400)
no(a.post(t["sue"], D, {**base("mo"), "time": "25:99"}), 400)
no(a.post(t["sue"], D, {**base("mo"), "tz": "Mars/Base"}), 400)
no(a.post(t["sue"], D, {**base("mo"), "title": "  "}), 400)
no(a.post(t["sue"], D, {**base("mo"), "cover": i["mo"]}), 400)
no(a.post(t["sue"], D, {**base("mo"), "cover": i["ada"]}), 403)
no(a.post(t["mom"], D, {**base("mo"), "kind": "backups"}), 400)       # not a server's
no(a.post(t["jo"], "/api/admin/duties", {**base("mo"), "kind": "backups"}), 403)   # only the Master Admin gives that one
no(a.post(t["mo"], "/api/admin/duties", base("cy")), 403)
no(a.post(t["jo"], "/api/admin/duties", base("mom")), 403)
no(a.post(t["ada"], D, {**base("mo"), "kind": "reports"}), 403)       # only who handles reports gives that
r = ok(a.get(t["sue"], D + "?people=1"))["people"]
check({x["display_name"] for x in r} == {"Sue", "Mo", "Max", "Pat", "Cy", "Jo"}, r)
check(ok(a.get(t["mo"], D + "?people=1"))["people"] == [])
check([k["id"] for k in ok(a.get(t["sue"], D))["kinds"]] == ["joins", "custom"] and [k["id"] for k in ok(a.get(t["mom"], D))["kinds"]] == ["reports", "joins", "custom"])

d = ok(a.post(t["sue"], D, base("mo", cover=i["max"])))
W = d["id"]
check(d["status"] == "due" and d["from"]["id"] == i["sue"] and notes("mo", "duty_given")[0]["data"]["title"] == "Water the plants")
check([x["id"] for x in ok(a.get(t["sue"], D))["duties"]] == [W] and [x["id"] for x in ok(a.get(t["ada"], D))["duties"]] == [W])
check(ok(a.get(t["cy"], D))["duties"] == [] and ok(a.get(t["cy"], "/api/duties/mine"))["duties"] == [])
no(a.get(t["cy"], f"/api/duties/{W}/history"), 403)
for who in ("mo", "cy", "max"):
    no(a.patch(t[who], f"/api/duties/{W}", base("mo"))); no(a.dele(t[who], f"/api/duties/{W}"))
no(a.post(t["cy"], f"/api/duties/{W}/done"), 404)

# ---- marking it done
x = ok(a.post(t["mo"], f"/api/duties/{W}/done", {"note": "Two were dry"}))
check(x["status"] == "done" and not x["can_mark"], x)
no(a.post(t["mo"], f"/api/duties/{W}/done"), 400)     # already done for this time
no(a.post(t["mo"], f"/api/duties/{W}/cant"), 400)
l = P.log("sue")["lines"][0]
check(l["text"] == "Done: Water the plants" and l["note"] == "Two were dry" and l["duty"]["late"] is False and l["tone"] == "good", l)

# the timer runs all along: it must never find a duty between two turns and open the same time again
for n in range(12):
    q = ok(a.post(t["sue"], D, base("pat", f"Round {n}")))["id"]
    y = ok(a.post(t["pat"], f"/api/duties/{q}/done")); check(y["status"] == "done", y)
    check([x["state"] for x in turns(q)] == ["done"]); ok(a.dele(t["sue"], f"/api/duties/{q}"))

# given after the morning reminder's time, for the same day: one notice, not a reminder on top.
# The zone is one where it's about noon now, so this is checked whatever the hour.
off = 12 - time.gmtime().tm_hour; noon = f"Etc/GMT{-off:+d}" if off else "Etc/GMT"
q = ok(a.post(t["sue"], D, base("pat", "Feed the fish", tz=noon)))["id"]
time.sleep(0.6); check(len(notes("pat", "duty_given")) == 1 and not notes("pat", "duty_due"), notes("pat", "duty_due"))
# given a while ago, and the time changes today: that they do hear about
db.execute("UPDATE duty_turns SET opens_at = opens_at - ? WHERE duty_id = ?", (DAY, q))
ok(a.patch(t["sue"], f"/api/duties/{q}", base("pat", "Feed the fish", tz=noon, time="20:00")))
wait(lambda: notes("pat", "duty_due"), "no reminder after a new time"); ok(a.dele(t["sue"], f"/api/duties/{q}"))

# ---- a reminder the morning it's due, once
shift(W, days=1); due_in(W, 20 * 60_000)
n = wait(lambda: notes("mo", "duty_due"), "no reminder"); check(n[0]["data"]["duty"] == "custom" and n[0]["data"]["late_days"] is None)
time.sleep(0.5); check(len(notes("mo", "duty_due")) == 1)
no(a.post(t["sue"], f"/api/duties/{W}/remind"), 400)  # just reminded
check(sum(x["text"] == "Reminder sent: Water the plants" and x["to"]["id"] == i["mo"] and x["by"] is None for x in P.log("sue")["lines"]) == 1)

# ---- not done: missed, then the giver hears about it once
due_in(W, -5 * 60_000)
wait(lambda: any(x["text"] == "Missed: Water the plants" for x in P.log("sue")["lines"]), "no missed line")
check(one("mo", W)["status"] == "late" and one("mo", W)["late_days"] == 0 and not notes("sue", "duty_late"))
shift(W, days=1.02)
n = wait(lambda: notes("sue", "duty_late"), "nobody told")
check(n[0]["data"]["who"]["id"] == i["mo"] and n[0]["data"]["late_days"] == 1, n)
shift(W, days=1); time.sleep(0.6)
check(one("mo", W)["late_days"] == 2 and len(notes("sue", "duty_late")) == 1, one("mo", W))
check(sum(x["text"] == "Told Sue it's late: Water the plants" for x in P.log("sue")["lines"]) == 1)
check(not any(x["text"].startswith(("Missed", "Told", "Reminder")) and "Water" in x["text"] for x in P.log("max")["lines"]))  # level: not for them
ok(a.post(t["mo"], f"/api/duties/{W}/done"))
check(not notes("sue", "duty_late") and not [x for x in notes("mo", "duty_due") if x["data"]["late_days"] is not None])  # the late notices go once it's done (by day, today's reminder may come straight after)
check(next(x for x in P.log("sue")["lines"] if x["text"] == "Done: Water the plants")["duty"]["late"] is True and one("mo", W)["late_since"] is None)
h = turns(W); check(h[0]["state"] == "done" and h[0]["late"] and "missed" in [x["state"] for x in h] and h[-1]["note"] == "Two were dry", h)

# ---- can't do it: the cover gets it, for this time only
shift(W, days=0.5); due_in(W, 10 * HOUR)
ok(a.post(t["mo"], f"/api/duties/{W}/cant", {"note": "away"}))
check(notes("max", "duty_cover")[0]["data"]["note"] == "away" and notes("sue", "duty_cant")[0]["data"]["cover"]["id"] == i["max"])
check(one("max", W)["mine"] and one("max", W)["can_mark"] and not one("mo", W)["mine"])
ok(a.post(t["max"], f"/api/duties/{W}/cant", {"note": "me too"}))  # nobody left: skipped
check(turns(W)[0]["state"] == "skipped" and one("mo", W)["mine"] and ok(a.get(t["max"], "/api/duties/mine"))["duties"] == [])

# ---- changing and handing over
no(a.patch(t["sue"], f"/api/duties/{W}", {**base("mo"), "kind": "joins"}), 400)
x = ok(a.patch(t["ada"], f"/api/duties/{W}", {**base("max", "Water everything"), "every": "week", "on_day": 5}))
check(x["who"]["id"] == i["max"] and x["from"]["id"] == i["ada"] and notes("mo", "duty_ended") and notes("max", "duty_given"))
ok(a.dele(t["sue"], f"/api/duties/{W}")); check(notes("max", "duty_ended") and ok(a.get(t["max"], "/api/duties/mine"))["duties"] == [])
no(a.post(t["max"], f"/api/duties/{W}/done"), 404)

# ---- your own: give it, change it, drop it; but not one somebody above gave you
x = ok(a.post(t["sue"], D, base("sue", "Post the events"))); ok(a.dele(t["sue"], f"/api/duties/{x['id']}"))
x = ok(a.post(t["ada"], D, base("sue", "Post the events"))); no(a.dele(t["sue"], f"/api/duties/{x['id']}"), 403); ok(a.dele(t["mom"], f"/api/duties/{x['id']}"))

# ---- people asking to join: the duty opens that one thing
ok(a.patch(t["mom"], f"/api/guilds/{G}", {"join_mode": "request"}))
code = ok(a.post(t["mom"], "/api/admin/invites", {"max_uses": 5}))["code"]
for n in ("ned", "eve"): P.join(n, code)
no(a.get(t["cy"], f"/api/guilds/{G}/join-requests"), 403)
J = ok(a.post(t["ada"], D, {**base("cy"), "kind": "joins"})); check(J["title"] == "Answer people asking to join" and J["waiting"] == 0)
no(a.post(t["ada"], D, {**base("cy"), "kind": "joins"}), 400)  # already has it
for n in ("ned", "eve"): ok(a.post(t[n], f"/api/discover/{G}/request", {"note": "hi"}))
check(len(notes("cy", "join_request")) == 2 and one("cy", J["id"])["waiting"] == 2)
no(a.post(t["cy"], f"/api/duties/{J['id']}/done"), 400)       # it ticks itself off
ok(a.post(t["cy"], f"/api/guilds/{G}/join-requests/{i['ned']}/approve")); check(one("cy", J["id"])["status"] == "due")
ok(a.post(t["cy"], f"/api/guilds/{G}/join-requests/{i['eve']}/decline")); check(one("cy", J["id"])["status"] == "done", one("cy", J["id"]))
l = P.log("mom")["lines"][0]; check(l["text"] == "Said no to Eve joining" and l["duty"]["title"] == "Answer people asking to join", l)
no(a.get(t["cy"], f"/api/guilds/{G}/staff-log"), 403); no(a.dele(t["cy"], f"/api/guilds/{G}/members/{i['ned']}"), 403)
# nothing waiting when it's due: done, with no line and no reminder
shift(J["id"], days=1); due_in(J["id"], -1000); k = len(P.log("mom")["lines"])
wait(lambda: turns(J["id"])[0]["note"] == "Nothing was waiting", "not done by itself"); check(len(P.log("mom")["lines"]) == k and not notes("cy", "duty_due"))
ok(a.dele(t["ada"], f"/api/duties/{J['id']}")); no(a.get(t["cy"], f"/api/guilds/{G}/join-requests"), 403)

# ---- reports: the holder sees what they can handle, never about someone above, and can't ban
m1, m2 = P.say("pat", "rude thing"), P.say("mo", "mod being rude")
R = ok(a.post(t["mom"], D, {**base("max"), "kind": "reports"}))
for m in (m1, m2): ok(a.post(t["ned"], "/api/reports", {"message_id": m, "reason": "harassment"}))
r = ok(a.get(t["max"], "/api/reports")); check([x["message_id"] for x in r] == [m1], r)     # Mo is level with Max
check(len(notes("max", "report")) == 1 and one("max", R["id"])["waiting"] == 1)
check(ok(a.get(t["mo"], "/api/reports")) == [] and len(ok(a.get(t["mom"], "/api/reports"))) == 2)
no(a.post(t["max"], f"/api/reports/{r[0]['id']}/resolve", {"action": "ban"}), 403)
ok(a.post(t["max"], f"/api/reports/{r[0]['id']}/resolve", {"action": "delete"}))
check(one("max", R["id"])["status"] == "done")
l = P.log("mom")["lines"][0]; check(l["text"] == "Closed a report about Pat" and l["note"] == "removed the post" and l["duty"]["kind"] == "reports", l)
# on the instance: a member can hold it, but not see reports about admins
I = ok(a.post(t["jo"], "/api/admin/duties", {**base("cy"), "kind": "reports"}))
ok(a.post(t["ned"], "/api/reports", {"user_id": i["jo"], "reason": "spam"}))
who = [x["user"]["id"] for x in ok(a.get(t["cy"], "/api/reports")) if x["status"] == "open"]
check(who == [i["mo"]], who)
check(len(ok(a.get(t["jo"], "/api/admin/duties"))["duties"]) == 1)
mb = ok(a.post(t["mom"], "/api/admin/duties", base("mom", "Look at the disk")))  # the Master Admin, to themself
no(a.dele(t["jo"], f"/api/duties/{mb['id']}")); check([x["id"] for x in ok(a.get(t["jo"], "/api/admin/duties"))["duties"]] == [I["id"]])

# ---- not for restricted members; kids only one somebody wrote
P.join("kid"); ok(a.post(t["mom"], f"/api/admin/users/{i['kid']}/kid", {"is_kid": True, "guardians": ["mom"]}))
no(a.post(t["mom"], D, {**base("kid"), "kind": "joins"}), 400); ok(a.post(t["mom"], D, base("kid", "Feed the fish")))
P.join("rex"); ok(a.put(t["mom"], f"/api/admin/users/{i['rex']}/restrict", {"limits": {"servers": {G: None}, "text": "write"}}))
no(a.post(t["mom"], D, base("rex")), 400)
# restricted later: whatever they held ends
ok(a.put(t["mom"], f"/api/admin/users/{i['cy']}/restrict", {"limits": {"servers": {G: None}, "text": "write"}}))
check(ok(a.get(t["cy"], "/api/reports")) == [])
wait(lambda: any(x["text"] == "Duty ended: Go through the reports" for x in P.log("mom", gid=False)["lines"]), "still held")
wait(lambda: notes("jo", "duty_left"), "giver not told")

# ---- someone who leaves drops theirs, and the server's end with it
g = ok(a.post(t["sue"], D, base("mo", "Say hello")))["id"]
ok(a.dele(t["mo"], f"/api/guilds/{G}/members/@me"))
wait(lambda: not any(x["id"] == g for x in ok(a.get(t["sue"], D))["duties"]), "still there"); check(notes("sue", "duty_left"))
ok(a.dele(t["mom"], f"/api/guilds/{G}"))
wait(lambda: ok(a.get(t["max"], "/api/duties/mine"))["duties"] == [], "a gone server's duty")
print(f"duties: {c.n_checks} checks OK")
