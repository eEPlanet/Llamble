// Demo: a player-hosted real-time game, end to end, with the desktop app's real host agent
// (client/electron/gamehost.cjs). Run by games_hosted_test.py (or by hand against a test
// Llamble set to "Players host", LLAMBLE_GAME_HOST_PLATFORMS=linux-x64):
//   node tests/hosted_demo.cjs http://127.0.0.1:8099 '{"host": TOKEN, "direct": TOKEN, "relayed": TOKEN, "package": "demo.race"}'
//
// - "host": a player whose app hosts. Its agent downloads the game's server build from the
//   Llamble (checked against the store's signature), starts it, and passes its lines over the
//   gateway. The test game is tests/fake_rt_server.py (llamble-rt/1: dots race to a goal).
// - "direct": a player whose app links straight to the host (a member of this Llamble).
// - "relayed": a player with "Always use the relay": everything goes through the Llamble.
// Both play the same match; the direct player's snaps come from the host, the relayed
// player's from the Llamble. The direct player wins; the result is "hosted by a player".
const path = require("path");
const gh = require(path.join(__dirname, "..", "client", "electron", "gamehost.cjs"));

const B = process.argv[2];
const T = JSON.parse(process.argv[3]);
const PKG = T.package;
const log = (...a) => console.log("[demo]", ...a);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(pred, what, ms = 10000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = pred();
    if (v) return v;
    await sleep(25);
  }
  throw new Error("timed out waiting for " + what);
}

async function call(token, msg) {
  const r = await fetch(B + "/api/games/call", { method: "POST", headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" }, body: JSON.stringify({ package: PKG, msg }) });
  return r.json();
}

/** A signed-in app's gateway connection. */
async function gateway(token, name) {
  const ws = new WebSocket(B.replace("http", "ws") + "/api/gateway?access_token=" + encodeURIComponent(token));
  const ev = [];
  const handlers = [];
  await new Promise((res, rej) => {
    ws.onopen = res;
    ws.onerror = rej;
  });
  ws.onmessage = (e) => {
    if (typeof e.data !== "string") return;
    const m = JSON.parse(e.data);
    if (!m.t || m.t === "READY" || m.t === "PONG") return;
    ev.push(m);
    for (const h of handlers) h(m);
  };
  return {
    name,
    ev,
    on: (h) => handlers.push(h),
    send: (op, data) => ws.send(JSON.stringify({ op, ...data })),
    close: () => ws.close(),
    game: () => ev.filter((m) => m.t === "GAME").map((m) => m.d.msg),
    rt: () => ev.filter((m) => m.t === "GAME_RT").map((m) => m.d.msg),
  };
}

(async () => {
  const host = await gateway(T.host, "host");
  const dx = await gateway(T.direct, "direct");
  const rl = await gateway(T.relayed, "relayed");

  // ---- the host's app: the real agent, downloading and running the game's server
  const agent = new gh.HostAgent({
    send: (op, data) => host.send(op, data),
    server: B,
    cacheRoot: require("fs").mkdtempSync(path.join(require("os").tmpdir(), "llamble-demo-")),
    bind: "127.0.0.1",
    candidates: (port) => [`127.0.0.1:${port}`],
  });
  const port = await agent.listen();
  host.on((m) => m.t === "GAME_HOST" && agent.onEvent(m.d));
  agent.ready("linux-x64");
  log(`host agent listening on 127.0.0.1:${port}`);

  // ---- the direct player's app: can link (it says so), and takes the host's offer
  dx.send("game_host_ready", { platform: "linux-x64", host: false, direct: true, candidates: [] });
  const viaLink = [];
  let link = null;
  let direct = false;
  dx.on(async (m) => {
    if (m.t !== "GAME_LINK") return;
    if (m.d.op === "offer") {
      log(`direct player offered a link to ${m.d.candidates.join(", ")}`);
      link = new gh.DirectLink(m.d, { msg: (x) => viaLink.push(x), down: () => dx.send("game_link_lost", { match: m.d.match }) });
      log(`direct link ${(await link.open()) ? "up" : "failed (relay)"}`);
    } else if (m.d.op === "use") {
      direct = m.d.link === "direct";
      log(`direct player now uses: ${m.d.link}`);
    }
  });
  rl.on((m) => m.t === "GAME_LINK" && m.d.op === "use" && log(`relayed player uses: ${m.d.link} (${m.d.reason})`));

  // ---- the lobby: the host starts it, both players join
  await sleep(300);
  let r = await call(T.host, { op: "host", game: "race" });
  if (!r.ok) throw new Error("host: " + JSON.stringify(r));
  const lobby = (await until(() => host.game().find((x) => x.op === "lobby" && x.lobby.id), "lobby")).lobby.id;
  for (const p of [T.direct, T.relayed]) {
    await call(p, { op: "join", id: lobby });
    await call(p, { op: "ready", on: true });
  }
  r = await call(T.host, { op: "start" });
  if (!r.ok) throw new Error("start: " + JSON.stringify(r));
  const sid = (await until(() => dx.game().find((x) => x.op === "start"), "start")).session;
  log(`match ${sid} started on the host's PC (the Llamble runs no game server)`);
  const sv = await (await fetch(B + "/api/games/servers", { headers: { Authorization: "Bearer " + T.admin } })).json().catch(() => null);
  if (sv && sv.servers) log(`this game's servers: ${sv.servers.filter((s) => s.package === PKG).map((s) => s.kind + " on the host's PC").join(", ")}`);

  // ---- the direct player goes direct; the relayed one stays on the relay
  await until(() => direct, "direct player switched to the direct link");
  await until(() => viaLink.find((x) => x.op === "rt_snap" && x.session === sid), "snaps over the direct link");
  const relayedSnap = await until(() => rl.rt().find((x) => x.op === "rt_snap" && x.session === sid), "snaps through the relay");
  log(`direct player: snaps from the host (tick ${viaLink.filter((x) => x.op === "rt_snap").pop().tick}); relayed player: snaps from the Llamble (tick ${relayedSnap.tick})`);
  const before = dx.rt().filter((x) => x.op === "rt_snap").length;
  await sleep(600);
  const after = dx.rt().filter((x) => x.op === "rt_snap").length;
  if (after !== before) throw new Error("the relay still sends the direct player snaps");

  // ---- both play: the relayed player's inputs go through the Llamble, the direct one's straight in
  rl.send("game_rt", { package: PKG, msg: { op: "rt_input", session: sid, seq: 1, d: { dx: 1 } } });
  await until(() => viaLink.find((x) => x.op === "rt_snap" && x.d && x.d.dots && Object.values(x.d.dots).includes(1)), "the direct player sees the relayed player move");
  log("the relayed player moved (input through the Llamble's relay to the host)");
  link.send({ op: "rt_input", session: sid, seq: 1, d: { dx: 9 } });
  const ended = await until(() => rl.game().find((x) => x.op === "ended"), "the match ends");
  log(`ended: winners ${JSON.stringify(ended.outcome.winners)} (${ended.outcome.reason})`);
  const stats = await until(() => dx.game().find((x) => x.op === "stats"), "stats");
  if (stats.hosted_by_player !== true || stats.verified !== false) throw new Error("stats not marked hosted by a player");
  log(`stats: hosted by a player, verified ${stats.verified}`);

  link.close();
  for (const p of [T.host, T.direct, T.relayed]) await call(p, { op: "leave" });
  agent.close();
  for (const g of [host, dx, rl]) g.close();
  log("done");
  process.exit(0);
})().catch((e) => {
  console.error("[demo] FAILED:", e && e.stack ? e.stack : e);
  process.exit(1);
});
