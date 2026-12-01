# A stand-in for the Llamble Store, for the Games tests: linking an instance, the catalog,
# free games added with one call, and store-signed packages. Start it with start(port).
import base64, hashlib, io, json, threading, zipfile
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


def add(slug, title, manifest, files, free=True, min_seats=1, seats=1):
    products[slug] = {"title": title, "package": manifest["id"], "version": manifest["version"], "free": free,
                      "min_seats": min_seats, "seats": seats, "bytes": signed_package(manifest, files)}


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
            return self.reply({"items": [{"slug": s, "kind": "game", "title": p["title"], "package": p["package"], "version": p["version"],
                                          "free": p["free"], "price_cents": 0 if p["free"] else 999, "min_seats": p["min_seats"], "seats": p["seats"]} for s, p in products.items()]})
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
            seen_link.update({"id": g("id"), "name": g("name"), "address": g("address")})
            self.send_response(303)
            self.send_header("Location", q["return"][0] + "?" + urlencode({"code": "fake-code", "state": q["state"][0]}))
            self.end_headers(); return
        if u.path == "/api/instance/library":
            return self.reply({"items": []}) if self.authed() else self.reply({"error": "no"}, 401)
        if u.path.startswith("/api/instance/package/"):
            p = products.get(u.path.rsplit("/", 1)[1])
            if not self.authed(): return self.reply({"error": "no"}, 401)
            return self.reply(None, 200, p["bytes"]) if p else self.reply({}, 404)
        self.reply({}, 404)

    def do_POST(self):
        u = urlparse(self.path)
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        if u.path == "/api/link/exchange":
            if body.get("code") != "fake-code": return self.reply({"error": "bad code"}, 404)
            linked["on"] = True
            return self.reply({"instance": "inst1", "token": TOKEN, "account": "boss@example.com", "name": "Town", "key": PUB})
        if not self.authed():
            return self.reply({"error": "This Llamble isn't linked"}, 401)
        if u.path == "/api/instance/get":
            p = products.get(body.get("slug"))
            if not p: return self.reply({"error": "No such game"}, 404)
            if not p["free"]: return self.reply({"error": "This game isn't free: buy it on the store for this Llamble"}, 402)
            return self.reply({"slug": body["slug"], "package": p["package"], "version": p["version"],
                               "license": license("inst-" + body["slug"], p["package"], 0, p["min_seats"], "instance", True)})
        if u.path == "/api/instance/unlink":
            linked["on"] = False
            return self.reply({"ok": True})
        self.reply({}, 404)


def start(port=8188):
    srv = ThreadingHTTPServer(("127.0.0.1", port), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv
