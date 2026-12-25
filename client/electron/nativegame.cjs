// Native game builds (the desktop app). When a game package has a build for this computer
// (windows-x64, macos, linux-x64), the app runs it instead of the web build, with no prompt:
//
//   1. It downloads only its own platform's build, from its own Llamble server, with the
//      address the server signed for this platform (the token in the path).
//   2. It checks the store's signature on the package's manifest (with the store's key, from
//      the same server), that the manifest is for this package and version, and every file of
//      the build against the manifest's SHA-256 hashes. Files are cached per package version
//      and checked again before every launch. Nothing that doesn't match ever runs. A cached
//      copy remembers which signed manifest it was made from: a game update (a new version, or
//      the same version signed again, like a roll back) starts a fresh copy, so no file of an
//      older build is left beside the new one.
//   3. It starts the game with --llamble-session=<base64 JSON> (after "--", where Godot keeps
//      the game's own arguments; the JSON's "display" says how: "window", "own" or
//      "fullscreen"). In the window (the default): --wid <the Llamble window's
//      handle> (and on Linux --display-driver x11), and the app places the game's window over
//      its game area. "Start games full screen": --fullscreen and no --wid. On macOS there's
//      no embedding: the game keeps its own window and places it over the game area itself.
//   4. The bridge: stdout lines starting "LLAMBLE:" carry the same JSON the web frame posts;
//      stdin gets the same JSON lines the frame receives. The renderer runs both through one
//      code path (gamehub.ts). {op: "area"} tells the game where the game area is.
//
// Everything in the first half of this file is plain Node (no Electron) so it can be tested
// with `node --test electron/nativegame.test.cjs`.
const crypto = require("crypto");
const fs = require("fs");
const fsp = fs.promises;
const path = require("path");

// ---------------------------------------------------------------- plain helpers

/** This computer's build name, or null when there's no native build for it. */
function platformKey(platform = process.platform, arch = process.arch) {
  if (platform === "win32" && arch === "x64") return "windows-x64";
  if (platform === "darwin") return "macos"; // one universal .app
  if (platform === "linux" && arch === "x64") return "linux-x64";
  return null;
}

/** BrowserWindow.getNativeWindowHandle() as the number Godot's --wid takes (HWND, X11 window id). */
function windowId(buf) {
  if (!buf || !buf.length) return null;
  if (buf.length >= 8) return buf.readBigUInt64LE(0).toString();
  return String(buf.readUInt32LE(0));
}

/** The session argument: base64 of the JSON {game, lobby?, intro_seen?, intro_off?, watch?}. */
function sessionArg(ctx) {
  return "--llamble-session=" + Buffer.from(JSON.stringify(ctx || {}), "utf8").toString("base64");
}

/**
 * The game's command line.
 *   ctx         the session (see sessionArg)
 *   platform    windows-x64 | macos | linux-x64
 *   wid         the Llamble window's handle (in the window)
 *   fullscreen  "Start games full screen": the game's own full-screen window, no --wid
 *   rect        where it starts, in screen pixels {x, y, w, h}
 */
function launchArgs({ ctx, platform, wid, fullscreen, rect }) {
  const a = [];
  if (fullscreen) {
    a.push("--fullscreen");
  } else {
    if (wid && platform !== "macos") {
      a.push("--wid", String(wid));
      if (platform === "linux-x64") a.push("--display-driver", "x11");
    }
    if (rect && rect.w > 0 && rect.h > 0) {
      a.push("--position", `${Math.round(rect.x)},${Math.round(rect.y)}`, "--resolution", `${Math.round(rect.w)}x${Math.round(rect.h)}`);
    }
  }
  // Godot hands everything after "--" to the game (OS.get_cmdline_user_args)
  a.push("--", sessionArg(ctx));
  return a;
}

