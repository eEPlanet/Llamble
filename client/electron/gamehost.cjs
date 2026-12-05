// Player-hosted games (the desktop app). See server/src/games/hostlink.rs for the whole picture.
//
// The host's side (HostAgent): when this Llamble picks this PC to host a match, the server
// sends GAME_HOST {op: "start", proc, kind, package, version, base, platform, ticket}. The
// agent downloads the game's server build for this computer from the Llamble (only that
// build's folder; every file checked against the store's signed manifest, like a native
// client in nativegame.cjs), starts it, and passes its JSON lines both ways over the gateway
// (GAME_HOST {op: "line"} in, game_host_line out). The Llamble runs everything around the
// match exactly as for its own servers; the agent runs no rules itself.
//
// Direct links: the agent listens on a TCP port (JSON lines, "llamble-direct/1"). For each
// player the rules allow, the Llamble sends {op: "expect", match, conn, key} here and the
// player's app an offer with this PC's addresses. A player that connects and proves the key
// gets its own snaps and messages from here, and its inputs go straight into the server; the
// agent tells the Llamble (game_host_direct), which then skips that player (it would
// otherwise relay them). Everyone else keeps going through the Llamble's relay. A dropped
// link sends the player back to the relay without leaving the match.
//
// The player's side (DirectLink): tries the offer's addresses in turn (a short wait each),
// says hello with the key (and the launch ticket, once tickets exist), then carries the
// game's real-time messages both ways. Any failure: the app stays on (or goes back to) the
// relay.
//
// Launch tickets (protection layer 5) aren't built: checkTicket() is where the host's app will
// check a player's ticket (and the server build checks its own); today it accepts null.
//
// Plain Node (no Electron), so `node --test electron/gamehost.test.cjs` covers it.
const crypto = require("crypto");
const fs = require("fs");
const fsp = fs.promises;
const net = require("net");
const os = require("os");
const path = require("path");
const ng = require("./nativegame.cjs");

const DIRECT_PROTOCOL = "llamble-direct/1";
/** a direct link with nothing heard for this long is gone (both sides ping every second) */
const LINK_IDLE_MS = 5000;
const CONNECT_MS = 1500;
/** what a direct player may send (the Llamble's own caps for the relay) */
const INPUT_MAX = 2 * 1024;
const SEND_MAX = 8 * 1024;
const BIN_MAX = 1200;
/** a generous abuse ceiling per direct player (messages a second) */
const DIRECT_HZ = 512;

/** Launch tickets (protection layer 5): not built yet. Today there is no ticket and this passes. */
function checkTicket(ticket) {
  return ticket === null || ticket === undefined;
}

/** The 32-bit FNV-1a hash of a session id (binary frames name their session with it). */
function sessionHash(s) {
  let h = 0x811c9dc5;
  for (const b of Buffer.from(String(s), "utf8")) {
    h ^= b;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

/** A frame for a player (instance -> app header): version, flags, stream, from, hash, tick. */
function frameToPlayer({ reliable, full, stream, from, hash, tick }, payload) {
  const h = Buffer.alloc(12);
  h[0] = 1;
  h[1] = (reliable ? 1 : 0) | (full ? 2 : 0);
  h[2] = (Number(stream) || 0) & 15;
  h[3] = from === undefined || from === null ? 255 : Number(from) & 255;
  h.writeUInt32LE(hash >>> 0, 4);
  h.writeUInt32LE((Number(tick) || 0) >>> 0, 8);
  return Buffer.concat([h, payload]);
}

/** A frame from a player (app -> instance header): {reliable, stream, events, hash, seq, payload}. */
function parseFromPlayer(b) {
  if (!b || b.length < 12 || b[0] !== 1 || b[2] > 15) return null;
  return { reliable: !!(b[1] & 1), stream: b[2], events: !!(b[3] & 1), hash: b.readUInt32LE(4), seq: b.readUInt32LE(8), payload: b.subarray(12) };
}

/** This PC's addresses for the direct-link listener (LAN first, then loopback for the host's own app). */
function localCandidates(port, ifaces = os.networkInterfaces()) {
  const out = [];
  for (const list of Object.values(ifaces || {})) {
    for (const a of list || []) {
      if (a.family === "IPv4" && !a.internal) out.push(`${a.address}:${port}`);
    }
  }
  out.push(`127.0.0.1:${port}`);
  return out;
}

/**
 * The server build for this computer from a signed manifest: { entry, dir, files }.
 * `kind`: "rt" (the dedicated / player-hosted game server) or "referee".
 */
function serverFiles(m, platform, kind) {
  const sec = kind === "referee" ? m.server : m.server && m.server.dedicated ? m.server.dedicated : m.server;
  const entry = sec && sec.builds && sec.builds[platform];
  if (typeof entry !== "string" || !entry.startsWith("server/")) throw new Error("This game has no server for this computer");
  const dir = entry.includes("/") ? entry.slice(0, entry.lastIndexOf("/") + 1) : "";
  const files = [];
  for (const [p, info] of Object.entries(m.files || {})) {
    if (!p.startsWith(dir)) continue;
    if (p.split("/").some((s) => s === "." || s === "..") || !info || !/^[0-9a-f]{64}$/.test(info.sha256) || !(info.size >= 0)) throw new Error("The game's file list isn't valid");
    files.push({ path: p, sha256: info.sha256, size: Number(info.size) });
  }
  if (!files.some((f) => f.path === entry)) throw new Error("The game's file list isn't valid");
  return { entry, dir, files };
}

/**
 * Gets the game's server build ready on this PC: checks the store's signature on the manifest,
 * downloads what's missing or changed (only the server build's folder), checks every file.
 *   o: { server, base, pkg, version, platform, kind, cacheRoot, fetchImpl? }
 * Resolves to { dir, entry }.
 */
async function prepareServer(o) {
  const fetchImpl = o.fetchImpl || fetch;
  const server = String(o.server || "").replace(/\/+$/, "");
  if (!/^https?:\/\/[^/]+$/i.test(server)) throw new Error("bad server address");
  if (!/^\/games\/play\/[A-Za-z0-9_\-.]+\/$/.test(String(o.base || ""))) throw new Error("bad game address");
  const get = async (p) => {
    const r = await fetchImpl(server + p);
    if (!r.ok) throw new Error(`The server didn't send the game (${r.status})`);
    return Buffer.from(await r.arrayBuffer());
  };
  const keyRes = await fetchImpl(server + "/api/games/store-key");
  if (!keyRes.ok) throw new Error("The server didn't send the store's key");
  const key = (await keyRes.json()).key;
  const manifestBytes = await get(o.base + "llamble-game.json");
  const sig = (await get(o.base + "llamble-game.sig")).toString("utf8");
  if (!ng.verifySignature(manifestBytes, sig, key)) throw new Error("The game isn't signed by the Llamble Store");
  const m = JSON.parse(manifestBytes.toString("utf8"));
  if (m.id !== o.pkg || m.version !== o.version) throw new Error("The server sent a different game");
  const build = serverFiles(m, o.platform, o.kind);
  const dir = ng.cacheDir(o.cacheRoot, server, o.pkg, o.version, "server-" + o.platform);
  // an update (or the same version signed again) gets a fresh copy
  await ng.freshFor(dir, manifestBytes);
  for (const f of build.files) {
    const dest = path.join(dir, ...f.path.split("/"));
    let good = false;
    try {
      good = (await fsp.stat(dest)).size === f.size && (await ng.sha256File(dest)) === f.sha256;
    } catch {}
    if (!good) {
      // the build's files are the package's "files/..." on the Llamble
      await download(fetchImpl, server + o.base + f.path.split("/").map(encodeURIComponent).join("/"), dest, f);
    }
  }
  await ng.dropExtras(dir, build.files);
  const bad = await ng.verifyFiles(dir, build.files);
  if (bad) throw new Error(`${bad} doesn't match the package`);
  const entry = path.join(dir, ...build.entry.split("/"));
  if (process.platform !== "win32") await fsp.chmod(entry, 0o755);
  return { dir, entry };
}

async function download(fetchImpl, url, dest, f) {
  await fsp.mkdir(path.dirname(dest), { recursive: true });
  const res = await fetchImpl(url);
  if (!res.ok) throw new Error(`The server didn't send ${f.path} (${res.status})`);
  const buf = Buffer.from(await res.arrayBuffer());
  if (buf.length !== f.size || crypto.createHash("sha256").update(buf).digest("hex") !== f.sha256) throw new Error(`${f.path} doesn't match the package`);
  await fsp.writeFile(dest + ".part", buf);
  await fsp.rename(dest + ".part", dest);
}

/** JSON lines over a socket. */
function lineSocket(sock, onMsg, onClose) {
  const split = new ng.LineSplitter(256 * 1024);
  let closed = false;
  sock.setNoDelay(true);
  sock.on("data", (d) => {
    for (const line of split.push(d)) {
      let m;
      try {
        m = JSON.parse(line);
      } catch {
        continue;
      }
      if (m && typeof m === "object") onMsg(m);
    }
  });
  const done = () => {
    if (closed) return;
    closed = true;
    onClose();
  };
  sock.on("close", done);
  sock.on("error", done);
  return {
    send(m) {
      if (closed) return false;
      try {
        sock.write(JSON.stringify(m) + "\n");
        return true;
      } catch {
        return false;
      }
    },
    close() {
      try {
        sock.destroy();
      } catch {}
      done();
    },
  };
}

// ---------------------------------------------------------------- the host

class HostAgent {
  /**
   * o.send(op, data): to the Llamble over the gateway (game_host_*)
   * o.prepare(start): resolves to {entry, dir} for the start message (default: prepareServer)
   * o.spawn(entry, cwd): a child process with piped stdio (default: child_process.spawn)
   * o.server: this Llamble's address (for prepareServer); o.cacheRoot
   * o.bind: the listener's address (default 0.0.0.0), o.port (default 0: any)
   */
  constructor(o) {
    this.o = o;
    this.procs = new Map(); // proc -> {n, kind, child, ready, queue, conns: Map(match|conn -> info)}
    this.expect = new Map(); // match|conn -> {key, proc, slot}
    this.links = new Map(); // match|conn -> {link, proc, match, conn, ok, bucket}
    this.server = null;
    this.port = 0;
  }

  async listen() {
    this.server = net.createServer((sock) => this.accept(sock));
    await new Promise((res, rej) => {
      this.server.once("error", rej);
      this.server.listen(this.o.port || 0, this.o.bind || "0.0.0.0", res);
    });
    this.port = this.server.address().port;
    this.pinger = setInterval(() => this.tick(), 1000);
    return this.port;
  }

  candidates() {
    return this.o.candidates ? this.o.candidates(this.port) : localCandidates(this.port);
  }

  /** Tell the Llamble this app can host (and connect direct). */
  ready(platform) {
    this.o.send("game_host_ready", { platform, host: true, direct: true, candidates: this.port ? this.candidates() : [] });
  }

  close() {
    clearInterval(this.pinger);
    for (const p of this.procs.values()) this.stopProc(p.n, false);
    for (const l of this.links.values()) l.link.close();
    if (this.server) this.server.close();
  }

  /** A GAME_HOST event from the Llamble. */
  onEvent(d) {
    if (!d || typeof d.op !== "string") return;
    if (d.op === "start") this.start(d);
    else if (d.op === "line") this.toServer(d.proc, d.line);
    else if (d.op === "stop") this.stopProc(d.proc, false);
    else if (d.op === "expect") this.expect.set(d.match + "|" + d.conn, { key: d.key, proc: d.proc, slot: d.slot });
    else if (d.op === "direct_ok") {
      const l = this.links.get(d.match + "|" + d.conn);
      if (l) l.ok = true;
    } else if (d.op === "drop") {
      // the player goes back to the relay (closing tells the Llamble too)
      const l = this.links.get(d.match + "|" + d.conn);
      if (l) l.link.close();
    }
  }

  async start(d) {
    const p = { n: d.proc, kind: d.kind, child: null, ready: false, queue: [], conns: new Map(), out: new ng.LineSplitter(1 << 20) };
    this.procs.set(d.proc, p);
    let ready;
    try {
      ready = this.o.prepare
        ? await this.o.prepare(d)
        : await prepareServer({ server: this.o.server, base: d.base, pkg: d.package, version: d.version, platform: d.platform, kind: d.kind, cacheRoot: this.o.cacheRoot });
      // the server build checks its own launch ticket (layer 5) once tickets exist
      if (!checkTicket(d.ticket)) throw new Error("bad launch ticket");
    } catch (e) {
      this.procs.delete(d.proc);
      this.o.send("game_host_exit", { proc: d.proc, error: String((e && e.message) || e) });
      return;
    }
    if (!this.procs.has(d.proc)) return;
    const spawn = this.o.spawn || ((exe, cwd) => require("child_process").spawn(exe, [], { cwd, stdio: ["pipe", "pipe", "pipe"], env: {}, windowsHide: true }));
    let child;
    try {
      child = spawn(ready.entry, path.dirname(ready.entry));
    } catch {
      this.procs.delete(d.proc);
      this.o.send("game_host_exit", { proc: d.proc });
      return;
    }
    p.child = child;
    child.stdout.on("data", (b) => {
      for (const line of p.out.push(b)) this.fromServer(p, line);
    });
    child.stderr.on("data", () => {});
    child.stdin.on("error", () => {});
    const gone = () => {
      if (this.procs.get(p.n) !== p) return;
      this.procs.delete(p.n);
      for (const [k, l] of this.links) if (l.proc === p.n) (this.links.delete(k), l.link.close());
      this.o.send("game_host_exit", { proc: p.n });
    };
    child.on("exit", gone);
    child.on("error", gone);
    p.ready = true;
    for (const l of p.queue.splice(0)) this.write(p, l);
  }

  stopProc(n, tell) {
    const p = this.procs.get(n);
    if (!p) return;
    this.procs.delete(n);
    try {
      if (p.child) p.child.stdin.end();
    } catch {}
    try {
      if (p.child) p.child.kill();
    } catch {}
    for (const [k, l] of this.links) if (l.proc === n) (this.links.delete(k), l.link.close());
    if (tell) this.o.send("game_host_exit", { proc: n });
  }

  write(p, line) {
    try {
      p.child.stdin.write(line + "\n");
    } catch {}
  }

  /** A line from the Llamble for the server: noted (who's in the match), then passed on. */
  toServer(n, line) {
    const p = this.procs.get(n);
    if (!p || typeof line !== "string") return;
    if (p.kind === "rt") {
      let v = null;
      try {
        v = JSON.parse(line);
      } catch {}
      if (v && (v.op === "join" || v.op === "leave") && typeof v.conn === "string") {
        const k = v.match + "|" + v.conn;
        if (v.op === "join") p.conns.set(k, { match: v.match, conn: v.conn, slot: v.slot ?? null, team: v.team ?? null, live: true });
        else {
          const c = p.conns.get(k);
          if (c) c.live = false;
          if (v.reason !== "away") p.conns.delete(k);
        }
      }
      if (v && v.op === "close") for (const k of [...p.conns.keys()]) if (k.startsWith(v.match + "|")) p.conns.delete(k);
    }
    if (p.ready) this.write(p, line);
    else p.queue.push(line);
  }

  /** The conns a server event is for (the same targets the Llamble uses). */
  targets(p, mid, to) {
    const all = [...p.conns.values()].filter((c) => c.match === mid);
    if (to === "all") return all;
    if (to === "players") return all.filter((c) => c.slot !== null);
    if (to === "spectators") return all.filter((c) => c.slot === null);
    if (typeof to === "string") return all.filter((c) => c.conn === to);
    if (Array.isArray(to)) return all.filter((c) => to.includes(c.conn));
    if (to && typeof to === "object" && typeof to.team === "number") return all.filter((c) => c.slot !== null && c.team === to.team);
    return [];
  }

  /** A line from the server: snaps and messages for direct players go to them from here; the
   *  Llamble gets everything else (and these too when anyone they're for is relayed). */
  fromServer(p, line) {
    let v = null;
    if (p.kind === "rt") {
      try {
        v = JSON.parse(line);
      } catch {}
    }
    if (v && (v.event === "snap" || v.event === "msg") && typeof v.match === "string") {
      const ts = this.targets(p, v.match, v.to);
      let relayed = 0;
      for (const c of ts) {
        const l = this.links.get(v.match + "|" + c.conn);
        if (l && l.ok && c.live) this.deliver(l, v);
        else relayed++;
      }
      if (ts.length && relayed === 0) return;
    }
    this.o.send("game_host_line", { proc: p.n, line });
  }

  deliver(l, v) {
    const snap = v.event === "snap";
    if (typeof v.b === "string") {
      const full = snap && v.full === true;
      const f = frameToPlayer({ reliable: !snap || full, full, stream: v.stream, from: v.from, hash: sessionHash(v.match), tick: snap ? v.tick : 0 }, Buffer.from(v.b, "base64"));
      l.link.send({ op: "bin", b: f.toString("base64") });
      return;
    }
    const msg = snap ? { op: "rt_snap", session: v.match, tick: v.tick, d: v.d, full: v.full === true } : { op: "rt_msg", session: v.match, d: v.d };
    if (v.stream !== undefined) msg.stream = v.stream;
    l.link.send({ op: "rt", msg });
  }

  /** A player's app connecting straight here. */
  accept(sock) {
    let me = null;
    const timer = setTimeout(() => link.close(), CONNECT_MS * 2);
    const link = lineSocket(
      sock,
      (m) => {
        if (!me) {
          if (m.op === "hello" && !m.waited && !this.expect.has(m.match + "|" + m.conn)) {
            // the Llamble's "expect" can arrive a moment after the player (two connections)
            m.waited = true;
            const again = (n) => setTimeout(() => (this.expect.has(m.match + "|" + m.conn) || n === 0 ? onHello(m) : again(n - 1)), 100);
            return again(8);
          }
          return onHello(m);
        }
        me.heard = Date.now();
        if (m.op === "ping") return link.send({ op: "pong" });
        this.fromPlayer(me, m);
      },
      () => {
        clearTimeout(timer);
        if (me && this.links.get(me.match + "|" + me.conn) === me) {
          this.links.delete(me.match + "|" + me.conn);
          this.o.send("game_host_direct", { match: me.match, conn: me.conn, on: false });
        }
      },
    );
    const onHello = (m) => {
      clearTimeout(timer);
      const k = m.match + "|" + m.conn;
      const e = this.expect.get(k);
      if (m.op !== "hello" || m.protocol !== DIRECT_PROTOCOL || !e || typeof m.key !== "string" || !safeEq(m.key, e.key) || !checkTicket(m.ticket) || !this.procs.has(e.proc)) {
        link.send({ op: "refused" });
        return link.close();
      }
      const old = this.links.get(k);
      if (old) old.link.close();
      me = { link, proc: e.proc, match: m.match, conn: m.conn, ok: false, heard: Date.now(), win: [Date.now(), 0] };
      this.links.set(k, me);
      link.send({ op: "welcome", protocol: DIRECT_PROTOCOL });
      this.o.send("game_host_direct", { match: m.match, conn: m.conn, on: true });
    };
  }

  /** What a direct player sent: into the server as the Llamble would (their own conn only;
   *  spectators can't send; the relay's size caps; an abuse ceiling). */
  fromPlayer(me, m) {
    const p = this.procs.get(me.proc);
    const c = p && p.conns.get(me.match + "|" + me.conn);
    if (!c || !c.live || c.slot === null || !me.ok) return;
    const now = Date.now();
    if (now - me.win[0] >= 1000) me.win = [now, 0];
    if (++me.win[1] > DIRECT_HZ) return;
    if (m.op === "rt" && m.msg && typeof m.msg === "object") {
      const x = m.msg;
      if (x.session !== undefined && x.session !== me.match) return;
      if (x.slot !== undefined && x.slot !== null && x.slot !== c.slot) return;
      const stream = x.stream === undefined ? undefined : Number(x.stream);
      if (stream !== undefined && !(stream >= 0 && stream < 16)) return;
      const size = JSON.stringify(x.d ?? null).length + (x.events ? JSON.stringify(x.events).length : 0);
      if (x.op === "rt_input") {
        if (size > INPUT_MAX) return;
        const line = { op: "input", match: me.match, conn: me.conn, seq: x.seq ?? null, d: x.d ?? null };
        if (stream !== undefined) line.stream = stream;
        if (Array.isArray(x.events) && x.events.length) line.events = x.events;
        this.write(p, JSON.stringify(line));
      } else if (x.op === "rt_send") {
        if (size > SEND_MAX) return;
        const line = { op: "msg", match: me.match, conn: me.conn, d: x.d ?? null };
        if (stream !== undefined) line.stream = stream;
        this.write(p, JSON.stringify(line));
      }
      return;
    }
    if (m.op === "bin" && typeof m.b === "string") {
      const f = parseFromPlayer(Buffer.from(m.b, "base64"));
      if (!f || f.hash !== sessionHash(me.match) || f.payload.length > BIN_MAX) return;
      const line = f.reliable
        ? { op: "msg", match: me.match, conn: me.conn, stream: f.stream, b: f.payload.toString("base64") }
        : { op: "input", match: me.match, conn: me.conn, seq: f.seq, stream: f.stream, b: f.payload.toString("base64") };
      if (!f.reliable && f.events) line.has_events = true;
      this.write(p, JSON.stringify(line));
    }
  }

  tick() {
    const now = Date.now();
    for (const l of [...this.links.values()]) {
      if (now - l.heard > LINK_IDLE_MS) l.link.close();
      else l.link.send({ op: "ping" });
    }
  }
}

function safeEq(a, b) {
  const x = Buffer.from(String(a));
  const y = Buffer.from(String(b));
  return x.length === y.length && crypto.timingSafeEqual(x, y);
}

// ---------------------------------------------------------------- a player's direct link

class DirectLink {
  /**
   * offer: {match, conn, key, candidates, ticket}
   * on: {msg(m) (rt_snap / rt_msg), bin(Buffer) (a frame with the instance -> app header), up(), down()}
   */
  constructor(offer, on, connectImpl) {
    this.offer = offer;
    this.on = on || {};
    this.connect = connectImpl || ((host, port) => net.connect({ host, port }));
    this.link = null;
    this.alive = false;
  }

  /** Tries each address; resolves true when one welcomed us. */
  async open() {
    for (const c of this.offer.candidates || []) {
      const i = c.lastIndexOf(":");
      if (i < 0) continue;
      if (await this.tryOne(c.slice(0, i), Number(c.slice(i + 1)))) return true;
    }
    return false;
  }

  tryOne(host, port) {
    return new Promise((resolve) => {
      let settled = false;
      const finish = (ok) => {
        if (!settled) {
          settled = true;
          clearTimeout(t);
          resolve(ok);
        }
      };
      let sock;
      try {
        sock = this.connect(host, port);
      } catch {
        return resolve(false);
      }
      const t = setTimeout(() => (link.close(), finish(false)), CONNECT_MS);
      const link = lineSocket(
        sock,
        (m) => {
          this.heard = Date.now();
          if (!this.alive) {
            if (m.op === "welcome") {
              this.alive = true;
              this.link = link;
              this.pinger = setInterval(() => {
                if (Date.now() - this.heard > LINK_IDLE_MS) return link.close();
                link.send({ op: "ping" });
              }, 1000);
              if (this.on.up) this.on.up();
              finish(true);
            } else {
              link.close();
            }
            return;
          }
          if (m.op === "ping") return link.send({ op: "pong" });
          if (m.op === "rt" && m.msg && this.on.msg) this.on.msg(m.msg);
          else if (m.op === "bin" && typeof m.b === "string" && this.on.bin) this.on.bin(Buffer.from(m.b, "base64"));
        },
        () => {
          clearInterval(this.pinger);
          if (this.alive && this.link === link) {
            this.alive = false;
            this.link = null;
            if (this.on.down) this.on.down();
          }
          finish(false);
        },
      );
      sock.once("connect", () => link.send({ op: "hello", protocol: DIRECT_PROTOCOL, match: this.offer.match, conn: this.offer.conn, key: this.offer.key, ticket: this.offer.ticket ?? null }));
    });
  }

  /** rt_input / rt_send, as the game sent them. */
  send(msg) {
    return !!this.link && this.link.send({ op: "rt", msg });
  }

  /** A binary frame with the app -> instance header (gamehub.ts rtHeader). */
  sendBin(buf) {
    return !!this.link && this.link.send({ op: "bin", b: Buffer.from(buf).toString("base64") });
  }

  close() {
    clearInterval(this.pinger);
    if (this.link) this.link.close();
  }
}

module.exports = { HostAgent, DirectLink, prepareServer, serverFiles, localCandidates, sessionHash, frameToPlayer, parseFromPlayer, checkTicket, DIRECT_PROTOCOL };

// ---------------------------------------------------------------- in the app (Electron)

/**
 * Wires hosting into the desktop app. The page (renderer) owns the gateway: it passes GAME_HOST
 * and GAME_LINK events here and sends what we give it (`send("game-host", {op, data})`).
 * Only the Windows app hosts (the Llamble decides by platform); every desktop app can connect
 * direct.
 */
function init({ ipcMain, app, send }) {
  const platform = ng.platformKey();
  let agent = null;
  let server = null;
  const links = new Map(); // match -> DirectLink
  const gw = (op, data) => send("game-host", { type: "gateway", op, data });

  ipcMain.handle("game-host-ready", async (_e, o) => {
    server = String((o && o.server) || "");
    if (!agent) {
      agent = new HostAgent({ send: gw, server, cacheRoot: path.join(app.getPath("userData"), "game-servers") });
      try {
        await agent.listen();
      } catch {
        agent.port = 0;
      }
    }
    agent.o.server = server;
    agent.ready(platform || "");
    return { ok: true, platform, port: agent.port };
  });
  ipcMain.on("game-host-event", (_e, d) => agent && agent.onEvent(d));
  ipcMain.on("game-link-event", async (_e, d) => {
    if (!d || typeof d.op !== "string") return;
    if (d.op === "offer") {
      const old = links.get(d.match);
      if (old) old.close();
      const l = new DirectLink(d, {
        msg: (m) => send("game-link", { type: "msg", package: d.package, match: d.match, msg: m }),
        bin: (b) => send("game-link", { type: "bin", package: d.package, match: d.match, b: b.buffer.slice(b.byteOffset, b.byteOffset + b.length) }),
        down: () => {
          links.delete(d.match);
          gw("game_link_lost", { match: d.match });
          send("game-link", { type: "state", match: d.match, link: "relay" });
        },
      });
      links.set(d.match, l);
      if (!(await l.open())) {
        // couldn't reach the host: the relay it is (nothing to tell the Llamble)
        links.delete(d.match);
      }
    } else if (d.op === "use" && d.link === "relay") {
      const l = links.get(d.match);
      if (l) (links.delete(d.match), l.close());
    }
  });
  ipcMain.on("game-link-send", (_e, o) => {
    const l = o && links.get(o.match);
    if (!l) return;
    if (o.msg) l.send(o.msg);
    else if (o.bin) l.sendBin(Buffer.from(o.bin));
  });
  return {
    stop() {
      if (agent) agent.close();
      for (const l of links.values()) l.close();
    },
  };
}

module.exports.init = init;
