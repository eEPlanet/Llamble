# Help in the app, against the real store: My Settings -> Help, Contact support, the answer in the
# notifications and in the conversation; on a phone too. With "play" as the third argument the
# server runs LLAMBLE_PLAY=1 and the player finds it on the You page. Pictures go to $SHOTS.
# Args: base_url store_binary [play]
# Needs LLAMBLE_STORE_URL=http://127.0.0.1:8188 LLAMBLE_SUPPORT_POLL_S=1 LLAMBLE_WEB_DIR=client/dist LLAMBLE_SKIP_TUTORIAL=1.
import os, sqlite3, subprocess, sys, tempfile, time, requests
from playwright.sync_api import sync_playwright

B, STORE_BIN, PLAY = sys.argv[1], sys.argv[2], "play" in sys.argv[3:]
OUT = os.environ.get("SHOTS", "/tmp/shots"); os.makedirs(OUT, exist_ok=True)
S = "http://127.0.0.1:8188"
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r):
    assert r.status_code == 200, (r.status_code, r.text[:300]); return r.json() if r.text else None

data = tempfile.mkdtemp()
store = subprocess.Popen([STORE_BIN], env=dict(os.environ, STORE_DATA=data, STORE_BIND="127.0.0.1:8188", STORE_PUBLIC_URL=S, RUST_LOG="error"), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
try:
    for _ in range(80):
        try:
            if requests.get(S + "/api/health", timeout=1).text == "ok": break
        except Exception: time.sleep(0.2)
    A = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "display_name": "Bo", "server_name": "Lake House"}))["token"]
    if PLAY:
        ok(requests.put(B + "/api/play/settings", headers=H(A), json={"signups_open": True}))
        A = ok(requests.post(B + "/api/auth/register", json={"username": "wren", "display_name": "Wren", "password": "pass-word-123", "adult": True}))["token"]
    pre = "play-" if PLAY else ""
    with sync_playwright() as p:
        br = p.chromium.launch()
        def page(w, h):
            pg = br.new_context(viewport={"width": w, "height": h}).new_page(); pg.set_default_timeout(8000)
            pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{A}'); localStorage.setItem('llamble.server', '{B}')"); pg.goto(B + "/"); pg.wait_for_timeout(1500)
            return pg
        pg = page(1280, 820)
        if PLAY:
            pg.locator(".play-tab", has_text="You").click()
        else:
            pg.locator(".user-panel-me").click(); pg.get_by_text("🛟 Help").click()
        go = pg.get_by_role("button", name="Contact support"); go.wait_for(); pg.wait_for_timeout(500)
        pg.screenshot(path=f"{OUT}/{pre}help-1.png")
        go.click(); m = pg.locator(".help-modal")
        assert m.get_by_role("button", name="Send").is_disabled()
        m.locator("select").select_option("llamble"); m.locator("input").fill("My friends can't hear me"); m.locator("textarea").fill("I set up voice last night. I hear everyone but nobody hears me.")
        assert m.get_by_role("link", name="use the Help page").get_attribute("href") == S + "/help"
        pg.wait_for_timeout(400); pg.screenshot(path=f"{OUT}/{pre}help-2-write.png")
        m.get_by_role("button", name="Send").click(); m.get_by_text("Waiting for us").wait_for()
        db = sqlite3.connect(os.path.join(data, "store.db"), timeout=10); at = int(time.time()) + 1
        n = db.execute("SELECT id FROM tickets").fetchone()[0]
        db.execute("INSERT INTO ticket_messages (ticket, who, staff_name, text, created) VALUES (?, 'staff', 'Hana', 'Open Settings, then Voice, and check which microphone is picked there.', ?)", (n, at))
        db.execute("UPDATE tickets SET status = 'answered', updated = ?, answered_at = ?", (at, at)); db.commit()
        # the open conversation shows the answer by itself
        m.get_by_text("Open Settings, then Voice").wait_for(); assert "Hana" not in m.inner_text()
        pg.wait_for_timeout(300); pg.screenshot(path=f"{OUT}/{pre}help-3-answered.png")
        m.get_by_role("button", name="Done").click(); pg.locator(".help-row", has_text="Answered").wait_for()
        ph = page(390, 800)
        if PLAY:
            ph.locator(".play-tab", has_text="You").click(); ph.locator(".help-row").click(); ph.locator(".help-msg.support").wait_for()
            assert ph.evaluate("document.documentElement.scrollWidth") <= 390
            ph.wait_for_timeout(400); ph.screenshot(path=f"{OUT}/{pre}help-4-phone.png")
    print("SUPPORT UI OK" + (" (Play)" if PLAY else ""))
finally:
    store.terminate(); store.wait()
