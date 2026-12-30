# Staff duties and the staff log in the app, in a browser: giving a duty, changing it, reminding,
# marking it done, being late, a person's card, filters, reasons, and what each kind of staff
# sees. On a computer and a phone. Needs LLAMBLE_WEB_DIR and LLAMBLE_DUTIES_TICK_MS; pictures go
# to $SHOTS. Args: base_url data_dir
import os, re, sqlite3, sys, time
from playwright.sync_api import sync_playwright, expect
from staff_common import Place, check, ok
import staff_common as c

B = sys.argv[1]; P = Place(B); a, t, i, G = P.a, P.t, P.id, P.gid
db = sqlite3.connect(sys.argv[2] + "/llamble.db", timeout=10, isolation_level=None)
OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)
expect.set_options(timeout=8000)
now = lambda: int(time.time() * 1000)

# something to read: a few things staff did
for n in range(3): ok(a.dele(t["mo"], f"/api/messages/{P.say('pat', f'spam {n}')}"))
P.join("riley"); ok(a.dele(t["sue"], f"/api/guilds/{G}/members/{i['riley']}?reason=kept+posting+spam"))
ok(a.post(t["pat"], "/api/reports", {"user_id": i["cy"], "reason": "spam", "note": ""}))
m = P.say("cy", "buy my stuff"); ok(a.post(t["pat"], "/api/reports", {"message_id": m, "reason": "spam", "note": ""}))


def page(b, who, **kw):
    pg = b.new_context(timezone_id="America/New_York", **kw).new_page(); pg.errors = []
    pg.on("pageerror", lambda e: pg.errors.append(str(e)))
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{t[who]}')"); pg.goto(B + "/")
    pg.wait_for_selector(".guild-logo", state="attached", timeout=15000); pg.wait_for_timeout(800)
    return pg


def shot(pg, name, sel=None):
    pg.wait_for_timeout(250)
    if sel: pg.locator(sel).last.screenshot(path=f"{OUT}/{name}.png")
    else: pg.screenshot(path=f"{OUT}/{name}.png")


def mine(pg, tab):
    pg.keyboard.press("Escape")
    if not pg.locator("[title*='ettings']:visible").count(): pg.click(".m-menu")
    pg.locator("[title*='ettings']:visible").first.click(); pg.locator(".settings-nav button", has_text=re.compile(f"^{tab}$")).click()


def server(pg, tab):
    if pg.locator(".settings").count(): pg.keyboard.press("Escape")
    pg.locator(".guild-btn[title='Clubhouse']").click(button="right"); pg.locator("text=/^Server Settings$/").click()
    pg.locator(".settings-nav button", has_text=re.compile(f"^{tab}$")).click()


row = lambda pg, text: pg.locator(".staff-row").filter(has=pg.locator("b", has_text=text))
fits = lambda pg, sel: pg.evaluate("s => { const m = [...document.querySelectorAll(s)].pop(); return m.scrollWidth <= m.clientWidth && m.getBoundingClientRect().right <= innerWidth + 1 }", sel)