/** Splits a byte stream into lines (keeps the unfinished end for the next chunk). */
class LineSplitter {
  constructor(max = 1 << 20) {
    this.buf = "";
    this.max = max;
  }
  push(chunk) {
    this.buf += typeof chunk === "string" ? chunk : chunk.toString("utf8");
    const lines = this.buf.split("\n");
    this.buf = lines.pop();
    // a line that never ends is dropped, not kept forever
    if (this.buf.length > this.max) this.buf = "";
    return lines.map((l) => l.replace(/\r$/, ""));
  }
}

/** A stdout line from the game: the message if it's a bridge line ("LLAMBLE:{...}" with an op), else null. */
function parseBridgeLine(line) {
  const s = String(line || "").replace(/\r$/, "");
  if (!s.startsWith("LLAMBLE:")) return null;
  try {
    const m = JSON.parse(s.slice(8));
    return m && typeof m === "object" && !Array.isArray(m) && typeof m.op === "string" ? m : null;
  } catch {
    return null;
  }
}

/** A message for the game's stdin: one JSON line. */
function stdinLine(msg) {
  return JSON.stringify(msg) + "\n";
}

// Binary real-time frames (llamble-rt/1, docs/REALTIME_PROTOCOL.md section 10) share the pipes
// as "LLRT:<base64>" lines. The frame: u8 version (1), u8 flags (bit 0 reliable, bit 1 full to
// the game, bit 2 has events from the game: a one-shot action that's never replaced),
// u8 stream (0-15), u8 from (a slot, 255 the server; the game sends 255), u32 LE seq (from the
// game) or tick (to the game), then the payload.
const RT_MAX = 1200;

/** A stdout line from the game: the binary frame if it's an LLRT line, else null. */
function parseRtLine(line) {
  const s = String(line || "").replace(/\r$/, "");
  if (!s.startsWith("LLRT:")) return null;
  const b = Buffer.from(s.slice(5).trim(), "base64");
  if (b.length < 8 || b[0] !== 1 || b[2] > 15 || b.length - 8 > RT_MAX) return null;
  return { reliable: !!(b[1] & 1), events: !!(b[1] & 4), stream: b[2], seq: b.readUInt32LE(4), payload: b.subarray(8) };
}

/** A binary frame for the game's stdin: one LLRT line. */
function rtLine(f) {
  const payload = Buffer.from(f.rt instanceof ArrayBuffer ? new Uint8Array(f.rt) : f.rt || []);
  const h = Buffer.alloc(8);
  h[0] = 1;
  h[1] = (f.reliable ? 1 : 0) | (f.full ? 2 : 0);
  h[2] = (Number(f.stream) || 0) & 15;
  h[3] = f.from === undefined || f.from === null ? 255 : Number(f.from) & 255;
  h.writeUInt32LE((Number(f.tick) || 0) >>> 0, 4);
  return "LLRT:" + Buffer.concat([h, payload]).toString("base64") + "\n";
}

const ED25519_SPKI = Buffer.from("302a300506032b6570032100", "hex");

/** Is `sigHex` a signature by one of the Store keys built into the app (storekey.cjs)? */
function signedByStore(manifestBytes, sigHex) {
  return require("./storekey.cjs").trustedKeys().some((k) => verifySignature(manifestBytes, sigHex, k));
}

/** Is `sigHex` the store's Ed25519 signature (key: 32 bytes, hex or base64) of `manifestBytes`? */
function verifySignature(manifestBytes, sigHex, key) {
  try {
    const raw = /^[0-9a-f]{64}$/i.test(String(key).trim()) ? Buffer.from(String(key).trim(), "hex") : Buffer.from(String(key).trim(), "base64");
    const sig = Buffer.from(String(sigHex).trim(), "hex");
    if (raw.length !== 32 || sig.length !== 64) return false;
    const pub = crypto.createPublicKey({ key: Buffer.concat([ED25519_SPKI, raw]), format: "der", type: "spki" });
    return crypto.verify(null, Buffer.from(manifestBytes), pub, sig);
  } catch {
    return false;
  }
}

const SAFE_PATH = /^[A-Za-z0-9._\- ()+@]+(\/[A-Za-z0-9._\- ()+@]+)*$/;

/**
 * This platform's build from a signed manifest: { entry, dir, files: [{path, sha256, size}] }.
 * Throws when there's none or it isn't sound (a path outside its folder, a hash that doesn't
 * agree with the package's own file list).
 */
function buildFiles(m, platform) {
  const b = m && m.client_builds && m.client_builds[platform];
  if (!b || typeof b.entry !== "string" || typeof b.dir !== "string" || !b.files || typeof b.files !== "object") throw new Error("This game has no build for this computer");
  const files = [];
  for (const [p, info] of Object.entries(b.files)) {
    if (!SAFE_PATH.test(p) || p.split("/").some((s) => s === "." || s === "..") || !p.startsWith(b.dir) || !p.startsWith("client/")) throw new Error("The game's file list isn't valid");
    const all = m.files && m.files[p];
    if (!info || !/^[0-9a-f]{64}$/.test(info.sha256) || !all || all.sha256 !== info.sha256 || !(info.size >= 0)) throw new Error("The game's file list isn't valid");
    files.push({ path: p, sha256: info.sha256, size: Number(info.size) });
  }
  if (!files.some((f) => f.path === b.entry)) throw new Error("The game's file list isn't valid");
  if (platform === "macos" && !b.entry.endsWith(".zip")) throw new Error("The game's file list isn't valid");
  return { entry: b.entry, dir: b.dir, files };
}

function sha256File(file) {
  return new Promise((resolve, reject) => {
    const h = crypto.createHash("sha256");
    fs.createReadStream(file)
      .on("data", (d) => h.update(d))
      .on("error", reject)
      .on("end", () => resolve(h.digest("hex")));
  });
}

/** Checks every file in `root` against the list. Resolves to null when all match, else the first bad path. */
async function verifyFiles(root, files) {
  for (const f of files) {
    const full = path.join(root, ...f.path.split("/"));
    try {
      const st = await fsp.stat(full);
      if (st.size !== f.size || (await sha256File(full)) !== f.sha256) return f.path;
    } catch {
      return f.path;
    }
  }
  return null;
}

/** Where a package version's build is kept: per server, package, version and platform. */
function cacheDir(root, server, pkg, version, platform) {
  const s = crypto.createHash("sha256").update(String(server)).digest("hex").slice(0, 16);
  const safe = (v) => String(v).replace(/[^A-Za-z0-9._-]/g, "_").replace(/^\.+/, "_");
  return path.join(root, s, safe(pkg), safe(version), platform);
}

/** The cached copy at `dir` is for this signed manifest; a copy made from another one (a game
 *  update, or a roll back to the same version signed again) is removed first. The mark sits
 *  beside the folder (never inside the build). */
async function freshFor(dir, manifestBytes) {
  const want = crypto.createHash("sha256").update(manifestBytes).digest("hex");
  const mark = dir + ".build";
  let have = null;
  try {
    have = (await fsp.readFile(mark, "utf8")).trim();
  } catch {}
  if (have !== want) {
    await fsp.rm(dir, { recursive: true, force: true });
    await fsp.mkdir(path.dirname(mark), { recursive: true });
    await fsp.writeFile(mark, want);
  }
}

/** Removes files in the cached copy that the build doesn't list (left by an older build). */
async function dropExtras(dir, files) {
  const keep = new Set(files.map((f) => path.join(dir, ...f.path.split("/"))));
  async function walk(d) {
    let ents = [];
    try {
      ents = await fsp.readdir(d, { withFileTypes: true });
    } catch {
      return;
    }
    for (const e of ents) {
      const p = path.join(d, e.name);
      if (e.isDirectory()) await walk(p);
      else if (!keep.has(p)) await fsp.rm(p, { force: true });
    }
  }
  await walk(dir);
}

/** Downloads one file, hashing as it goes; it only takes its place when the hash matches. */
async function download(url, dest, f, fetchImpl, onBytes) {
  await fsp.mkdir(path.dirname(dest), { recursive: true });
  const tmp = dest + ".part";
  const res = await fetchImpl(url);
  if (!res.ok) throw new Error(`The server didn't send ${f.path} (${res.status})`);
  const h = crypto.createHash("sha256");
  const out = fs.createWriteStream(tmp);
  let n = 0;
  try {
    const reader = res.body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      n += value.length;
      if (n > f.size) throw new Error(`${f.path} is bigger than the package says`);
      h.update(value);
      if (!out.write(value)) await new Promise((r) => out.once("drain", r));
      if (onBytes) onBytes(value.length);
    }
  } finally {
    await new Promise((r) => out.end(r));
  }
  if (n !== f.size || h.digest("hex") !== f.sha256) {
    await fsp.rm(tmp, { force: true });
    throw new Error(`${f.path} doesn't match the package`);
  }
  await fsp.rename(tmp, dest);
}

/**
 * Gets a game's native build ready: checks the signed manifest, downloads what's missing or
 * changed, and checks every file. Resolves to { dir, entry, files, manifest }.
 *   o: { server, base, pkg, version, platform, cacheRoot, onProgress?, fetchImpl? }
 */
async function prepare(o) {
  const fetchImpl = o.fetchImpl || fetch;
  const server = String(o.server || "").replace(/\/+$/, "");
  if (!/^https?:\/\/[^/]+$/i.test(server)) throw new Error("bad server address");
  // this Llamble's /games/play/<token>/ (installed games), or the Llamble Store's /own/<ticket>/
  // (your own copy: store to PC, never through the Llamble). Either way every file is checked
  // against the store's signature below.
  if (!/^\/(games\/play|own)\/[A-Za-z0-9_\-.]+\/$/.test(String(o.base || ""))) throw new Error("bad game address");
  const get = async (p) => {
    const r = await fetchImpl(server + p);
    if (!r.ok) throw new Error(`The server didn't send the game (${r.status})`);
    return Buffer.from(await r.arrayBuffer());
  };
  const manifestBytes = await get(o.base + "llamble-game.json");
  const sig = (await get(o.base + "llamble-game.sig")).toString("utf8");
  // checked with the Store key built into the app, never a key the server sends (storekey.cjs)
  if (!signedByStore(manifestBytes, sig)) throw new Error("The game isn't signed by the Llamble Store");
  const m = JSON.parse(manifestBytes.toString("utf8"));
  if (m.id !== o.pkg || m.version !== o.version) throw new Error("The server sent a different game");
  const build = buildFiles(m, o.platform);
  const dir = cacheDir(o.cacheRoot, server, o.pkg, o.version, o.platform);
  await freshFor(dir, manifestBytes);
  const total = build.files.reduce((a, f) => a + f.size, 0);
  let done = 0;
  const progress = (n) => {
    done += n;
    if (o.onProgress) o.onProgress(done, total);
  };
  for (const f of build.files) {
    const dest = path.join(dir, ...f.path.split("/"));
    let good = false;
    try {
      good = (await fsp.stat(dest)).size === f.size && (await sha256File(dest)) === f.sha256;
    } catch {}
    if (good) progress(f.size);
    else await download(server + o.base + f.path.split("/").map(encodeURIComponent).join("/"), dest, f, fetchImpl, progress);
  }
  await dropExtras(dir, build.files);
  // every file, once more, right before it's used
  const bad = await verifyFiles(dir, build.files);
  if (bad) throw new Error(`${bad} doesn't match the package`);
  // what's kept, for Installed games (beside the folder, never inside the build)
  const size = build.files.reduce((a, f) => a + f.size, 0);
  await fsp.writeFile(dir + ".json", JSON.stringify({ package: o.pkg, version: o.version, platform: o.platform, name: o.name || m.name || o.pkg, size, at: Date.now() })).catch(() => {});
  return { dir, entry: path.join(dir, ...build.entry.split("/")), files: build.files, manifest: m };
}

/** The games kept on this computer: one entry per package (its newest copy), with its size.
 *  Layout: <root>/<server hash>/<package>/<version>/<platform> (+ .build mark, + .json). */
