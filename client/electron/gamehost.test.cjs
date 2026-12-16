// Tests for player-hosted games on the app's side (plain Node, no Electron):
//   node --test electron/gamehost.test.cjs
// The host agent runs the real test game server (tests/fake_rt_server.py) the way it would run
// a game's server build, a direct player connects with its key, and the agent passes lines to
// "the Llamble" (a recorder here): snaps for a direct player go to it, others to the relay.
const test = require("node:test");
const assert = require("node:assert");
const crypto = require("crypto");
const fs = require("fs");
const http = require("http");
const os = require("os");
const path = require("path");
const { spawn } = require("child_process");
const gh = require("./gamehost.cjs");

const FAKE = path.join(__dirname, "..", "..", "tests", "fake_rt_server.py");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(pred, what, ms = 5000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = pred();
    if (v) return v;
    await sleep(20);
  }
  throw new Error("timed out waiting for " + what);
}

test("frames and hashes match the Llamble's", () => {
  // the same FNV-1a the server and gamehub.ts use
  assert.equal(gh.sessionHash(""), 0x811c9dc5);
  assert.equal(gh.sessionHash("m1"), gh.sessionHash("m1"));
  const f = gh.frameToPlayer({ reliable: false, full: true, stream: 2, from: 255, hash: 7, tick: 9 }, Buffer.from("hi"));
  assert.deepEqual([...f.subarray(0, 4)], [1, 2, 2, 255]);
  assert.equal(f.readUInt32LE(4), 7);
  assert.equal(f.readUInt32LE(8), 9);
  const p = Buffer.concat([Buffer.from([1, 1, 3, 1]), Buffer.alloc(8), Buffer.from("x")]);
  p.writeUInt32LE(5, 4);
  p.writeUInt32LE(6, 8);
  assert.deepEqual({ ...gh.parseFromPlayer(p), payload: undefined }, { reliable: true, stream: 3, events: true, hash: 5, seq: 6, payload: undefined });
  assert.equal(gh.parseFromPlayer(Buffer.from([2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])), null);
  assert.equal(gh.checkTicket(null), true);
});

test("candidates: LAN addresses first, then this PC", () => {
  const c = gh.localCandidates(4000, { eth0: [{ family: "IPv4", internal: false, address: "192.168.1.9" }], lo: [{ family: "IPv4", internal: true, address: "127.0.0.1" }] });
  assert.deepEqual(c, ["192.168.1.9:4000", "127.0.0.1:4000"]);
});

test("the server build: only its own folder, checked against the signed manifest", async () => {
  const { privateKey, publicKey } = crypto.generateKeyPairSync("ed25519");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(12);
  process.env.LLAMBLE_TRUST_STORE_KEY = raw.toString("hex"); // this test's own "Store"
  const exe = Buffer.from("#!/bin/sh\necho hi\n");
  const pck = Buffer.from("data");
  const sha = (b) => crypto.createHash("sha256").update(b).digest("hex");
  const files = {
    "server/linux/srv": { sha256: sha(exe), size: exe.length },
    "server/linux/srv.pck": { sha256: sha(pck), size: pck.length },
    "client/web/index.html": { sha256: sha(Buffer.from("x")), size: 1 },
  };
  const m = { id: "p", version: "1", files, server: { type: "player_hosted", builds: { "linux-x64": "server/linux/srv" } } };
  const mb = Buffer.from(JSON.stringify(m));
  const sig = crypto.sign(null, mb, privateKey).toString("hex");
  const served = [];
  const srv = http.createServer((q, r) => {
    served.push(q.url);
    const base = "/games/play/tok/";
    if (q.url === "/api/games/store-key") return r.end(JSON.stringify({ key: raw.toString("hex") }));
    if (q.url === base + "llamble-game.json") return r.end(mb);
    if (q.url === base + "llamble-game.sig") return r.end(sig);
    if (q.url === base + "server/linux/srv") return r.end(exe);
    if (q.url === base + "server/linux/srv.pck") return r.end(pck);
    r.statusCode = 404;
    r.end();
  });
  await new Promise((res) => srv.listen(0, "127.0.0.1", res));
  const server = `http://127.0.0.1:${srv.address().port}`;
  const cacheRoot = fs.mkdtempSync(path.join(os.tmpdir(), "gh-"));
  try {
    const got = await gh.prepareServer({ server, base: "/games/play/tok/", pkg: "p", version: "1", platform: "linux-x64", kind: "rt", cacheRoot });
    assert.ok(got.entry.endsWith(path.join("server", "linux", "srv")));
    assert.equal(fs.readFileSync(got.entry, "utf8"), exe.toString());
    assert.ok(!served.some((u) => u.includes("client/")), "never the client build");
    // a wrong signature: nothing runs
    await assert.rejects(gh.prepareServer({ server, base: "/games/play/tok/", pkg: "other", version: "1", platform: "linux-x64", kind: "rt", cacheRoot }), /different game/);
    assert.throws(() => gh.serverFiles(m, "windows-x64", "rt"), /no server for this computer/);
  } finally {
    srv.close();
  }
});

