# Apps and saves on the person's device (the SDK's "Where your game or app runs"): an app with
# no server part that you own shows under "Your apps" on the Play page and opens in a sandboxed
# frame with nothing of it on the server; what it saves is there after a reload, only for you;
# Save a backup, Erase and Restore (a wrong file is refused); a game's saves use the same place;
# saves made before linking a Llamble account move to it; Settings -> Games lists them. On
# Llamble Play too (run it with LLAMBLE_PLAY=1). Pictures go to <outdir>.
#   device_apps_ui_test.py <url> <outdir> [an app's folder to use instead of the small one here]
import json, os, sys, tempfile, requests
from playwright.sync_api import sync_playwright
import fake_store

B = sys.argv[1]
OUT = sys.argv[2] if len(sys.argv) > 2 else "/tmp"
H = lambda t: {"Authorization": "Bearer " + t}
def ok(r, code=200):
    assert r.status_code == code, (r.status_code, r.text[:300]); return r.json() if r.text else None

s = ok(requests.post(B + "/api/setup", json={"username": "boss", "password": "master-pass1", "server_name": "Home"}))
A, gid = s["token"], s["guild_id"]
PLAY = bool(ok(requests.get(B + "/api/info")).get("play"))
inv = ok(requests.post(f"{B}/api/guilds/{gid}/invites", headers=H(A), json={"max_uses": 5}))["code"]
reg = lambda n: ok(requests.post(B + "/api/auth/register", json={"invite": inv, "username": n, "password": "pass-word-123", "adult": True}))["token"]
W, X = reg("wren"), reg("xena")
fake_store.start(8188)
link = ok(requests.post(B + "/api/games/admin/link", headers=H(A), json={"server": B}))["url"]
assert "Linked" in requests.get(requests.get(link, allow_redirects=False).headers["location"]).text

def link_account(t, email):
    fake_store.next_account["email"] = email
    url = ok(requests.post(B + "/api/games/account/link", headers=H(t), json={"server": B}))["url"]
    assert "Linked" in requests.get(url).text

HTML = """<!doctype html><title>pad</title><style>body{font:18px sans-serif;padding:20px}</style><p id=o>connecting</p><script>
let n=0;const w={};window.ctx=null;
window.ask=(m)=>new Promise(r=>{m.id='x'+(++n);w[m.id]=r;parent.postMessage(JSON.stringify(m),'*')});
addEventListener('message',async e=>{if(e.source!==parent)return;const m=JSON.parse(e.data);if(m.op==='context'){window.ctx=m;const r=await ask({op:'save_get',key:'pad'});o.textContent=r.found?r.value.text:'empty'}else if(w[m.id])w[m.id](m)});
parent.postMessage(JSON.stringify({op:'hello',protocol:'llamble-app/1'}),'*');
</script>"""
d = tempfile.mkdtemp(); os.makedirs(d + "/client/web"); open(d + "/client/web/index.html", "w").write(HTML)
MAN = {"id": "studio.pad", "kind": "app", "name": "Pad", "version": "1.0.0", "protocol": "llamble-app/1", "rating": "e", "surfaces": ["library"], "permissions": [], "client": {"web": "client/web/index.html"}, "server": "none"}
PAD = {"slug": "pad", "title": "Pad", "tagline": "Write things down.", "package": "studio.pad", "version": "1.0.0", "cover": None, "rating": "e", "kids": False, "manifest": MAN, "dir": d}
SRV = {**PAD, "slug": "srv", "package": "studio.srv", "manifest": {**MAN, "id": "studio.srv", "server": {"builds": {}}}}
fake_store.own_apps["wren@example.com"] = [PAD, SRV]
CAT = {"slug": "little-cat", "title": "Little Cat", "package": "studio.little-cat", "version": "1.0.0", "cover": None,
       "games": [{"id": "cat", "name": "Little Cat", "slots": {"min": 1, "max": 1}, "rating": "e"}]}
fake_store.own_games["wren@example.com"] = [CAT]

assert ok(requests.get(B + "/api/own/apps", headers=H(W))) == {"apps": [], "linked": False, "account": None}
link_account(W, "wren@example.com"); link_account(X, "xena@example.com")
r = ok(requests.get(B + "/api/own/apps", headers=H(W)))
assert [a["slug"] for a in r["apps"]] == ["pad", "srv"] and len(r["account"]) == 32, r
o = ok(requests.post(B + "/api/own/apps/open", headers=H(W), json={"slug": "pad"}))
assert o["url"].startswith("http://127.0.0.1:8188/own/") and o["package"] == "studio.pad", o
bad = requests.post(B + "/api/own/apps/open", headers=H(W), json={"slug": "srv"})
assert bad.status_code == 400 and "instance" in bad.text, bad.text
assert requests.post(B + "/api/own/apps/open", headers=H(X), json={"slug": "pad"}).status_code == 400, "not theirs"
assert requests.get(B + "/api/own/apps").status_code == 401
fake_store.own_apps["wren@example.com"] = [PAD]
print("api: your own apps only, and never one that needs a server")

def go(pg, token):
    pg.goto(B + "/"); pg.evaluate(f"localStorage.setItem('llamble.token', '{token}')"); pg.goto(B + "/"); pg.wait_for_timeout(1500)
    if not PLAY: pg.eval_on_selector(".sidebar .channel:has-text('Play')", "e => e.click()")
    pg.wait_for_selector(".games-library"); pg.wait_for_timeout(700)

def open_pad(pg):
    pg.locator(".device-app", has_text="Pad").get_by_role("button", name="Open", exact=True).click()
    return frame(pg)

def frame(pg):
    for _ in range(100):
        f = next((f for f in pg.frames if "/own/app-pad" in f.url), None)
        try:
            if f and f.evaluate("!!window.ctx && o.textContent !== 'connecting'"): return f
        except Exception: pass
        pg.wait_for_timeout(100)
    raise AssertionError("the app never got its context")
shot = lambda pg, n: (pg.wait_for_timeout(300), pg.screenshot(path=os.path.join(OUT, f"device-apps-{'play-' if PLAY else ''}{n}.png")))

with sync_playwright() as p:
    b = p.chromium.launch()
    c = b.new_context(viewport={"width": 1280, "height": 820}, accept_downloads=True)
    pg = c.new_page(); errs = []; pg.on("pageerror", lambda e: errs.append(str(e)))
    go(pg, W); shot(pg, "library")
    f = open_pad(pg)
    ctx = f.evaluate("window.ctx"); assert ctx["device"] is True and ctx["places"] == [] and ctx["me"]["name"], ctx
    assert f.evaluate("o.textContent") == "empty"
    assert f.evaluate("(()=>{try{localStorage.x=1;return true}catch{return false}})()") is False, "the frame has no storage of its own"
    ask = lambda m, fr=None: (fr or f).evaluate("m => ask(m)", m)
    assert ask({"op": "save_set", "key": "pad", "value": {"text": "milk", "n": [1, None, "é"]}})["ok"]
    assert ask({"op": "save_get", "key": "pad"})["value"] == {"text": "milk", "n": [1, None, "é"]}
    assert ask({"op": "save_get", "key": "none"}) | {"id": 0} == {"op": "saved", "id": 0, "ok": True, "found": False, "value": None}
    assert ask({"op": "save_set", "key": "", "value": 1})["error"]["code"] == "bad_key"
    r = f.evaluate("ask({op:'save_set',key:'big',value:'x'.repeat(2*1024*1024+1)})"); assert r["error"]["code"] == "too_big", r
    # writes and reads at once keep their order; the whole app is limited
    r = f.evaluate("Promise.all([1,2,3].map(i=>ask({op:'save_set',key:'k',value:i})).concat(ask({op:'save_get',key:'k'}))).then(a=>a[3].value)"); assert r == 3, r
    r = f.evaluate("(async()=>{const v='x'.repeat(2*1024*1024-10);for(let i=0;i<30;i++){const a=await ask({op:'save_set',key:'b'+i,value:v});if(!a.ok)return [i,a.error.code]}})()"); assert r[0] == 25 - 1 or r[0] == 25, r; assert r[1] == "full", r
    f.evaluate("(async()=>{for(let i=0;i<30;i++)await ask({op:'save_delete',key:'b'+i})})()")
    ask({"op": "save_delete", "key": "k"})
    assert ask({"op": "save_list"})["keys"] == ["pad"]
    assert ask({"op": "call", "method": "x"})["error"]["code"] == "no_server"
    print("saves: kept, in order, limited; no server to call")
    # there after a reload
    go(pg, W); f = open_pad(pg); assert f.evaluate("o.textContent") == "milk"
    pg.get_by_role("button", name="Saves", exact=True).click(); shot(pg, "open")
    # backup, erase (the app starts again, empty), restore
    with pg.expect_download() as dl: pg.get_by_role("button", name="Save a backup").click()
    bk = os.path.join(OUT, "pad-backup.json"); dl.value.save_as(bk); v = json.load(open(bk))
    assert dl.value.suggested_filename.startswith("Pad backup ") and v["package"] == "studio.pad" and v["items"]["pad"]["text"] == "milk", v
    pg.get_by_role("button", name="Erase", exact=True).click(); pg.locator(".modal").get_by_role("button", name="Erase").click(); pg.wait_for_timeout(1200)
    f = frame(pg); assert f.evaluate("o.textContent") == "empty"
    wrong = os.path.join(OUT, "wrong.json"); json.dump({**v, "package": "studio.other", "name": "Other"}, open(wrong, "w"))
    pg.locator(".device-saves-bar input[type=file]").set_input_files(wrong); pg.wait_for_selector("text=That backup is from Other")
    pg.locator(".device-saves-bar input[type=file]").set_input_files(bk); pg.wait_for_selector("text=Backup restored"); pg.wait_for_timeout(1200)
    f = frame(pg); assert f.evaluate("o.textContent") == "milk"
    # over newer saves: it asks first
    ask({"op": "save_set", "key": "pad", "value": {"text": "newer"}}, f)
    pg.locator(".device-saves-bar input[type=file]").set_input_files(bk); m = pg.locator(".modal"); m.wait_for(); shot(pg, "restore")
    m.get_by_role("button", name="Restore").click(); pg.wait_for_timeout(1200); f = frame(pg); assert f.evaluate("o.textContent") == "milk"
    print("backup, erase, restore: right, and a wrong file is refused")
    # someone else on this browser: nothing of Wren's
    fake_store.own_apps["xena@example.com"] = [PAD]
    go(pg, X); f = open_pad(pg); assert f.evaluate("o.textContent") == "empty"
    # a game's saves go to the same place, and last
    if not PLAY:
        go(pg, W)
        for turn in (1, 2):
            pg.locator(".game-tile", has_text="Little Cat").get_by_role("button", name="Open", exact=True).click()
            pg.locator(".pick-lobby").get_by_role("button", name="Launch game", exact=True).click()
            for _ in range(100):
                g = next((x for x in pg.frames if "/own/tkt-" in x.url), None)
                if g and "start" in g.title(): break
                pg.wait_for_timeout(100)
            r = g.evaluate("""(t) => new Promise(r => { addEventListener('message', e => { const m = JSON.parse(e.data); if (m.op === 'saved') r(m); });
                parent.postMessage(JSON.stringify(t === 1 ? {op:'save_set',id:'a',key:'slot1',value:{level:3}} : {op:'save_get',id:'a',key:'slot1'}), '*'); })""", turn)
            assert r["ok"] and (turn == 1 or r["value"] == {"level": 3}), r
            ok(requests.post(B + "/api/games/call", headers=H(W), json={"package": "studio.little-cat", "msg": {"op": "leave"}}))
            go(pg, W)
        print("games: a save is there the next time")
        # saves from before the account was linked move to it
        assert pg.evaluate("""async () => { const d = await new Promise(r => { const q = indexedDB.open('llamble-saves'); q.onsuccess = () => r(q.result); });
            const me = Object.keys(localStorage).find(k => k.startsWith('llamble.savesOwner.') && k.endsWith('|WID')).slice(19); window.__me = me;
            const t = d.transaction(['items','meta'],'readwrite'); t.objectStore('items').put({owner: me, package:'studio.old', key:'a', json:'1'});
            t.objectStore('meta').put({owner: me, package:'studio.old', name:'Old Game', bytes:1, count:1, updated: Date.now()}); await new Promise(r => t.oncomplete = r); return !!me; }""".replace("WID", ok(requests.get(B + "/api/users/@me", headers=H(W)))["id"]))
        pg.click("[title='User Settings']"); pg.wait_for_timeout(500)
        pg.locator(".settings-nav button", has_text="Games").first.click(); pg.wait_for_selector(".device-save")
        t = " ".join(pg.locator(".device-save").all_inner_texts()); assert all(x in t for x in ("Pad", "Little Cat", "Old Game")), t
        shot(pg, "settings"); print("settings: every save on this device, older ones moved to the account")
    ph = b.new_context(viewport={"width": 412, "height": 900}, is_mobile=True, has_touch=True).new_page()
    go(ph, W); f = open_pad(ph); assert f.evaluate("o.textContent") == "empty", "another device has its own"
    ph.get_by_role("button", name="Saves", exact=True).click(); shot(ph, "phone")
    assert ph.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert not errs, errs
    b.close()
# nothing of the app is on the server
if not PLAY: assert "studio.pad" not in requests.get(B + "/api/apps", headers=H(A)).text
print("PASS device_apps_ui")
