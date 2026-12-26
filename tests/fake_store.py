# A stand-in for the Llamble Store, for the Games tests: linking an instance, the catalog,
# free games added with one call, store-signed packages, and members linking their own
# accounts (their games and seat packs as signed licenses, lending, taking back, unlinking).
# Lends follow the store contract "licenses, lends, seat packs, revokes and add-ons" (v2):
# one lend per (purchase, Llamble), approved by that Llamble, seats a total across Llambles,
# seats asked back (`want`) or revoked until the Llamble releases them; add-ons (`addon_of`).
# Game updates (store contract "game updates"): /api/instance/updates says what's current for
# each package and the store's details; off until a test sets updates_on["on"] (so other
# suites' installs never get "updated" back to the store's build).
# Start it with start(port).
import base64, hashlib, io, json, mimetypes, os, threading, zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlparse
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization

KEY = Ed25519PrivateKey.from_private_bytes(hashlib.sha256(b"fake store").digest())
PUB = base64.b64encode(KEY.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)).decode()
TOKEN = "fake-instance-token"
products = {}  # slug -> {title, package (id), version, free, min_seats, seats, bytes}
linked = {"on": False}
seen_link = {}  # what the last /link carried
owned = {}  # store account (email) -> {purchase: {slug, package, seats, min_seats, kind, instances, addon_of, includes}}
lends = {}  # purchase -> {llamble id: {seats, requested, status, want, state}}
lend_calls = []  # the bodies Llamble sent to lend / take back
decide_calls = []  # the instance's approve / decline calls
release_calls = []  # the instance's releases
revoked = set()  # revoked purchases (gone from the member's list; lends "revoking")
members = {}  # member token -> {member, account}
codes = {}  # one-time code -> member token
next_account = {"email": ""}  # who "signs in" at the next /link/member
own_play_calls = []  # the platform of each /api/member/play
own_apps = {}  # store account -> [{slug, title, package, version, manifest, dir}]: apps with no server part (own.rs), served from `dir`
own_games = {}  # store account (email) -> [{slug, title, package, version, games}] (own.rs: single-player, played from the store)
OWN_GAME_HTML = b"""<!doctype html><title>own</title><script>
var got=[];window.addEventListener('message',function(e){if(e.source!==parent)return;var m=JSON.parse(e.data);got.push(m);document.title=JSON.stringify(got.map(function(x){return x.op}));
if(m.op==='start'&&got.filter(function(x){return x.op==='start'}).length===1){window.__start=m;parent.postMessage(JSON.stringify({op:'game_ended',session:m.session,outcome:{winners:[0]}}),'*')}});
window.__ctx=new URLSearchParams(location.search).get('llamble');parent.postMessage(JSON.stringify({op:'hello'}),'*');
</script><body>own copy</body>""" 
updates_on = {"on": False}
inst_play_calls = []  # the bodies of each /api/instance/play (a Llamble vouching for a player)


def server_part(data):
    """The part of a package a Llamble keeps (store instances.rs ?parts=server): everything but
    files/client/."""
    zin = zipfile.ZipFile(io.BytesIO(data)); out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        for n in zin.namelist():
            if not n.startswith("files/client/"):
                z.writestr(n, zin.read(n))
    return out.getvalue()


def client_builds(client, listing):
    """Each client build (its entry's folder) with its files' hashes, like the store writes."""
    if isinstance(client, str):
        client = {"web": client}
    out = {}
    for plat, entry in (client or {}).items():
        d = entry.rsplit("/", 1)[0] + "/"
        out[plat] = {"entry": entry, "dir": d, "files": {n: v for n, v in listing.items() if n.startswith(d)}}
    return out


def signed_package(manifest, files, key=KEY, builds=True):
    """A .llgame the way the store makes them: manifest + file hashes, signed by the store.
    builds=False: the way the store made them before native builds (no client_builds)."""
    m = dict(manifest)
    m["files"] = {n: {"sha256": hashlib.sha256(d).hexdigest(), "size": len(d)} for n, d in files.items()}
    if builds:
        m["client_builds"] = client_builds(m.get("client"), m["files"])
    m["encrypted"] = False; m["format"] = "llgame/1"; m["signed_by"] = "store"
    mb = json.dumps(m).encode()
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("llamble-game.json", mb)
        z.writestr("llamble-game.sig", key.sign(mb).hex())
        for n, d in files.items():
            z.writestr("files/" + n, d)
    return buf.getvalue()