test("hosting: direct players get their snaps from here, relayed ones through the Llamble", async (t) => {
  const sent = [];
  const agent = new gh.HostAgent({
    send: (op, data) => sent.push({ op, data }),
    prepare: async () => ({ entry: FAKE, dir: path.dirname(FAKE) }),
    spawn: (exe) => spawn("python3", [exe], { stdio: ["pipe", "pipe", "pipe"] }),
    bind: "127.0.0.1",
    candidates: (port) => [`127.0.0.1:${port}`],
  });
  const port = await agent.listen();
  t.after(() => agent.close());
  agent.ready("linux-x64");
  assert.deepEqual(sent[0], { op: "game_host_ready", data: { platform: "linux-x64", host: true, direct: true, candidates: [`127.0.0.1:${port}`] } });
  // the Llamble starts the server on this PC and talks to it in lines
  agent.onEvent({ op: "start", proc: 7, kind: "rt", package: "p", version: "1", base: "/x/", platform: "linux-x64", ticket: null });
  const line = (v) => agent.onEvent({ op: "line", proc: 7, line: JSON.stringify(v) });
  line({ op: "hello", protocol: "llamble-rt/1", id: 1 });
  await until(() => sent.find((s) => s.op === "game_host_line" && JSON.parse(s.data.line).id === 1), "hello answer");
  line({ op: "create", id: 2, match: "M", game: "race", options: {}, settings: {}, slots: [{ slot: 0, name: "a" }, { slot: 1, name: "b" }] });
  line({ op: "join", id: 3, match: "M", conn: "cA", slot: 0, name: "a" });
  line({ op: "join", id: 4, match: "M", conn: "cB", slot: 1, name: "b" });
  line({ op: "join", id: 5, match: "M", conn: "cS", slot: null, name: "s" });
  // cA may connect direct; cS (a spectator) is never offered
  agent.onEvent({ op: "expect", proc: 7, match: "M", conn: "cA", key: "k1", slot: 0 });
  agent.onEvent({ op: "expect", proc: 7, match: "M", conn: "cS", key: "k2", slot: null });

  // a wrong key is refused
  const bad = new gh.DirectLink({ match: "M", conn: "cA", key: "nope", candidates: [`127.0.0.1:${port}`] }, {});
  assert.equal(await bad.open(), false);
  assert.ok(!sent.some((s) => s.op === "game_host_direct"));

  const got = [];
  const bins = [];
  let down = false;
  const link = new gh.DirectLink({ match: "M", conn: "cA", key: "k1", candidates: ["127.0.0.1:1", `127.0.0.1:${port}`], ticket: null }, {
    msg: (m) => got.push(m),
    bin: (b) => bins.push(b),
    down: () => (down = true),
  });
  assert.equal(await link.open(), true, "the second address works");
  await until(() => sent.find((s) => s.op === "game_host_direct" && s.data.on), "direct up");
  // until the Llamble says ok, nothing goes direct
  const before = got.length;
  await sleep(250);
  assert.equal(got.length, before);
  agent.onEvent({ op: "direct_ok", match: "M", conn: "cA" });
  await until(() => got.find((m) => m.op === "rt_snap" && m.session === "M" && m.d && "secret" in m.d), "cA's own snaps (with its secret) from the host");
  // the relay still gets snaps for "players" (cB is relayed) ...
  const n0 = sent.length;
  await until(() => sent.slice(n0).find((s) => s.op === "game_host_line" && JSON.parse(s.data.line).to === "players"), "players snaps to the relay");
  // ... but not the snaps only cA gets (its secret)
  await sleep(300);
  assert.ok(!sent.slice(n0).some((s) => s.op === "game_host_line" && JSON.parse(s.data.line).to === "cA"), "cA's own snaps never go through the Llamble");

  // cA's inputs go straight into the server
  link.send({ op: "rt_input", session: "M", seq: 1, d: { dx: 2 } });
  link.send({ op: "rt_send", session: "M", d: { ask: "inputs" } });
  await until(() => got.find((m) => m.op === "rt_msg" && m.d && Array.isArray(m.d.inputs) && m.d.inputs.includes(1)), "the server saw the input");
  // someone else's session, or a slot that isn't theirs: dropped
  link.send({ op: "rt_input", session: "other", seq: 2, d: { dx: 1 } });
  link.send({ op: "rt_input", session: "M", seq: 3, slot: 1, d: { dx: 1 } });
  link.send({ op: "rt_send", session: "M", d: { ask: "inputs" } });
  await until(() => got.filter((m) => m.op === "rt_msg" && m.d && Array.isArray(m.d.inputs)).length >= 2, "second answer");
  const last = got.filter((m) => m.op === "rt_msg" && m.d && Array.isArray(m.d.inputs)).pop();
  assert.deepEqual(last.d.inputs, [1]);
  // binary: a reliable command and a binary snap stream
  const hdr = (reliable, payload) => {
    const b = Buffer.concat([Buffer.from([1, reliable ? 1 : 0, 0, 0]), Buffer.alloc(8), Buffer.from(payload)]);
    b.writeUInt32LE(gh.sessionHash("M"), 4);
    return b;
  };
  link.sendBin(hdr(true, "snaps"));
  await until(() => bins.find((b) => b[2] === 2 && b.readUInt32LE(4) === gh.sessionHash("M") && b.subarray(12).toString().startsWith("P")), "binary snaps from the host");

  // the spectator can't connect direct (no ok from the Llamble ever), and can't send
  // a dropped link: the Llamble hears it, the player goes back to the relay
  agent.onEvent({ op: "drop", match: "M", conn: "cA" });
  await until(() => down, "link down");
  await until(() => sent.find((s) => s.op === "game_host_direct" && !s.data.on), "direct off");
  // after the drop, cA's own snaps go through the Llamble again
  const n1 = sent.length;
  await until(() => sent.slice(n1).find((s) => s.op === "game_host_line" && JSON.parse(s.data.line).to === "cA"), "cA's snaps relayed again");

  // the Llamble stops the server: it exits
  agent.onEvent({ op: "stop", proc: 7 });
  await sleep(200);
  assert.equal(agent.procs.size, 0);
});
