// Tests for the native game helpers (plain Node, no Electron, no display):
//   node --test electron/nativegame.test.cjs
const test = require("node:test");
const assert = require("node:assert");
const crypto = require("crypto");
const fs = require("fs");
const http = require("http");
const os = require("os");
const path = require("path");
const ng = require("./nativegame.cjs");
const x11 = require("./x11.cjs");

const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");

test("this computer's build name", () => {
  assert.equal(ng.platformKey("win32", "x64"), "windows-x64");
  assert.equal(ng.platformKey("darwin", "arm64"), "macos");
  assert.equal(ng.platformKey("darwin", "x64"), "macos");
  assert.equal(ng.platformKey("linux", "x64"), "linux-x64");
  assert.equal(ng.platformKey("linux", "arm64"), null);
  assert.equal(ng.platformKey("win32", "ia32"), null);
});

test("window handles become --wid numbers", () => {
  const b8 = Buffer.alloc(8);
  b8.writeBigUInt64LE(0x1234567890n);
  assert.equal(ng.windowId(b8), String(0x1234567890));
  const b4 = Buffer.alloc(4);
  b4.writeUInt32LE(2097154);
  assert.equal(ng.windowId(b4), "2097154");
  assert.equal(ng.windowId(Buffer.alloc(0)), null);
});

test("launch arguments", () => {
  const ctx = { game: "chess", lobby: "L1", intro_seen: 1 };
  const sess = (a) => JSON.parse(Buffer.from(a[a.length - 1].slice("--llamble-session=".length), "base64").toString());
  const rect = { x: 10.4, y: 20, w: 800, h: 600 };
  let a = ng.launchArgs({ ctx, platform: "windows-x64", wid: "123", rect });
  assert.deepEqual(a.slice(0, -1), ["--wid", "123", "--position", "10,20", "--resolution", "800x600", "--"]);
  assert.deepEqual(sess(a), ctx);
  a = ng.launchArgs({ ctx, platform: "linux-x64", wid: "99" });
  assert.deepEqual(a.slice(0, -1), ["--wid", "99", "--display-driver", "x11", "--"]);
  a = ng.launchArgs({ ctx, platform: "linux-x64", wid: "99", fullscreen: true, rect });
  assert.deepEqual(a.slice(0, -1), ["--fullscreen", "--"], "full screen: no --wid, no placement");
  a = ng.launchArgs({ ctx, platform: "macos", wid: "99", rect });
  assert.ok(!a.includes("--wid"), "no embedding on macOS");
  assert.ok(a.includes("--position"));
  assert.ok(a[a.length - 1].startsWith("--llamble-session=") && a[a.length - 2] === "--");
});

test("stdout lines and the bridge", () => {
  const sp = new ng.LineSplitter();
  assert.deepEqual(sp.push('LLAMBLE:{"op":"hel'), []);
  assert.deepEqual(sp.push('lo"}\r\nGodot Engine v4.7\nLLAMBLE:{"op":"ready","on":true}\n'), ['LLAMBLE:{"op":"hello"}', "Godot Engine v4.7", 'LLAMBLE:{"op":"ready","on":true}']);
  assert.deepEqual(ng.parseBridgeLine('LLAMBLE:{"op":"hello","protocol":"llamble-lobby/1"}'), { op: "hello", protocol: "llamble-lobby/1" });
  assert.equal(ng.parseBridgeLine("Godot Engine v4.7"), null);
  assert.equal(ng.parseBridgeLine("LLAMBLE:{not json"), null);
  assert.equal(ng.parseBridgeLine('LLAMBLE:[{"op":"x"}]'), null);
  assert.equal(ng.parseBridgeLine('LLAMBLE:{"no":"op"}'), null);
  assert.equal(ng.parseBridgeLine(' LLAMBLE:{"op":"x"}'), null, "only lines that start with it");
  const small = new ng.LineSplitter(10);
  small.push("x".repeat(50));
  assert.deepEqual(small.push("y\n"), ["y"], "a line that never ends is dropped");
  assert.equal(ng.stdinLine({ op: "chat", text: "a\nb" }), '{"op":"chat","text":"a\\nb"}\n');
});

function storeKey() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  return { hex: raw.toString("hex"), sign: (b) => crypto.sign(null, b, privateKey).toString("hex") };
}

test("the store's signature", () => {
  const k = storeKey();
  const m = Buffer.from('{"id":"x"}');
  const sig = k.sign(m);
  assert.ok(ng.verifySignature(m, sig, k.hex));
  assert.ok(ng.verifySignature(m, sig, Buffer.from(k.hex, "hex").toString("base64")), "base64 keys too");
  assert.ok(!ng.verifySignature(Buffer.from('{"id":"y"}'), sig, k.hex));
  assert.ok(!ng.verifySignature(m, sig, storeKey().hex), "another key");
  assert.ok(!ng.verifySignature(m, "zz", k.hex));
});

function pkg(files, builds) {
  const listing = Object.fromEntries(Object.entries(files).map(([n, d]) => [n, { sha256: sha(d), size: d.length }]));
  const client_builds = {};
  for (const [p, entry] of Object.entries(builds)) {
    const dir = entry.slice(0, entry.lastIndexOf("/") + 1);
    client_builds[p] = { entry, dir, files: Object.fromEntries(Object.entries(listing).filter(([n]) => n.startsWith(dir))) };
  }
  return { id: "test.native", version: "1.0.0", files: listing, client_builds };
}

const FILES = {
  "client/web/index.html": Buffer.from("<html>"),
  "client/linux/native": crypto.randomBytes(70000),
  "client/linux/native.pck": crypto.randomBytes(30000),
  "client/windows/N.exe": crypto.randomBytes(1000),
  "server/linux/ref": Buffer.from("#!/bin/sh"),
};
const BUILDS = { web: "client/web/index.html", "linux-x64": "client/linux/native", "windows-x64": "client/windows/N.exe" };

test("a platform's build from the signed manifest", () => {
  const m = pkg(FILES, BUILDS);
  const b = ng.buildFiles(m, "linux-x64");
  assert.equal(b.entry, "client/linux/native");
  assert.deepEqual(b.files.map((f) => f.path).sort(), ["client/linux/native", "client/linux/native.pck"]);
  assert.throws(() => ng.buildFiles(m, "macos"), /no build/);
  assert.throws(() => ng.buildFiles({ files: m.files }, "linux-x64"), /no build/, "a package from before native builds");
  const bad = JSON.parse(JSON.stringify(m));
  bad.client_builds["linux-x64"].files["client/linux/../../evil"] = { sha256: sha(Buffer.from("x")), size: 1 };
  assert.throws(() => ng.buildFiles(bad, "linux-x64"), /isn't valid/);
  const out = JSON.parse(JSON.stringify(m));
  out.client_builds["linux-x64"].files["server/linux/ref"] = m.files["server/linux/ref"];
  assert.throws(() => ng.buildFiles(out, "linux-x64"), /isn't valid/, "only its own folder");
  const disagree = JSON.parse(JSON.stringify(m));
  disagree.client_builds["linux-x64"].files["client/linux/native"].sha256 = sha(Buffer.from("other"));
  assert.throws(() => ng.buildFiles(disagree, "linux-x64"), /isn't valid/, "hashes must agree with the package's list");
});

/** A stand-in Llamble server: the store key, the signed manifest and the build's files. */
function server({ files, manifest, sign, key, tamper = {}, base = "/games/play/tok.abc/" }) {
  const mb = Buffer.from(JSON.stringify(manifest));
  const sig = sign(mb);
  const hits = [];
  const srv = http.createServer((req, res) => {
    hits.push(req.url);
    if (req.url === "/api/games/store-key") return res.end(JSON.stringify({ key }));
    if (!req.url.startsWith(base)) return res.writeHead(404).end();
    const p = decodeURIComponent(req.url.slice(base.length));
    if (p === "llamble-game.json") return res.end(mb);
    if (p === "llamble-game.sig") return res.end(sig);
    const d = tamper[p] || files[p];
    if (!d) return res.writeHead(404).end();
    res.end(d);
  });
  return new Promise((r) => srv.listen(0, "127.0.0.1", () => r({ srv, hits, base, url: `http://127.0.0.1:${srv.address().port}` })));
}

test("prepare: download, check, cache, and never keep what doesn't match", async () => {
  const k = storeKey();
  process.env.LLAMBLE_TRUST_STORE_KEY = k.hex; // this test's own "Store"
  const m = pkg(FILES, BUILDS);
  const cacheRoot = fs.mkdtempSync(path.join(os.tmpdir(), "ng-"));
  const s = await server({ files: FILES, manifest: m, sign: k.sign, key: k.hex });
  const o = { server: s.url, base: s.base, pkg: "test.native", version: "1.0.0", platform: "linux-x64", cacheRoot };
  try {
    let progress = 0;
    const r = await ng.prepare({ ...o, onProgress: (d) => (progress = d) });
    assert.equal(progress, 100000);
    assert.deepEqual(fs.readFileSync(r.entry), FILES["client/linux/native"]);
    assert.ok(!s.hits.some((h) => h.includes("windows") || h.includes("web/") || h.includes("server/")), "only its own platform's files: " + s.hits);
    // cached: nothing downloaded again
    s.hits.length = 0;
    await ng.prepare(o);
    assert.ok(!s.hits.some((h) => h.includes("client/")), "from the cache: " + s.hits);
    // a cached file changed on disk: fetched again and checked
    fs.writeFileSync(path.join(r.dir, "client", "linux", "native.pck"), "changed");
    s.hits.length = 0;
    await ng.prepare(o);
    assert.deepEqual(s.hits.filter((h) => h.includes("client/")), [s.base + "client/linux/native.pck"]);
    assert.deepEqual(fs.readFileSync(path.join(r.dir, "client", "linux", "native.pck")), FILES["client/linux/native.pck"]);
    // other versions are cleared once a version is ready
    const old = ng.cacheDir(cacheRoot, s.url, "test.native", "0.9.0", "linux-x64");
    fs.mkdirSync(old, { recursive: true });
    await ng.pruneVersions(r.dir);
    assert.ok(!fs.existsSync(path.dirname(old)) && fs.existsSync(r.dir));
  } finally {
    s.srv.close();
  }

  // the server sends a different file than the package lists: refused, nothing kept
  const cache2 = fs.mkdtempSync(path.join(os.tmpdir(), "ng-"));
  const t = await server({ files: FILES, manifest: m, sign: k.sign, key: k.hex, tamper: { "client/linux/native.pck": crypto.randomBytes(30000) } });
  try {
    await assert.rejects(ng.prepare({ ...o, server: t.url, base: t.base, cacheRoot: cache2 }), /doesn't match/);
    const d = ng.cacheDir(cache2, t.url, "test.native", "1.0.0", "linux-x64");
    assert.ok(!fs.existsSync(path.join(d, "client", "linux", "native.pck")) && !fs.existsSync(path.join(d, "client", "linux", "native.pck.part")));
    // bigger than the list says: stopped
    t.srv.close();
  } finally {
    t.srv.close();
  }
  const big = await server({ files: FILES, manifest: m, sign: k.sign, key: k.hex, tamper: { "client/linux/native": crypto.randomBytes(90000) } });
  try {
    await assert.rejects(ng.prepare({ ...o, server: big.url, base: big.base, cacheRoot: fs.mkdtempSync(path.join(os.tmpdir(), "ng-")) }), /bigger|doesn't match/);
  } finally {
    big.srv.close();
  }

  // a manifest the store didn't sign
  const forged = await server({ files: FILES, manifest: m, sign: storeKey().sign, key: k.hex });
  try {
    await assert.rejects(ng.prepare({ ...o, server: forged.url, base: forged.base }), /isn't signed/);
  } finally {
    forged.srv.close();
  }
  // H1: a server that signs with its own key and says that's the store's key isn't believed
  const own = storeKey();
  const liar = await server({ files: FILES, manifest: m, sign: own.sign, key: own.hex });
  try {
    await assert.rejects(ng.prepare({ ...o, server: liar.url, base: liar.base }), /isn't signed/);
    assert.ok(!liar.hits.includes("/api/games/store-key"), "the app doesn't even ask the server for a key");
  } finally {
    liar.srv.close();
  }
  // a signed manifest for another version (or package) than the one asked for
  const other = await server({ files: FILES, manifest: { ...m, version: "2.0.0" }, sign: k.sign, key: k.hex });
  try {
    await assert.rejects(ng.prepare({ ...o, server: other.url, base: other.base }), /different game/);
  } finally {
    other.srv.close();
  }
  await assert.rejects(ng.prepare({ ...o, server: "file:///etc" }), /bad server/);
  await assert.rejects(ng.prepare({ ...o, base: "/api/../x/" }), /bad game address/);
  // your own copy: the Llamble Store's /own/<ticket>/ (store to PC), checked the same way
  const store = await server({ files: FILES, manifest: m, sign: k.sign, key: k.hex, base: "/own/eyJ1.0a1b2c/" });
  try {
    const r = await ng.prepare({ ...o, server: store.url, base: store.base, cacheRoot: fs.mkdtempSync(path.join(os.tmpdir(), "ng-")) });
    assert.ok(fs.existsSync(r.entry));
  } finally {
    store.srv.close();
  }
  await assert.rejects(ng.prepare({ ...o, base: "/own/../games/" }), /bad game address/);
});

test("the game area message", () => {
  assert.deepEqual(ng.areaMessage({ x: 10, y: 40, w: 800.4, h: 450, shown: true }, 1.5), { op: "area", x: 15, y: 60, w: 1201, h: 675, scale: 1.5, shown: true });
  assert.equal(ng.areaMessage({ x: 0, y: 0, w: 1, h: 1, shown: false }, 1).shown, false);
});

test("macOS: the executable inside the .app", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ng-mac-"));
  fs.mkdirSync(path.join(root, "Chess.app", "Contents", "MacOS"), { recursive: true });
  fs.writeFileSync(path.join(root, "Chess.app", "Contents", "Info.plist"), "<plist><dict><key>CFBundleExecutable</key>\n<string>Chess Game</string></dict></plist>");
  assert.equal(await ng.macExecutable(root), path.join(root, "Chess.app", "Contents", "MacOS", "Chess Game"));
  fs.writeFileSync(path.join(root, "Chess.app", "Contents", "Info.plist"), "<key>CFBundleExecutable</key><string>../../../evil</string>");
  await assert.rejects(ng.macExecutable(root), /isn't valid/);
});

test("X11: display names, the Xauthority cookie and the requests", () => {
  assert.deepEqual(x11.parseDisplay(":99"), { host: "", number: "99" });
  assert.deepEqual(x11.parseDisplay(":0.0"), { host: "", number: "0" });
  assert.deepEqual(x11.parseDisplay("localhost:10.0"), { host: "localhost", number: "10" });
  assert.equal(x11.parseDisplay("wayland-0"), null);
  const entry = (family, addr, num, name, data) => {
    const s = (b) => Buffer.concat([Buffer.from([b.length >> 8, b.length & 255]), b]);
    return Buffer.concat([Buffer.from([family >> 8, family & 255]), s(Buffer.from(addr)), s(Buffer.from(num)), s(Buffer.from(name)), s(data)]);
  };
  const cookie = crypto.randomBytes(16);
  const file = Buffer.concat([entry(256, "box", "5", "MIT-MAGIC-COOKIE-1", crypto.randomBytes(16)), entry(256, "box", "99", "MIT-MAGIC-COOKIE-1", cookie)]);
  const entries = x11.parseXauth(file);
  assert.equal(entries.length, 2);
  assert.deepEqual(x11.pickCookie(entries, "99", "box").data, cookie);
  assert.equal(x11.pickCookie(entries, "7", "box"), null);
  const setup = x11.setupRequest({ data: cookie });
  assert.equal(setup.length, 12 + 20 + 16);
  assert.equal(setup.toString("latin1", 0, 1), "l");
  assert.equal(setup.readUInt16LE(2), 11);
  const c = x11.configureRequest(0x200002, 15, 60, 800, 600);
  assert.deepEqual([c[0], c.readUInt16LE(2), c.readUInt32LE(4), c.readUInt16LE(8), c.readInt32LE(12), c.readInt32LE(16), c.readUInt32LE(20), c.readUInt32LE(24)], [12, 7, 0x200002, 15, 15, 60, 800, 600]);
  assert.deepEqual([...x11.mapRequest(5, true)], [8, 0, 2, 0, 5, 0, 0, 0]);
  assert.equal(x11.mapRequest(5, false)[0], 10);
});

test("binary real-time frames share the pipes as LLRT lines", () => {
  // from the game: version 1, reliable, stream 3, from 255, seq 7, then the payload
  const frame = Buffer.concat([Buffer.from([1, 1, 3, 255]), Buffer.from([7, 0, 0, 0]), Buffer.from("hi")]);
  const f = ng.parseRtLine("LLRT:" + frame.toString("base64") + "\r");
  assert.equal(f.reliable, true);
  assert.equal(f.stream, 3);
  assert.equal(f.seq, 7);
  assert.equal(Buffer.from(f.payload).toString(), "hi");
  assert.equal(f.events, false);
  // flags bit 2: the input carries one-shot events (a click): never replaced on the way
  const ev = ng.parseRtLine("LLRT:" + Buffer.concat([Buffer.from([1, 4, 0, 255, 9, 0, 0, 0]), Buffer.from("c")]).toString("base64"));
  assert.equal(ev.events, true);
  assert.equal(ev.reliable, false);
  // not frames: lobby lines, a wrong version, a stream past 15, too short, too big
  assert.equal(ng.parseRtLine('LLAMBLE:{"op":"hello"}'), null);
  assert.equal(ng.parseRtLine("LLRT:" + Buffer.from([2, 0, 0, 255, 0, 0, 0, 0]).toString("base64")), null);
  assert.equal(ng.parseRtLine("LLRT:" + Buffer.from([1, 0, 16, 255, 0, 0, 0, 0]).toString("base64")), null);
  assert.equal(ng.parseRtLine("LLRT:AAEC"), null);
  assert.equal(ng.parseRtLine("LLRT:" + Buffer.concat([Buffer.from([1, 0, 0, 255, 0, 0, 0, 0]), Buffer.alloc(1201)]).toString("base64")), null);
  assert.equal(ng.parseBridgeLine("LLRT:AAEC"), null, "an LLRT line is never a lobby message");
  // to the game: a full snap on stream 2 from the server, tick 513
  const line = ng.rtLine({ rt: new Uint8Array([9, 8, 7]).buffer, stream: 2, reliable: false, full: true, tick: 513 });
  assert.ok(line.startsWith("LLRT:") && line.endsWith("\n"));
  const b = Buffer.from(line.slice(5).trim(), "base64");
  assert.deepEqual([...b.subarray(0, 4)], [1, 2, 2, 255]);
  assert.equal(b.readUInt32LE(4), 513);
  assert.deepEqual([...b.subarray(8)], [9, 8, 7]);
  // a message from slot 4, reliable
  const m = Buffer.from(ng.rtLine({ rt: Buffer.from("x"), stream: 0, reliable: true, from: 4 }).slice(5).trim(), "base64");
  assert.deepEqual([...m.subarray(0, 4)], [1, 1, 0, 4]);
  // a round trip through the line splitter (both kinds of line, one ordered stream)
  const sp = new ng.LineSplitter();
  const lines = sp.push(Buffer.from('LLAMBLE:{"op":"hello"}\n' + "LLRT:" + frame.toString("base64") + "\n"));
  assert.equal(ng.parseBridgeLine(lines[0]).op, "hello");
  assert.equal(ng.parseRtLine(lines[1]).seq, 7);
});

test("a game update starts a fresh copy: the same version signed again, and no old files left", async () => {
  const k = storeKey();
  process.env.LLAMBLE_TRUST_STORE_KEY = k.hex;
  const m1 = { ...pkg(FILES, BUILDS), release: "r1" };
  const a = await server({ files: FILES, manifest: m1, sign: k.sign, key: k.hex });
  const cacheRoot = fs.mkdtempSync(path.join(os.tmpdir(), "ng-"));
  try {
    const o = { server: a.url, base: a.base, pkg: "test.native", version: "1.0.0", platform: "linux-x64", cacheRoot };
    const r = await ng.prepare(o);
    // a file an older build left behind goes on the next check
    fs.writeFileSync(path.join(r.dir, "client", "linux", "old.pck"), "stale");
    a.hits.length = 0;
    await ng.prepare(o);
    assert.ok(!fs.existsSync(path.join(r.dir, "client", "linux", "old.pck")), "files the build doesn't list are removed");
    assert.ok(!a.hits.some((h) => h.includes("client/")), "the rest still from the cache");
  } finally {
    a.srv.close();
  }
  // the store rolls back: the same version, signed again (a new release) with other files
  const files2 = { ...FILES, "client/linux/native.pck": crypto.randomBytes(500) };
  const m2 = { ...pkg(files2, BUILDS), release: "r2" };
  const b = await server({ files: files2, manifest: m2, sign: k.sign, key: k.hex });
  try {
    // (the same cache the first server's copy is in)
    const oldDir = ng.cacheDir(cacheRoot, a.url, "test.native", "1.0.0", "linux-x64");
    const dir = ng.cacheDir(cacheRoot, b.url, "test.native", "1.0.0", "linux-x64");
    fs.mkdirSync(path.dirname(dir), { recursive: true });
    fs.cpSync(oldDir, dir, { recursive: true });
    fs.copyFileSync(oldDir + ".build", dir + ".build");
    fs.writeFileSync(path.join(dir, "client", "linux", "gone.txt"), "from the old build");
    const r = await ng.prepare({ server: b.url, base: b.base, pkg: "test.native", version: "1.0.0", platform: "linux-x64", cacheRoot });
    assert.deepEqual(b.hits.filter((h) => h.includes("client/")).sort(), [b.base + "client/linux/native", b.base + "client/linux/native.pck"], "a fresh copy for the new build");
    assert.deepEqual(fs.readFileSync(path.join(r.dir, "client", "linux", "native.pck")), files2["client/linux/native.pck"]);
    assert.ok(!fs.existsSync(path.join(dir, "client", "linux", "gone.txt")));
    assert.equal(fs.readFileSync(dir + ".build", "utf8"), crypto.createHash("sha256").update(Buffer.from(JSON.stringify(m2))).digest("hex"));
  } finally {
    b.srv.close();
  }
});

test("the Store key is built into the app", () => {
  const { STORE_KEYS } = require("./storekey.cjs");
  assert.ok(STORE_KEYS.length >= 1);
  for (const k of STORE_KEYS) assert.equal(Buffer.from(k, "base64").length, 32, "a 32-byte Ed25519 public key, base64");
});

test("Installed games: what's kept on this computer, with its size; Uninstall removes every copy", async () => {
  const k = storeKey();
  process.env.LLAMBLE_TRUST_STORE_KEY = k.hex;
  const a = await server({ files: FILES, manifest: pkg(FILES, BUILDS), sign: k.sign, key: k.hex });
  const cacheRoot = fs.mkdtempSync(path.join(os.tmpdir(), "ng-"));
  try {
    assert.deepEqual(await ng.installedBuilds(cacheRoot), []);
    const r = await ng.prepare({ server: a.url, base: a.base, pkg: "test.native", version: "1.0.0", platform: "linux-x64", name: "Native Test", cacheRoot });
    const want = Object.entries(FILES).filter(([n]) => n.startsWith("client/linux/")).reduce((t, [, b]) => t + b.length, 0);
    const got = await ng.installedBuilds(cacheRoot);
    assert.equal(got.length, 1);
    assert.equal(got[0].package, "test.native");
    assert.equal(got[0].name, "Native Test");
    assert.equal(got[0].version, "1.0.0");
    assert.equal(got[0].size, want);
    // a save the game wrote somewhere else is never touched (it isn't in this folder)
    const saves = fs.mkdtempSync(path.join(os.tmpdir(), "saves-"));
    fs.writeFileSync(path.join(saves, "slot1.sav"), "progress");
    assert.equal(await ng.removeBuilds(cacheRoot, "test.native"), 1);
    assert.ok(!fs.existsSync(r.dir));
    assert.deepEqual(await ng.installedBuilds(cacheRoot), []);
    assert.ok(fs.existsSync(path.join(saves, "slot1.sav")));
    assert.equal(await ng.removeBuilds(cacheRoot, "../.."), 0, "never outside the folder");
    assert.ok(fs.existsSync(cacheRoot));
  } finally {
    a.srv.close();
  }
});