def license(lid, package, seats=1, min_seats=1, for_="personal", free=False, key=KEY):
    payload = json.dumps({"v": 1, "license": lid, "package": package, "seats": seats, "min_seats": min_seats, "for": for_, "free": free})
    return {"payload": payload, "sig": base64.b64encode(key.sign(payload.encode())).decode(), "key": PUB}


def own(account, slug, lid, seats=1, min_seats=1, kind=None, instances=1, addon_of=None, includes=None, package=None):
    """The store account owns a purchase `lid` (seats > 1: a seat pack) of a product. `kind`:
    "personal", "seats" or "unlimited" (the newer store says which; left out, like an older store).
    `instances`: how many Llambles a pack may be lent to at once (seats are a total across them)."""
    for a in owned.values():  # a purchase belongs to one account
        a.pop(lid, None)
    owned.setdefault(account, {})[lid] = {"slug": slug, "lid": lid, "package": package or products[slug]["package"], "seats": seats, "min_seats": min_seats, "kind": kind,
                                         "instances": instances, "addon_of": addon_of, "includes": includes or []}


def owner_of(lid):
    for acct, items in owned.items():
        if lid in items:
            return acct, items[lid]
    return None, None


def kind_of(o):
    return o.get("kind") or ("seats" if o["seats"] > 1 else "personal")


def lent_total(lid, but=None):
    return sum(l["seats"] if l["status"] == "approved" else (l.get("requested") or 0) for i, l in lends.get(lid, {}).items() if i != but)


def lend_elsewhere(lid, seats, llamble="another-llamble", status="approved"):
    """The owner lent seats of this purchase to another Llamble."""
    lends.setdefault(lid, {})[llamble] = {"seats": seats, "requested": seats, "status": status, "want": None, "state": "lent"}


def ask_back(lid, want, llamble=None):
    """The owner lowers (or takes back: 0) the seats at a Llamble on the store's site: the
    Llamble gives them back once no match uses them (release)."""
    l = lends[lid][llamble or seen_link.get("id")]
    if l["status"] != "approved":
        if want == 0:
            del lends[lid][llamble or seen_link.get("id")]
        else:
            l["requested"] = want
        return
    l["want"] = want
    l["state"] = "returning"


def revoke(lid):
    """Staff revoke a purchase (a refund, a chargeback): gone from the member's list; its lends
    are "revoking" until each Llamble releases them."""
    revoked.add(lid)
    for l in lends.get(lid, {}).values():
        l["state"] = "revoking"
    if not lends.get(lid):
        finish_revoke(lid)


def finish_revoke(lid):
    acct, _ = owner_of(lid)
    if acct:
        owned[acct].pop(lid, None)
    lends.pop(lid, None)


def member_license(lid, slug, package, seats, min_seats, account, member, key=KEY, kind=None, instances=1, addon_of=None, includes=None):
    p = {"v": 1, "license": lid, "product": slug, "package": package, "seats": seats, "min_seats": min_seats, "for": "personal",
         "free": False, "account": account, "instance": seen_link.get("id"), "member": member}
    if kind:
        p.update({"license_kind": kind, "unlimited": kind == "unlimited", "instances": instances, "seats_total": seats if kind == "seats" else None})
    if addon_of:
        p["addon_of"] = addon_of
    if includes:
        p["includes"] = includes
    payload = json.dumps(p)
    return {"payload": payload, "sig": base64.b64encode(key.sign(payload.encode())).decode(), "key": PUB}


def add(slug, title, manifest, files, free=True, min_seats=1, seats=1):
    products[slug] = {"title": title, "package": manifest["id"], "version": manifest["version"], "free": free,
                      "min_seats": min_seats, "seats": seats, "bytes": signed_package(manifest, files), "release": manifest.get("release"),
                      "details": {"title": title, "tagline": "", "description": "", "rating": "t", "genres": [], "cover": None, "pictures": [], "page": None, "addon_of": None},
                      "installable": True}


def publish(slug, manifest, files, release):
    """A new current build for a product (an upload, or a roll back: any version), with its
    release id signed into the package."""
    m = dict(manifest, release=release)
    products[slug].update({"version": m["version"], "release": release, "bytes": signed_package(m, files)})


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def reply(self, obj, code=200, raw=None):
        b = raw if raw is not None else json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/octet-stream" if raw is not None else "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def authed(self):
        return linked["on"] and self.headers.get("Authorization") == "Bearer " + TOKEN

    def do_GET(self):
        u = urlparse(self.path); q = parse_qs(u.query)
        if u.path == "/api/public-key":
            return self.reply({"alg": "ed25519", "key": PUB})
        if u.path == "/api/catalog":
            return self.reply({"items": [{"slug": s, "kind": p.get("kind", "game"), "title": p["title"], "package": p["package"], "version": p["version"],
                                          "free": p["free"], "price_cents": 0 if p["free"] else 999, "min_seats": p["min_seats"], "seats": p["seats"],
                                          "just_for_me": bool(p.get("just_for_me")), "url": f"http://127.0.0.1:8188/p/{s}"} for s, p in products.items()]})
        if u.path == "/link":
            # (the real store asks the person to sign in and press Link first) the instance's
            # identity is checked the way the real store checks it
            from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
            g = lambda k: q.get(k, [""])[0]
            pub = base64.b64decode(g("key"))
            if base64.b32encode(hashlib.sha256(pub).digest()).decode().rstrip("=").lower() != g("id"):
                return self.reply({"error": "ID doesn't match the key"}, 400)
            try:
                Ed25519PublicKey.from_public_bytes(pub).verify(base64.b64decode(g("sig")), f"llamble-link\n{g('id')}\n{g('address')}\n{g('return')}\n{g('state')}".encode())
            except Exception:
                return self.reply({"error": "bad signature"}, 400)
            seen_link.update({"id": g("id"), "name": g("name"), "address": g("address"), "key": g("key")})
            self.send_response(303)
            self.send_header("Location", q["return"][0] + "?" + urlencode({"code": "fake-code", "state": q["state"][0]}))
            self.end_headers(); return
        if u.path == "/link/member":
            # (the real store asks the member to sign in and press Link) signed with the key the
            # Llamble linked with, carrying the member's opaque ID
            from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
            g = lambda k: q.get(k, [""])[0]
            if not linked["on"] or g("id") != seen_link.get("id"):
                return self.reply({"error": "That Llamble isn't linked"}, 400)
            try:
                Ed25519PublicKey.from_public_bytes(base64.b64decode(seen_link["key"])).verify(
                    base64.b64decode(g("sig")), f"llamble-member-link\n{g('id')}\n{g('member')}\n{g('return')}\n{g('state')}".encode())
            except Exception:
                return self.reply({"error": "bad signature"}, 400)
            acct = next_account["email"]
            for t, m in list(members.items()):  # relinking replaces the member's link
                if m["member"] == g("member"):
                    del members[t]
            tok = "member-" + hashlib.sha256((acct + g("member") + g("state")).encode()).hexdigest()[:24]
            members[tok] = {"member": g("member"), "account": acct}
            code = "mcode-" + tok[-12:]
            codes[code] = tok
            self.send_response(303)
            self.send_header("Location", g("return") + "?" + urlencode({"code": code, "state": g("state")}))
            self.end_headers(); return
        if u.path == "/link/signin":
            # signing in to Llamble Play with a store account: like /link/member, but an account
            # that's already a member there gets that member link again (same member ID)
            from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
            g = lambda k: q.get(k, [""])[0]
            if not linked["on"] or g("id") != seen_link.get("id"):
                return self.reply({"error": "That Llamble isn't linked"}, 400)
            try:
                Ed25519PublicKey.from_public_bytes(base64.b64decode(seen_link["key"])).verify(
                    base64.b64decode(g("sig")), f"llamble-play-signin\n{g('id')}\n{g('member')}\n{g('return')}\n{g('state')}".encode())
            except Exception:
                return self.reply({"error": "bad signature"}, 400)
            acct = next_account["email"]
            member = next((m["member"] for m in members.values() if m["account"] == acct), g("member"))
            for t, m in list(members.items()):
                if m["member"] == member:
                    del members[t]
            tok = "member-" + hashlib.sha256((acct + member + g("state")).encode()).hexdigest()[:24]
            members[tok] = {"member": member, "account": acct}
            code = "mcode-" + tok[-12:]
            codes[code] = tok
            self.send_response(303)
            self.send_header("Location", g("return") + "?" + urlencode({"code": code, "state": g("state")}))
            self.end_headers(); return
        if u.path == "/api/member/own":
            m = members.get((self.headers.get("Authorization") or "")[7:])
            if not m or not linked["on"]: return self.reply({"error": "not linked"}, 401)
            return self.reply({"items": own_games.get(m["account"], []), "apps": [{k: v for k, v in a.items() if k not in ("manifest", "dir")} for a in own_apps.get(m["account"], [])],
                               "account": hashlib.sha256(m["account"].encode()).hexdigest()[:32]})
        if u.path.startswith("/own/inst-"):
            # a player's build, on a link their Llamble vouched for: straight from the package
            parts = u.path.split("/", 3)
            slug, plat = parts[2][len("inst-"):].rsplit("~", 1)
            p = products.get(slug)
            if not p or len(parts) < 4: return self.reply({}, 404)
            z = zipfile.ZipFile(io.BytesIO(p["bytes"])); path = parts[3]
            m = json.loads(z.read("llamble-game.json"))
            d = m["client_builds"][plat]["dir"]
            name = path if (plat != "web" and path in ("llamble-game.json", "llamble-game.sig")) else ("files/" + path if path.startswith(d) else None)
            if not name or name not in z.namelist(): return self.reply({}, 404)
            b = z.read(name)
            self.send_response(200); self.send_header("Content-Length", str(len(b))); self.send_header("Access-Control-Allow-Origin", "*")
            self.send_header("Content-Type", "text/html; charset=utf-8" if path.endswith(".html") else "application/octet-stream"); self.end_headers(); self.wfile.write(b); return
        if u.path.startswith("/own/app-"):
            _, _, tkt, path = u.path.split("/", 3)
            a = next((a for l in own_apps.values() for a in l if tkt == "app-" + a["slug"]), None)
            f = os.path.join(a["dir"], path) if a and ".." not in path else ""
            if not os.path.isfile(f): return self.reply({}, 404)
            b = open(f, "rb").read()
            self.send_response(200); self.send_header("Content-Length", str(len(b))); self.send_header("Access-Control-Allow-Origin", "*")
            self.send_header("Content-Type", mimetypes.guess_type(f)[0] or "application/octet-stream"); self.end_headers(); self.wfile.write(b); return
        if u.path.startswith("/own/"):
            parts = u.path.split("/")
            if len(parts) < 4 or not parts[2].startswith("tkt-"): return self.reply({"error": "gone"}, 410)
            b = OWN_GAME_HTML
            self.send_response(200); self.send_header("Content-Type", "text/html; charset=utf-8"); self.send_header("Content-Length", str(len(b)))
            self.send_header("Access-Control-Allow-Origin", "*"); self.end_headers(); self.wfile.write(b); return
        if u.path == "/api/member/licenses":
            m = members.get((self.headers.get("Authorization") or "")[7:])
            if not m or not linked["on"]: return self.reply({"error": "not linked"}, 401)
            here = seen_link.get("id")
            items = []
            for lid, o in owned.get(m["account"], {}).items():
                if lid in revoked:
                    continue  # revoked purchases are never listed
                ls = lends.get(lid, {})
                mine = ls.get(here)
                lent = None
                if mine and mine["status"] == "approved": lent = "here"
                elif mine and mine["status"] == "pending": lent = "pending"
                elif any(i != here for i in ls): lent = "elsewhere"
                k = kind_of(o)
                items.append({"purchase": lid, "slug": o["slug"], "package": o["package"], "kind": k, "instances": o["instances"],
                              "seats_total": o["seats"] if k == "seats" else None, "seats": o["seats"], "min_seats": o["min_seats"],
                              "pack": o["seats"] > 1, "unlimited": k == "unlimited", "lendable": k != "personal",
                              "addon_of": o["addon_of"], "includes": o["includes"], "lent": lent,
                              "lends": [{"llamble": "here" if i == here else "elsewhere", "seats": l["seats"], "status": l["status"], "want": l["want"]} for i, l in ls.items()],
                              "license": member_license(lid, o["slug"], o["package"], o["seats"], o["min_seats"], m["account"], m["member"], kind=o.get("kind"),
                                                        instances=o["instances"], addon_of=o["addon_of"], includes=o["includes"])})
            return self.reply({"account": m["account"], "items": items})
        if u.path == "/api/instance/lends":
            if not self.authed(): return self.reply({"error": "no"}, 401)
            here = seen_link.get("id")
            items = []
            for lid, ls in lends.items():
                l = ls.get(here)
                if not l: continue
                acct, o = owner_of(lid)
                if not o: continue
                member = next((mm["member"] for mm in members.values() if mm["account"] == acct), None)
                k = kind_of(o)
                st = l["state"]
                if l["status"] == "pending": st = "pending"
                elif l["status"] == "declined": st = "declined"
                items.append({"purchase": lid, "slug": o["slug"], "package": o["package"], "addon_of": o["addon_of"], "kind": k, "instances": o["instances"],
                              "seats_total": o["seats"] if k == "seats" else None, "member": member, "status": l["status"],
                              "seats": (None if k == "unlimited" else l["seats"]) if l["status"] == "approved" else 0, "requested": l["requested"], "want": l["want"], "state": st})
            return self.reply({"items": items})
        if u.path == "/api/instance/updates":
            if not self.authed(): return self.reply({"error": "no"}, 401)
            if not updates_on["on"]: return self.reply({}, 404)
            items, unknown = [], []
            for pkg in [x for x in q.get("packages", [""])[0].split(",") if x]:
                slug = next((s for s, p in products.items() if p["package"] == pkg), None)
                if not slug:
                    unknown.append(pkg); continue
                p = products[slug]
                items.append({"package": pkg, "slug": slug, "kind": "game", "channel": "stable", "version": p["version"], "release": p.get("release"),
                              "uploaded": 1, "installable": p.get("installable", True), "published": True, "details": p["details"]})
            return self.reply({"items": items, "unknown": unknown})
        if u.path == "/api/instance/library":
            return self.reply({"items": []}) if self.authed() else self.reply({"error": "no"}, 401)
        if u.path.startswith("/api/instance/package/"):
            p = products.get(u.path.rsplit("/", 1)[1])
            if not self.authed(): return self.reply({"error": "no"}, 401)
            if p and p.get("server_part") and q.get("parts") == ["server"]:
                return self.reply(None, 200, server_part(p["bytes"]))
            return self.reply(None, 200, p["bytes"]) if p else self.reply({}, 404)
        self.reply({}, 404)

    def do_POST(self):
        u = urlparse(self.path)
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        if u.path.startswith("/api/member/") and u.path != "/api/member/exchange":
            m = members.get((self.headers.get("Authorization") or "")[7:])
            if not m or not linked["on"]: return self.reply({"error": "not linked"}, 401)
            here = seen_link.get("id")
            lid = body.get("purchase") or next((p for p, o in owned.get(m["account"], {}).items() if o["slug"] == body.get("slug")), None)
            if u.path == "/api/member/get":
                # "Just for me" (store own.rs get_mine): a free one-player game becomes the member's own copy
                sl = body.get("slug"); p = products.get(sl)
                if not p: return self.reply({"error": "No such game"}, 404)
                if not p.get("just_for_me"): return self.reply({"error": "This game runs a server or referee on a Llamble, so it's added for everyone there"}, 409)
                if not p["free"]: return self.reply({"error": "Buy it on the store page", "url": f"http://127.0.0.1:8188/p/{sl}"}, 402)
                mine = own_games.setdefault(m["account"], [])
                if not any(x["slug"] == sl for x in mine):
                    man = json.loads(zipfile.ZipFile(io.BytesIO(p["bytes"])).read("llamble-game.json"))
                    mine.append({"slug": sl, "title": p["title"], "package": p["package"], "version": p["version"], "cover": None,
                                 "games": [{"id": g["id"], "name": g["name"], "slots": g.get("slots"), "rating": g.get("rating", "e")} for g in man["games"]]})
                return self.reply({"slug": sl, "owned": True})
            if u.path == "/api/member/play" and any(a["slug"] == body.get("slug") for a in own_apps.get(m["account"], [])):
                a = next(a for a in own_apps[m["account"]] if a["slug"] == body["slug"])
                mb = json.dumps({**a["manifest"], "format": "llgame/1", "signed_by": "store"}).encode()
                return self.reply({"platform": "web", "url": f"/own/app-{a['slug']}/client/web/index.html", "version": a["version"], "package": a["package"], "slug": a["slug"],
                                   "manifest": base64.b64encode(mb).decode(), "sig": KEY.sign(mb).hex()})
            if u.path == "/api/member/play":
                g = next((x for x in own_games.get(m["account"], []) if x["slug"] == body.get("slug")), None)
                if not g: return self.reply({"error": "You don't own this game"}, 403)
                t = "tkt-" + hashlib.sha256((m["account"] + g["slug"]).encode()).hexdigest()[:16]
                # the signed manifest, as in the package (own.rs): the Llamble keeps it for your lobby
                mf = {"id": g["package"], "name": g["title"], "version": g["version"], "studio": "Studio", "client": "client/web/index.html",
                      "games": g["games"], "format": "llgame/1", "signed_by": "store"}
                # a desktop build too (own.rs: the play link can be for it, store to PC)
                if g.get("windows"):
                    mf["client"] = {"web": "client/web/index.html", "windows-x64": "client/windows/Game.exe"}
                    mf["client_builds"] = {"web": {"entry": "client/web/index.html", "dir": "client/web/", "files": {}},
                                           "windows-x64": {"entry": "client/windows/Game.exe", "dir": "client/windows/", "files": {}}}
                plat = body.get("platform") or "web"
                if plat != "web" and plat not in mf.get("client_builds", {}):
                    return self.reply({"error": "This game has no build for this computer"}, 404)
                own_play_calls.append(plat)
                mb = json.dumps(mf).encode()
                if plat != "web":
                    e = mf["client_builds"][plat]["entry"]
                    return self.reply({"url": f"/own/{t}-{plat}/{e}", "base": f"/own/{t}-{plat}/", "entry": e, "platform": plat, "version": g["version"], "package": g["package"], "title": g["title"],
                                       "slug": g["slug"], "manifest": base64.b64encode(mb).decode(), "sig": KEY.sign(mb).hex()})
                return self.reply({"platform": "web", "url": f"/own/{t}/client/web/index.html", "base": f"/own/{t}/", "entry": "client/web/index.html", "version": g["version"], "package": g["package"], "title": g["title"],
                                   "slug": g["slug"], "manifest": base64.b64encode(mb).decode(), "sig": KEY.sign(mb).hex()})
            if u.path in ("/api/member/lend", "/api/member/take-back"): lend_calls.append(dict(body))
            if u.path == "/api/member/lend":
                o = owned.get(m["account"], {}).get(lid)
                if not o or lid in revoked: return self.reply({"error": "Not yours"}, 404)
                k = kind_of(o)
                if k == "personal": return self.reply({"error": "That's a copy for one person"}, 400)
                ls = lends.setdefault(lid, {})
                if here not in ls and o["instances"] != "unlimited" and len(ls) >= o["instances"]:
                    return self.reply({"error": "Those seats are lent to another Llamble" if o["instances"] == 1 else f"That pack is lent to {o['instances']} Llambles already"}, 409)
                cur = ls.get(here)
                if k == "unlimited":
                    n = None
                else:
                    free = o["seats"] - lent_total(lid, but=here)
                    n = body.get("seats")
                    if n is None: n = free
                    if n > free or n < 1: return self.reply({"error": f"Only {free} seats of that pack aren't lent elsewhere"}, 409)
                if cur and cur["status"] == "approved":
                    if n is not None and n < cur["seats"]:
                        cur["want"] = n; cur["state"] = "returning"
                    else:
                        cur["seats"] = n; cur["requested"] = n; cur["want"] = None; cur["state"] = "lent"
                    return self.reply({"ok": True, "lent": "here", "seats": cur["seats"], "purchase": lid, "kind": k})
                ls[here] = {"seats": 0, "requested": n, "status": "pending", "want": None, "state": "pending"}
                return self.reply({"ok": True, "lent": "pending", "seats": n, "purchase": lid, "kind": k})
            if u.path == "/api/member/take-back":
                lends.get(lid, {}).pop(here, None)
                if lid in revoked and not lends.get(lid): finish_revoke(lid)
                return self.reply({"ok": True, "lent": None})
            if u.path == "/api/member/unlink":
                for p in owned.get(m["account"], {}):
                    lends.get(p, {}).pop(seen_link.get("id"), None)
                members.pop((self.headers.get("Authorization") or "")[7:], None)
                return self.reply({"ok": True})
            return self.reply({}, 404)
        if u.path == "/api/link/exchange":
            if body.get("code") != "fake-code": return self.reply({"error": "bad code"}, 404)
            linked["on"] = True
            return self.reply({"instance": "inst1", "token": TOKEN, "account": "boss@example.com", "name": "Town", "key": PUB})
        if not self.authed():
            return self.reply({"error": "This Llamble isn't linked"}, 401)
        if u.path == "/api/member/exchange":
            tok = codes.pop(body.get("code"), None)
            if not tok or tok not in members: return self.reply({"error": "That code is used up or too old"}, 404)
            return self.reply({"token": tok, "member": members[tok]["member"], "account": members[tok]["account"]})
        if u.path == "/api/instance/play":
            if not self.authed(): return self.reply({"error": "no"}, 401)
            inst_play_calls.append(dict(body))
            slug = next((sl for sl, p in products.items() if p["package"] == body.get("package")), None)
            if not slug: return self.reply({"error": "No such game"}, 404)
            p = products[slug]
            if body.get("version") and body["version"] != p["version"]:
                return self.reply({"error": "That version of the game is no longer on the store: update it on this Llamble"}, 409)
            m = json.loads(zipfile.ZipFile(io.BytesIO(p["bytes"])).read("llamble-game.json"))
            plat = body.get("platform") or "web"
            b = m.get("client_builds", {}).get(plat)
            if not b: return self.reply({"error": "This game has no build for this computer"}, 404)
            base = f"/own/inst-{slug}~{plat}/"
            size = sum(v["size"] for n, v in m["files"].items() if n.startswith(b["dir"]))
            return self.reply({"url": base + b["entry"], "base": base, "entry": b["entry"], "platform": plat, "version": p["version"], "package": p["package"], "size": size})
        if u.path == "/api/instance/get":
            p = products.get(body.get("slug"))
            if not p: return self.reply({"error": "No such game"}, 404)
            if not p["free"]:
                if any(any(o["slug"] == body["slug"] for o in owned.get(m["account"], {}).values()) for m in members.values()):
                    return self.reply({"slug": body["slug"], "package": p["package"], "version": p["version"], "owned": False, "members": True})
                return self.reply({"error": "This game isn't free. People here who own it link their Llamble account on this Llamble, then it can be added."}, 402)
            return self.reply({"slug": body["slug"], "package": p["package"], "version": p["version"],
                               "license": license("inst-" + body["slug"], p["package"], 0, p["min_seats"], "instance", True)})
        if u.path == "/api/instance/lends/decide":
            decide_calls.append(dict(body))
            l = lends.get(body.get("purchase"), {}).get(seen_link.get("id"))
            if not l: return self.reply({"error": "That isn't lent here"}, 404)
            if body.get("approve"):
                l["status"] = "approved"; l["seats"] = l["requested"]; l["state"] = "lent"
            else:
                l["status"] = "declined"; l["state"] = "declined"
            return self.reply({"ok": True, "status": l["status"]})
        if u.path == "/api/instance/lends/release":
            release_calls.append(dict(body))
            lid = body.get("purchase"); here = seen_link.get("id")
            l = lends.get(lid, {}).get(here)
            if not l or not (l["want"] is not None or l["state"] == "revoking"): return self.reply({"error": "Nothing was asked back"}, 409)
            if l["state"] == "revoking" or l["want"] == 0:
                del lends[lid][here]
                seats = 0
            else:
                l["seats"] = l["want"]; l["requested"] = l["want"]; l["want"] = None; l["state"] = "lent"
                seats = l["seats"]
            done = lid in revoked and not lends.get(lid)
            if done: finish_revoke(lid)
            return self.reply({"ok": True, "purchase": lid, "seats": seats, "revoked": done})
        if u.path == "/api/instance/unlink":
            linked["on"] = False
            return self.reply({"ok": True})
        self.reply({}, 404)


def start(port=8188):
    srv = ThreadingHTTPServer(("127.0.0.1", port), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv
