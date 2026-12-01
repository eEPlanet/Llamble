// A tiny X11 client in plain JavaScript (no native code): just enough to move, resize, show
// and hide one window. Used on Linux to place a native game started with --wid over Llamble's
// game area: a game started that way belongs to the Llamble window but can't move itself (the
// same as when Godot's editor runs a game inside itself, the host places it).
//
// Speaks the X11 wire protocol over the display's socket: connection setup (with the
// MIT-MAGIC-COOKIE-1 from the Xauthority file when there is one), then ConfigureWindow,
// MapWindow and UnmapWindow. Errors from the server (a window that's gone) are ignored.
const fs = require("fs");
const net = require("net");
const os = require("os");
const path = require("path");

/** ":1", ":1.0", "unix:1", "localhost:10.0" -> { host, number } (null if unreadable) */
function parseDisplay(d) {
  const m = /^([^:]*):(\d+)(?:\.\d+)?$/.exec(String(d || ""));
  if (!m) return null;
  return { host: m[1] === "unix" ? "" : m[1], number: m[2] };
}

/** The Xauthority file's entries: [{ family, address, number, name, data }] */
function parseXauth(buf) {
  const out = [];
  let o = 0;
  const str = () => {
    if (o + 2 > buf.length) throw new Error("short");
    const n = buf.readUInt16BE(o);
    o += 2;
    if (o + n > buf.length) throw new Error("short");
    const v = buf.subarray(o, o + n);
    o += n;
    return v;
  };
  try {
    while (o < buf.length) {
      const family = buf.readUInt16BE(o);
      o += 2;
      const address = str().toString("latin1");
      const number = str().toString("latin1");
      const name = str().toString("latin1");
      const data = Buffer.from(str());
      out.push({ family, address, number, name, data });
    }
  } catch {}
  return out;
}

/** The cookie for this display: same display number (or any), local or wildcard address. */
function pickCookie(entries, number, hostname = os.hostname()) {
  const ok = entries.filter((e) => e.name === "MIT-MAGIC-COOKIE-1" && (e.number === number || e.number === ""));
  const local = ok.find((e) => e.family === 256 && (e.address === hostname || e.address === "")) || ok.find((e) => e.family === 65535);
  return local || ok[0] || null;
}

const pad4 = (n) => (4 - (n % 4)) % 4;

/** The connection setup request (little-endian), with or without a cookie. */
function setupRequest(cookie) {
  const name = cookie ? Buffer.from("MIT-MAGIC-COOKIE-1", "latin1") : Buffer.alloc(0);
  const data = cookie ? cookie.data : Buffer.alloc(0);
  const head = Buffer.alloc(12);
  head.write("l", 0, "latin1");
  head.writeUInt16LE(11, 2);
  head.writeUInt16LE(0, 4);
  head.writeUInt16LE(name.length, 6);
  head.writeUInt16LE(data.length, 8);
  return Buffer.concat([head, name, Buffer.alloc(pad4(name.length)), data, Buffer.alloc(pad4(data.length))]);
}

/** ConfigureWindow: x, y, width, height (in root-window pixels for a top-level window). */
function configureRequest(win, x, y, w, h) {
  const b = Buffer.alloc(28);
  b.writeUInt8(12, 0);
  b.writeUInt16LE(7, 2);
  b.writeUInt32LE(win >>> 0, 4);
  b.writeUInt16LE(0x1 | 0x2 | 0x4 | 0x8, 8);
  b.writeInt32LE(Math.round(x), 12);
  b.writeInt32LE(Math.round(y), 16);
  b.writeUInt32LE(Math.max(1, Math.round(w)), 20);
  b.writeUInt32LE(Math.max(1, Math.round(h)), 24);
  return b;
}

/** MapWindow (show) or UnmapWindow (hide). */
function mapRequest(win, shown) {
  const b = Buffer.alloc(8);
  b.writeUInt8(shown ? 8 : 10, 0);
  b.writeUInt16LE(2, 2);
  b.writeUInt32LE(win >>> 0, 4);
  return b;
}

/** One connection to the X server, opened when first needed. */
class X11 {
  constructor(display = process.env.DISPLAY) {
    this.display = parseDisplay(display);
    this.sock = null;
    this.ready = false;
    this.failed = false;
    this.pending = [];
  }
  open() {
    if (this.sock || this.failed) return;
    const d = this.display;
    if (!d) {
      this.failed = true;
      return;
    }
    let cookie = null;
    try {
      const file = process.env.XAUTHORITY || path.join(os.homedir(), ".Xauthority");
      cookie = pickCookie(parseXauth(fs.readFileSync(file)), d.number);
    } catch {}
    const sock = d.host && d.host !== "localhost" ? net.connect(6000 + Number(d.number), d.host) : d.host === "localhost" ? net.connect(6000 + Number(d.number), "127.0.0.1") : net.connect(`/tmp/.X11-unix/X${d.number}`);
    this.sock = sock;
    let got = Buffer.alloc(0);
    sock.on("data", (chunk) => {
      if (this.ready) return; // replies we never asked for, and errors: ignored
      got = Buffer.concat([got, chunk]);
      if (got.length < 8) return;
      if (got[0] !== 1) {
        this.failed = true;
        console.warn("[llamble] X11: the display refused the connection");
        sock.destroy();
        return;
      }
      const need = 8 + got.readUInt16LE(6) * 4;
      if (got.length < need) return;
      this.ready = true;
      for (const b of this.pending) sock.write(b);
      this.pending = [];
    });
    sock.on("error", () => {
      this.failed = true;
    });
    sock.on("close", () => {
      this.sock = null;
      this.ready = false;
    });
    sock.write(setupRequest(cookie));
  }
  send(b) {
    this.open();
    if (this.failed || !this.sock) return false;
    if (this.ready) this.sock.write(b);
    else this.pending.push(b);
    return true;
  }
  /** Move and size the window (root pixels), and show or hide it. */
  place(win, { x, y, w, h, shown }) {
    if (!(win > 0)) return false;
    if (shown === false) return this.send(mapRequest(win, false));
    return this.send(configureRequest(win, x, y, w, h)) && this.send(mapRequest(win, true));
  }
  close() {
    if (this.sock) this.sock.destroy();
    this.sock = null;
    this.ready = false;
  }
}

module.exports = { X11, parseDisplay, parseXauth, pickCookie, setupRequest, configureRequest, mapRequest };