with sync_playwright() as p:
    b = p.chromium.launch(executable_path=os.environ.get("CHROMIUM") or None)
    size = dict(viewport={"width": 1280, "height": 860}, device_scale_factor=2)
    mom = page(b, "mom", **size)

    # ---- the instance: give duties
    mine(mom, "Staff duties"); expect(mom.locator(".staff-empty")).to_contain_text("No duties yet")
    mom.click("text=+ Give a duty"); w = mom.locator(".duty-modal")
    expect(w.locator(".rs-tile b")).to_have_text(["Go through the reports", "Look after backups", "Something else"])
    expect(w.locator("button:has-text('Give this duty')")).to_be_disabled()
    w.locator("[aria-label='Who']").select_option(label="Jo, Admin"); shot(mom, "2-give-a-duty", ".duty-modal"); check(fits(mom, ".duty-modal"))
    w.locator("button:has-text('Give this duty')").click(); expect(w).to_have_count(0)
    expect(row(mom, "Go through the reports")).to_contain_text(re.compile("Jo · every day · 2 reports waiting since today"))
    mom.click("text=+ Give a duty"); w.locator("text=Something else").click(); w.locator(".duty-title").fill("Check that the disk has room")
    w.locator("[aria-label='Who']").select_option(label="Mom, Master Admin"); w.locator("[aria-label='How often']").select_option("month")
    expect(w.locator("[aria-label='Day']")).to_have_value("1"); w.locator("button:has-text('Give this duty')").click(); expect(w).to_have_count(0)
    expect(row(mom, "disk has room")).to_contain_text("first of the month"); check(row(mom, "disk has room").locator(".duty-pill.amber").count() == 1)

    # ---- a server: Friday's duty for a Moderator, with cover
    server(mom, "Staff duties"); mom.click("text=+ Give a duty")
    expect(w.locator(".rs-tile")).to_have_count(3); w.locator("text=Something else").click(); w.locator(".duty-title").fill("Tidy the pinned posts")
    w.locator("[aria-label='Who']").select_option(label="Mo, Moderator"); w.locator("[aria-label='How often']").select_option("week")
    expect(w.locator("[aria-label='Day']")).to_have_value("5"); check("Mo, Moderator" not in w.locator("[aria-label='Who covers']").inner_text())
    w.locator("[aria-label='Who covers']").select_option(label="Max, Moderator"); w.locator("button:has-text('Give this duty')").click(); expect(w).to_have_count(0)
    expect(row(mom, "pinned posts")).to_contain_text("Mo · every Friday")
    # change it
    row(mom, "pinned posts").locator("text=Edit").click(); expect(w.locator(".duty-title")).to_have_value("Tidy the pinned posts"); expect(w.locator("[aria-label='Who covers']")).to_have_value(i["max"])
    w.locator("[aria-label='How often']").select_option("day"); w.locator("[aria-label='By when']").select_option("18:00"); w.locator("button:has-text('Save')").click(); expect(w).to_have_count(0)
    expect(row(mom, "pinned posts")).to_contain_text("Mo · every day")

    # ---- Mo: told about it, does it with a note
    mo = page(b, "mo", **size)
    d = next(x for x in ok(a.get(t["mo"], "/api/duties/mine"))["duties"])["id"]
    mine(mo, "My duties"); r = row(mo, "Tidy the pinned posts in Clubhouse"); expect(r).to_contain_text("Every day by 6:00 PM · from Mom"); shot(mo, "3-my-duties")
    r.locator("text=Mark done").click(); mo.locator(".modal textarea").fill("Took down 4 old ones. The rules post needs a new link."); shot(mo, "4-mark-done", ".modal")
    mo.locator(".modal button:has-text('Mark done')").click(); expect(r.locator(".duty-pill")).to_have_text("Done"); expect(r.locator("button")).to_have_count(0)
    mo.click("text=See my log"); expect(mo.locator(".settings-body h2")).to_have_text("My log"); expect(row(mo, "Done: Tidy")).to_contain_text("Took down 4 old ones"); check(row(mo, "Deleted 3 messages").count() == 1, mo.locator(".settings-body").inner_text())
    check(mo.locator(".settings-nav button:text-is('Staff log')").count() == 0)
    # the giver's open page changed by itself
    expect(row(mom, "pinned posts").locator(".duty-pill")).to_have_text("Done"); row(mom, "pinned posts").locator("text=History").click()
    expect(mom.locator(".duty-turns")).to_contain_text("Took down 4 old ones"); shot(mom, "5-history", ".duty-modal"); mom.locator(".modal button:text-is('Close')").click()

    # ---- late: Jo's reports, two days on
    dj = next(x for x in ok(a.get(t["mom"], "/api/admin/duties"))["duties"] if x["kind"] == "reports")["id"]
    db.execute("UPDATE duty_turns SET due_at = ?, opens_at = ? WHERE duty_id = ? AND state = 'open'", (now() - 30 * 3600_000, now() - 60 * 3600_000, dj)); db.execute("UPDATE reports SET created_at = created_at - ?", (60 * 3600_000,))
    for _ in range(60):
        late = [x for x in ok(a.get(t["mom"], "/api/notifications")) if x["kind"] == "duty_late"]
        if late: break
        time.sleep(0.1)
    check(late)
    mine(mom, "Accounts"); mom.locator(".settings-nav button:text-is('Staff duties')").click(); r = row(mom, "Go through the reports"); expect(r.locator(".duty-pill.red")).to_have_text("1 day late"); expect(mom.locator(".profile-section").first).to_have_text("Needs a look")
    shot(mom, "1-duties-page"); r.locator("text=Remind").click(); expect(mom.locator("body")).to_contain_text(re.compile("Jo got a reminder|reminded a few minutes ago"))
    # the notice, with both ways to go on
    mom.keyboard.press("Escape"); mom.locator("[title='Home'], .guild-logo").first.click(); see = mom.locator("text=See all").first; expect(see).to_be_visible(); see.click()
    n = mom.locator(".notice").filter(has_text="A duty is late"); expect(n).to_contain_text("Jo hasn't done “Go through the reports” since"); shot(mom, "6-late-notice")
    n.locator("text=Give it to someone else").click(); expect(w.locator(".duty-fixed")).to_have_text("Go through the reports"); expect(w.locator("[aria-label='Who']")).to_have_value(i["jo"]); w.locator("text=Cancel").click()
    n.locator("text=Open the reports").click(); expect(mom.locator(".settings-body h2")).to_have_text("Reports"); expect(mom.locator(".report-card.open")).to_have_count(2)
    # Jo goes through them: it ticks itself off
    jo = page(b, "jo", **size); mine(jo, "My duties"); row(jo, "Go through the reports").locator("text=Open").click(); expect(jo.locator(".settings-body h2")).to_have_text("Reports")
    for left in (1, 0): jo.locator(".report-card.open button:text-is('Dismiss')").first.click(); expect(jo.locator(".report-card.open")).to_have_count(left)
    jo.locator(".settings-nav button:text-is('My duties')").click(); expect(row(jo, "Go through the reports").locator(".duty-pill")).to_have_text("Done")

    # ---- the staff log: the instance's, with filters
    mine(mom, "Staff log"); expect(mom.locator(".log-day").first).to_have_text("Today"); expect(mom.locator(".log-foot")).to_contain_text("You see everyone because you're the Master Admin")
    expect(mom.locator(".staff-page")).to_contain_text("duty done late: go through the reports"); expect(row(mom, "Kicked Riley")).to_contain_text("reason: “kept posting spam”"); expect(row(mom, "Kicked Riley")).to_contain_text("in Clubhouse")
    shot(mom, "7-instance-log")
    mom.locator("[aria-label='What']").select_option("reports"); expect(row(mom, "Kicked Riley")).to_have_count(0); check(mom.locator(".staff-row").count() >= 2)
    mom.locator("[aria-label='What']").select_option(""); mom.locator("[aria-label='Who']").select_option(i["mo"]); expect(row(mom, "Kicked Riley")).to_have_count(0); expect(row(mom, "Deleted 3 messages")).to_have_count(1)
    mom.locator("[aria-label='Where']").select_option("here"); expect(row(mom, "Deleted 3 messages")).to_have_count(0)
    with mom.expect_download() as dl: mom.click("text=Save as a file")
    check(dl.value.suggested_filename.startswith("staff log ") and dl.value.suggested_filename.endswith(".csv"))
    mom.locator("[aria-label='How long lines are kept']").select_option("730"); mom.wait_for_timeout(400); check(ok(a.get(t["mom"], "/api/admin/staff-log"))["keep_days"] == 730)

    # ---- a server's, and the card behind a name
    server(mom, "Staff log"); expect(mom.locator(".staff-page")).to_contain_text("What staff did in Clubhouse."); check(mom.locator("[aria-label='Where']").count() == 0); shot(mom, "8-server-log")
    row(mom, "Deleted 3 messages").locator(".log-name").click(); q = mom.locator(".staff-person"); expect(q).to_contain_text("Moderator in Clubhouse since"); expect(q).to_contain_text("3 messages deleted"); expect(q).to_contain_text("Tidy the pinned posts"); shot(mom, "9-person", ".staff-person")
    q.locator("text=See every line").click(); expect(q).to_have_count(0); expect(mom.locator("[aria-label='Who']")).to_have_value(i["mo"]); expect(row(mom, "Kicked Riley")).to_have_count(0); check(mom.locator(".settings").count() == 1)
    row(mom, "Deleted 3 messages").locator(".log-name").click(); q.locator("text=Give a duty").click(); expect(w.locator("[aria-label='Who']")).to_have_value(i["mo"]); w.locator("text=Cancel").click()

    # ---- kicking asks for a reason, and doesn't insist
    mom.keyboard.press("Escape"); mom.locator(".guild-btn[title='Clubhouse']").click(); mom.locator(".channel:has-text('general')").first.click()
    if not mom.locator(".member-list").count(): mom.locator("[title*='ember']").first.click()
    mom.locator(".member-list >> text=Cy").first.click(button="right"); mom.locator("text=/^Kick Cy$/").click(); mom.locator(".modal input").fill("spam"); shot(mom, "10-kick-reason", ".modal"); mom.locator(".modal button:text-is('Kick')").click(); expect(mom.locator(".modal")).to_have_count(0)
    l = P.log("mom")["lines"][0]; check(l["text"] == "Kicked Cy" and l["reason"] == "spam", l)

    # ---- a Moderator: the log, no duties to give; a plain member with a duty: only what it needs
    server(mo, "Staff log"); expect(mo.locator(".log-foot")).to_contain_text("You see your own lines and the people below you"); expect(row(mo, "Kicked Riley")).to_have_count(0); check(mo.locator(".settings-nav button:text-is('Staff duties')").count() == 0)
    ok(a.patch(t["mom"], f"/api/guilds/{G}", {"join_mode": "request"})); ok(a.post(t["mom"], f"/api/guilds/{G}/duties", {"kind": "joins", "who": i["pat"], "every": "day", "time": "21:00", "tz": "America/New_York"}))

    # ---- a phone
    phone = dict(viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)
    pat = page(b, "pat", **phone); mine(pat, "My duties"); check(fits(pat, ".settings-body")); row(pat, "Answer people").locator("text=Open").click(); expect(pat.locator(".settings-body h2")).to_have_text("Requests to join"); check(pat.locator(".settings-nav button:text-is('Staff log')").count() == 0)
    ph = page(b, "mom", **phone); mine(ph, "Staff duties"); expect(row(ph, "disk has room")).to_be_visible(); check(fits(ph, ".settings-body")); shot(ph, "11-phone-duties")
    ph.click("text=+ Give a duty"); check(fits(ph, ".duty-modal")); shot(ph, "12-phone-give"); ph.keyboard.press("Escape")
    ph.locator(".settings-nav button:text-is('Staff log')").click(); expect(ph.locator(".log-day").first).to_be_visible(); check(fits(ph, ".settings-body")); shot(ph, "13-phone-log")
    for pg in (mom, mo, jo, pat, ph): check(not pg.errors, pg.errors)
    b.close()
print(f"OK: {c.n_checks} checks")