async function installedBuilds(root) {
  const out = new Map();
  const ls = async (d) => {
    try {
      return await fsp.readdir(d, { withFileTypes: true });
    } catch {
      return [];
    }
  };
  for (const s of await ls(root)) {
    if (!s.isDirectory()) continue;
    for (const p of await ls(path.join(root, s.name))) {
      if (!p.isDirectory()) continue;
      for (const v of await ls(path.join(root, s.name, p.name))) {
        if (!v.isDirectory()) continue;
        for (const f of await ls(path.join(root, s.name, p.name, v.name))) {
          if (!f.isFile() || !f.name.endsWith(".json")) continue;
          let meta;
          try {
            meta = JSON.parse(await fsp.readFile(path.join(root, s.name, p.name, v.name, f.name), "utf8"));
          } catch {
            continue;
          }
          if (!meta || typeof meta.package !== "string") continue;
          const prev = out.get(meta.package);
          const size = (prev ? prev.size : 0) + (+meta.size || 0);
          const newest = !prev || (meta.at || 0) > (prev.at || 0) ? meta : prev;
          out.set(meta.package, { package: meta.package, name: newest.name, version: newest.version, platform: newest.platform, at: newest.at, size });
        }
      }
    }
  }
  return [...out.values()].sort((a, b) => String(a.name).localeCompare(String(b.name)));
}

/** Removes every copy of a package kept on this computer (all servers, versions, platforms).
 *  Only the game's files: its saves live where the game keeps them, never in this folder. */
async function removeBuilds(root, pkg) {
  const safe = String(pkg).replace(/[^A-Za-z0-9._-]/g, "_").replace(/^\.+/, "_");
  if (!safe || safe === "." || safe === "..") return 0;
  let n = 0;
  let servers = [];
  try {
    servers = await fsp.readdir(root);
  } catch {
    return 0;
  }
  for (const s of servers) {
    const d = path.join(root, s, safe);
    try {
      await fsp.access(d);
    } catch {
      continue;
    }
    await fsp.rm(d, { recursive: true, force: true });
    n++;
  }
  return n;
}

/** Removes the other versions of a package kept for this server (after a new one is ready). */
async function pruneVersions(dir) {
  const versionDir = path.dirname(dir);
  const pkgDir = path.dirname(versionDir);
  let names = [];
  try {
    names = await fsp.readdir(pkgDir);
  } catch {
    return;
  }
  for (const n of names) if (path.join(pkgDir, n) !== versionDir) await fsp.rm(path.join(pkgDir, n), { recursive: true, force: true });
}

/** The game area in the game's terms: {op: "area", x, y, w, h, scale} in physical pixels. */
function areaMessage(r, scale, origin = { x: 0, y: 0 }) {
  return {
    op: "area",
    x: Math.round((origin.x + r.x) * scale),
    y: Math.round((origin.y + r.y) * scale),
    w: Math.max(0, Math.round(r.w * scale)),
    h: Math.max(0, Math.round(r.h * scale)),
    scale: Math.round(scale * 1000) / 1000,
    shown: r.shown !== false,
  };
}

/** The executable inside an unpacked macOS .app (CFBundleExecutable from Info.plist). */
async function macExecutable(root) {
  const apps = (await fsp.readdir(root)).filter((n) => n.endsWith(".app"));
  if (apps.length !== 1) throw new Error("The game's Mac build should hold one .app");
  const app = path.join(root, apps[0]);
  const plist = await fsp.readFile(path.join(app, "Contents", "Info.plist"), "utf8");
  const m = /<key>CFBundleExecutable<\/key>\s*<string>([^<]+)<\/string>/.exec(plist);
  const exe = path.join(app, "Contents", "MacOS", m ? m[1] : path.basename(apps[0], ".app"));
  if (!exe.startsWith(path.join(app, "Contents", "MacOS") + path.sep)) throw new Error("The game's Mac build isn't valid");
  return exe;
}

module.exports = {
  platformKey, windowId, sessionArg, launchArgs, LineSplitter, parseBridgeLine, stdinLine, parseRtLine, rtLine, verifySignature, signedByStore,
  buildFiles, sha256File, verifyFiles, cacheDir, freshFor, dropExtras, prepare, pruneVersions, areaMessage, macExecutable,
  installedBuilds, removeBuilds,
};

// ---------------------------------------------------------------- in the app (Electron)

/**
 * Wires the native game into the app. `getWin` returns the Llamble window; `send(channel, v)`
 * talks to its page. One game runs at a time.
 */
function init({ ipcMain, app, screen, getWin, send, onChange }) {
  const changed = () => { try { if (onChange) onChange(); } catch {} };
  const { spawn, execFile } = require("child_process");
  const PLATFORM = platformKey();
  let game = null; // { proc, pkg, embedded, standalone, handle, area, out }
  let x11 = null;
  const emit = (v) => send("native-game", v);

  function stop() {
    const g = game;
    game = null;
    if (!g) return;
    changed();
    try { g.proc.stdin.end(); } catch {}
    try { g.proc.kill(); } catch {}
    if (g.embedded && PLATFORM === "linux-x64" && x11 && g.handle) x11.place(g.handle, { shown: false });
  }

  /** Where the game area is on screen, in physical pixels, from its place in the page (CSS px). */
  function measure(r) {
    const win = getWin();
    if (!win || win.isDestroyed()) return null;
    const cb = win.getContentBounds();
    const zoom = win.webContents.getZoomFactor() || 1;
    const disp = screen.getDisplayMatching(cb);
    const sf = (disp && disp.scaleFactor) || 1;
    const css = { x: r.x * zoom, y: r.y * zoom, w: r.w * zoom, h: r.h * zoom, shown: r.shown };
    let scr;
    if (process.platform === "win32" && screen.dipToScreenRect) {
      scr = screen.dipToScreenRect(win, { x: Math.round(cb.x + css.x), y: Math.round(cb.y + css.y), width: Math.round(css.w), height: Math.round(css.h) });
      scr = { x: scr.x, y: scr.y, w: scr.width, h: scr.height };
    } else {
      scr = { x: Math.round((cb.x + css.x) * sf), y: Math.round((cb.y + css.y) * sf), w: Math.round(css.w * sf), h: Math.round(css.h * sf) };
    }
    return { rel: areaMessage(css, sf), screen: { ...scr, shown: r.shown !== false }, scale: zoom * sf };
  }

  /** In the window: the app moves the game's window (it can't move itself when started with --wid). */
  function place() {
    const g = game;
    if (!g || !g.embedded || !g.handle || !g.area) return;
    const s = g.area.screen;
    const win = getWin();
    // hidden with the Llamble window (minimized, or closed to the tray) and while the game
    // area isn't showing (the lobby page)
    const shown = s.shown && s.w > 0 && s.h > 0 && !!win && !win.isDestroyed() && win.isVisible() && !win.isMinimized();
    g.shown = shown;
    if (PLATFORM === "windows-x64") {
      require("./helper.cjs").ask(`place ${g.proc.pid} ${g.handle} ${s.x} ${s.y} ${s.w} ${s.h} ${shown ? 1 : 0}`);
    } else if (PLATFORM === "linux-x64") {
      if (!x11) x11 = new (require("./x11.cjs").X11)();
      x11.place(Number(g.handle), { ...s, shown });
    }
  }

  function toGame(msg) {
    const g = game;
    if (!g) return;
    try { g.proc.stdin.write(stdinLine(msg)); } catch {}
  }

  function sendArea() {
    const g = game;
    if (!g || !g.area) return;
    if (g.standalone) return; // its own full-screen window: nothing to follow
    // macOS: the game's own window, so screen pixels; elsewhere: inside the Llamble window
    toGame(PLATFORM === "macos" ? { ...g.area.rel, x: g.area.screen.x, y: g.area.screen.y } : g.area.rel);
    place();
  }

  async function start(o) {
    stop();
    if (!PLATFORM || o.platform !== PLATFORM) return { error: "This game has no build for this computer" };
    const win = getWin();
    if (!win || win.isDestroyed()) return { error: "no window" };
    let ready;
    try {
      ready = await prepare({
        server: o.server, base: o.base, pkg: o.package, version: o.version, platform: PLATFORM,
        cacheRoot: path.join(app.getPath("userData"), "game-builds"),
        onProgress: (done, total) => emit({ type: "progress", package: o.package, done, total }),
      });
    } catch (e) {
      return { error: (e && e.message) || "The game couldn't be checked" };
    }
    pruneVersions(ready.dir).catch(() => {});
    let exe = ready.entry;
    if (PLATFORM === "macos") {
      // the .app is zipped (checked above); unpack it fresh every time
      const run = path.join(path.dirname(ready.dir), "macos-run");
      await fsp.rm(run, { recursive: true, force: true });
      await fsp.mkdir(run, { recursive: true });
      const err = await new Promise((r) => execFile("/usr/bin/ditto", ["-x", "-k", ready.entry, run], (e) => r(e)));
      if (err) return { error: "The game couldn't be unpacked" };
      try { exe = await macExecutable(run); } catch (e) { return { error: e.message }; }
    } else if (PLATFORM === "linux-x64") {
      await fsp.chmod(exe, 0o755);
    }
    const standalone = !!o.fullscreen;
    const area = o.area ? measure(o.area) : null;
    const embedded = !standalone && PLATFORM !== "macos";
    // the game is told how it was started: inside the Llamble window, its own window, or full screen
    const ctx = { ...(o.ctx || {}), display: standalone ? "fullscreen" : embedded ? "window" : "own" };
    const args = launchArgs({ ctx, platform: PLATFORM, wid: embedded ? windowId(win.getNativeWindowHandle()) : null, fullscreen: standalone, rect: area && area.screen });
    let proc;
    try {
      // its own folder, and none of Electron's own settings
      const env = { ...process.env };
      for (const k of Object.keys(env)) if (k.startsWith("ELECTRON_")) delete env[k];
      proc = spawn(exe, args, { cwd: path.dirname(exe), stdio: ["pipe", "pipe", "pipe"], env, windowsHide: false });
    } catch (e) {
      return { error: "The game didn't start" };
    }
    const g = { proc, pkg: o.package, embedded, standalone, handle: null, area, areaCss: o.area || null, out: new LineSplitter() };
    game = g;
    proc.stdout.on("data", (d) => {
      for (const line of g.out.push(d)) {
        const rt = parseRtLine(line);
        if (rt) {
          // a real-time frame: to the app, which sends it to the game's server
          const ab = rt.payload.buffer.slice(rt.payload.byteOffset, rt.payload.byteOffset + rt.payload.length);
          if (game === g) emit({ type: "rt", package: g.pkg, frame: { rt: ab, stream: rt.stream, reliable: rt.reliable, seq: rt.seq, events: rt.events } });
          continue;
        }
        const msg = parseBridgeLine(line);
        if (!msg) continue;
        if (msg.op === "window") {
          // the game's own window handle: the app places it (in the window)
          if (/^\d{1,20}$/.test(String(msg.handle))) g.handle = String(msg.handle);
          if (game === g) sendArea();
          continue;
        }
        if (game === g) emit({ type: "msg", package: g.pkg, msg });
      }
    });
    proc.stderr.on("data", () => {});
    proc.stdin.on("error", () => {});
    const gone = (code) => {
      if (game === g) {
        game = null;
        emit({ type: "exit", package: g.pkg, code });
        changed();
      }
    };
    proc.on("exit", gone);
    proc.on("error", () => gone(-1));
    changed();
    return { ok: true, platform: PLATFORM, embedded, standalone };
  }

  ipcMain.handle("native-game-start", (_e, o) => start(o || {}));
  // Download from the game page (Bran, Dec 24: no lobby needed to get a game): the same check
  // as starting it, without running it. One download per package at a time.
  const root = () => path.join(app.getPath("userData"), "game-builds");
  const downloading = new Map();
  ipcMain.handle("native-game-download", (_e, o) => {
    o = o || {};
    if (!PLATFORM || o.platform !== PLATFORM) return { error: "This game has no build for this computer" };
    if (downloading.has(o.package)) return downloading.get(o.package);
    const job = (async () => {
      try {
        const ready = await prepare({
          server: o.server, base: o.base, pkg: o.package, version: o.version, platform: PLATFORM, name: o.name, cacheRoot: root(),
          onProgress: (done, total) => emit({ type: "progress", package: o.package, done, total }),
        });
        pruneVersions(ready.dir).catch(() => {});
        emit({ type: "downloaded", package: o.package, version: o.version });
        return { ok: true };
      } catch (e) {
        const error = (e && e.message) || "The download didn't finish";
        emit({ type: "download-failed", package: o.package, error });
        return { error };
      } finally {
        downloading.delete(o.package);
      }
    })();
    downloading.set(o.package, job);
    return job;
  });
  ipcMain.handle("native-game-installed", () => installedBuilds(root()));
  ipcMain.handle("native-game-uninstall", async (_e, pkg) => {
    if (typeof pkg !== "string" || !pkg) return { error: "Which game?" };
    if (game && game.pkg === pkg) return { error: "Close the game first" };
    if (downloading.has(pkg)) return { error: "It's still downloading" };
    await removeBuilds(root(), pkg);
    return { ok: true };
  });
  ipcMain.on("native-game-send", (_e, msg) => {
    if (msg && typeof msg === "object" && typeof msg.op === "string") toGame(msg);
  });
  ipcMain.on("native-game-rt", (_e, f) => {
    const g = game;
    if (!g || !f || typeof f !== "object") return;
    try { g.proc.stdin.write(rtLine(f)); } catch {}
  });
  ipcMain.on("native-game-area", (_e, r) => {
    if (!game || !r) return;
    const css = { x: +r.x || 0, y: +r.y || 0, w: +r.w || 0, h: +r.h || 0, shown: r.shown !== false };
    const m = measure(css);
    if (!m) return;
    game.areaCss = css;
    game.area = m;
    sendArea();
  });
  ipcMain.handle("native-game-fullscreen", (_e, on) => {
    const win = getWin();
    if (win && !win.isDestroyed()) win.setFullScreen(!!on);
    return !!on;
  });
  ipcMain.on("native-game-stop", () => stop());
  const attach = () => {
    const win = getWin();
    if (!win) return;
    // the Llamble window left full screen by itself (Esc, the system): tell the page
    win.on("leave-full-screen", () => emit({ type: "fullscreen", on: false }));
    win.on("enter-full-screen", () => emit({ type: "fullscreen", on: true }));
    // the window moved: the game follows (the page only sees its own layout change)
    const follow = () => {
      if (!game || !game.area) return;
      // the screen position changed even though the page's layout didn't
      const r = game.areaCss;
      if (r) game.area = measure(r) || game.area;
      sendArea();
    };
    for (const ev of ["move", "resize", "minimize", "restore", "hide", "show", "enter-full-screen", "leave-full-screen"]) win.on(ev, follow);
  };
  attach();
  /** What runs now, for the way back to Llamble (edgetab.cjs): null when no game runs. */
  function running() {
    const g = game;
    if (!g) return null;
    return { embedded: !!g.embedded, standalone: !!g.standalone, shown: !!g.shown && !!g.handle };
  }
  /** The game gets the keyboard and mouse back (the Llamble panel over it closed). */
  function focus() {
    const g = game;
    if (!g) return;
    if (PLATFORM === "windows-x64" && g.handle) {
      require("./helper.cjs").ask(`focus ${g.proc.pid} ${g.handle}`);
    } else {
      const win = getWin();
      if (win && !win.isDestroyed() && g.embedded) win.focus();
    }
  }
  return { stop, running, focus, platform: PLATFORM };
}

module.exports.init = init;
