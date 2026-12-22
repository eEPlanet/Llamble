#!/usr/bin/python3
# A tiny real-time game server (protocol llamble-rt/1) for the Games tests: every player has a
# dot on a line, inputs {"dx": n} move it, and the first to reach the goal (option "goal",
# default 5) wins. Snaps go out 10 times a second: the dots to "players" and "spectators",
# and a secret only the conn in slot 0 may see. Bots never move.
#
# Reliable messages (rt_send) drive the tests: {"ask": "inputs"} answers with the input seqs
# this conn got through, {"info": true} with the conn's joins and leaves, {"status": line},
# {"highlight": kind}, {"big": true} (a snap over the size cap, then a small one), {"err": true}
# (an error event), {"echo": x} (a message to everyone), {"voice": {slot?, state}} (a voice_state
# event: a player out or back in, no slot for a new round) and {"crash": true} (the process dies).
#
# Binary frames (b, base64) and streams: binary inputs are only counted per stream. A binary
# rt_send is a command in text: "ask" (a binary answer with the input seqs per stream and the
# last payload per stream), "snaps" (binary snaps on stream 2 from now on), "echo:<x>" (to
# everyone, from the sender's slot), "team" (to the sender's team), "standings" (two at once:
# only one gets through a second), "kick" (flag the sender), "log:<text>", "net" (try to reach
# the network: answers "net:open" or "net:blocked"), "files" (try to read Llamble's database and
# Llamble's own environment, and write to its scratch folder: "files:locked" when it can't read
# them and can write, "files:open" when it can read them, else "files:broken"), "ignore_stop" (the next stop gets no ended),
# "big" (a binary snap over 16 KB), "full" (a binary full snap). Stop ends the match with
# reason "stopped". Blobs are shared by their kind (all, team or none). {"info": true} also
# shows create's teams, slots and rates, each join's team and role, the blobs heard about and
# the rates ops received.
#
# Rates and netcode (no pacing in Llamble): {"fast": {hz, n, stream}} sends n snaps to the
# sender at hz; {"burst": {n, stream}} n snaps at once; {"flood": {n, streams, size, to?}}
# binary snaps of `size` bytes on several streams at 100 rounds a second to a conn (default the
# sender), then a reliable "flood-done"; {"perf": {...}} a perf event for the match;
# {"ask": "events"} the one-shot events, the input count and the last d per stream.
#
# Speech (SPEECH_PROTOCOL.md): {"speech": [events]} sends each one for the match (voice_style,
# say, say_many, play, cancel, voice_progress_ask, media_play, media_stop; "match" filled in);
# {"ask": "voice"} answers with every voice_ready, voice_failed, voice_status, voice_progress
# and voice_lobby the match got. In a lobby (voice_lobby, before the match), it makes each
# player's name ahead: line "name-<name>", "<name> is here!".
#
# Player-hosted (handing a match to a new host): {"checkpoint": true} sends a checkpoint event
# with the match's state (dots, steps, tick); `handoff` answers with the same state; `create`
# with `resume` picks the match up from such a state ({"info": true} shows "resumed").
import base64, json, os, socket, sys, threading, time

lock = threading.RLock()
matches = {}
history = {}  # conn -> {"joins": [slot...], "leaves": [reason...], "inputs": [seq...]}
voice_log = {}  # match -> the speech ops it got from Llamble
named = {}  # match -> names said in its lobby


def out(o):
    with lock:
        sys.stdout.write(json.dumps(o) + "\n")
        sys.stdout.flush()


def log(s):
    sys.stderr.write("fake rt: " + s + "\n")
    sys.stderr.flush()


def h(conn):
    return history.setdefault(conn, {"joins": [], "leaves": [], "inputs": [], "teams": [], "bin": {}, "last": {}, "events": {}, "count": {}, "lastd": {}, "bin_events": {}})


def files_probe():
    """files:locked | files:open | files:broken (see "files" above)"""
    def readable(path):
        try:
            open(path, "rb").read(16)
            return True
        except OSError:
            return False
    data = os.path.abspath(os.path.join(os.getcwd(), "..", "..", "..", ".."))
    seen = [n for n, path in (("db", os.path.join(data, "llamble.db")), ("environ", "/proc/%d/environ" % os.getppid())) if readable(path)]
    try:
        t = os.path.join(os.environ.get("TMPDIR", "/nonexistent"), "probe")
        open(t, "w").write("ok"); os.remove(t); scratch = True
    except OSError:
        scratch = False
    return "files:open:" + ",".join(seen) if seen else ("files:locked" if scratch else "files:broken")

def b64(b):
    return base64.b64encode(b).decode()


def snap_to(mid, m, to, full=False, extra=None):
    d = {"dots": m["dots"], "phase": m["phase"]}
    if extra: d.update(extra)
    e = {"event": "snap", "match": mid, "to": to, "tick": m["tick"], "d": d}
    if full: e["full"] = True
    out(e)


def slot_conn(m, slot):
    for c, s in m["conns"].items():
        if s == slot: return c
    return None


def snapper():
    while True:
        time.sleep(0.1)
        with lock:
            for mid, m in list(matches.items()):
                m["tick"] += 1
                snap_to(mid, m, "players")
                snap_to(mid, m, "spectators", extra={"spec": True})
                c = slot_conn(m, 0)
                if c: snap_to(mid, m, c, extra={"secret": m["tick"]})
                if m.get("bin"):
                    out({"event": "snap", "match": mid, "to": "players", "tick": m["tick"], "stream": 2, "b": b64(b"P%d" % m["tick"])})
                    out({"event": "snap", "match": mid, "to": "spectators", "tick": m["tick"], "stream": 2, "b": b64(b"S%d" % m["tick"])})


def set_slots(m, slots):
    m["slots"] = {s["slot"]: s for s in slots}
    m["dots"] = {str(s["slot"]): 0 for s in slots}


def handle(r):
    rid, op = r.get("id"), r.get("op")
    mid = r.get("match")
    m = matches.get(mid)
    if op == "hello":
        out({"id": rid, "ok": True, "protocol": "llamble-rt/1", "engine": "fake"})
    elif op == "create":
        nm = {"game": r["game"], "options": r.get("options") or {}, "settings": r.get("settings") or {}, "conns": {}, "tick": 0,
              "phase": r.get("phase") or "play", "over": False, "steps": {}, "world": r.get("phase") == "lobby"}
        set_slots(nm, r.get("slots") or [])
        nm["create"] = {"teams": r.get("teams"), "slots": r.get("slots"), "tick_hz": r.get("tick_hz"), "snap_hz": r.get("snap_hz"), "input_hz": r.get("input_hz")}
        nm["rates"] = []
        nm["blobs"] = []
        res = r.get("resume")
        if isinstance(res, dict):
            nm["dots"].update(res.get("dots") or {}); nm["steps"] = res.get("steps") or {}; nm["tick"] = res.get("tick") or 0
            nm["resumed"] = True
        matches[mid] = nm
        log("create %s %s" % (mid, nm["phase"]))
        out({"id": rid, "ok": True})
        out({"event": "status", "match": mid, "line": "Race to %d" % nm["options"].get("goal", 5), "fields": {"mode": "race"}})
    elif op == "begin":
        if not m:
            out({"id": rid, "ok": False, "error": {"code": "no_match", "message": "no match"}}); return
        set_slots(m, r.get("slots") or [])
        m["phase"] = "play"; m["over"] = False; m["steps"] = {}
        m["begin"] = {"tick_hz": r.get("tick_hz"), "snap_hz": r.get("snap_hz"), "input_hz": r.get("input_hz")}
        out({"id": rid, "ok": True})
        for c in m["conns"]:
            snap_to(mid, m, c, full=True)
    elif op == "join":
        if not m:
            out({"id": rid, "ok": False, "error": {"code": "no_match", "message": "no match"}}); return
        c = r["conn"]
        m["conns"][c] = r.get("slot")
        if r.get("slot") is not None and str(r["slot"]) not in m["dots"]:
            m["dots"][str(r["slot"])] = 0
            m["slots"][r["slot"]] = {"slot": r["slot"], "name": r.get("name")}
        h(c)["joins"].append(r.get("slot"))
        h(c)["teams"].append([r.get("team"), r.get("role")])
        m.setdefault("team_of", {})[c] = r.get("team")
        out({"id": rid, "ok": True})
        snap_to(mid, m, c, full=True)
    elif op == "leave":
        if m: m["conns"].pop(r["conn"], None)
        h(r["conn"])["leaves"].append(r.get("reason"))
        out({"id": rid, "ok": True})
    elif op == "input":
        if not m: return
        c = r["conn"]; slot = m["conns"].get(c)
        if "b" in r:
            st = str(r.get("stream", 0))
            h(c)["bin"].setdefault(st, []).append(r.get("seq"))
            h(c)["last"][st] = base64.b64decode(r["b"]).decode("latin-1")
            if r.get("has_events"): h(c)["bin_events"].setdefault(st, []).append(r.get("seq"))
            return
        h(c)["inputs"].append(r.get("seq"))
        st = str(r.get("stream", 0))
        h(c)["events"].setdefault(st, []).extend(r.get("events") or [])
        h(c)["count"][st] = h(c)["count"].get(st, 0) + 1
        h(c)["lastd"][st] = r.get("d")
        if slot is None or m["phase"] != "play" or m["over"]: return
        dx = (r.get("d") or {}).get("dx", 0)
        if not dx: return
        k = str(slot)
        m["dots"][k] = m["dots"].get(k, 0) + dx
        m["steps"][k] = m["steps"].get(k, 0) + 1
        if m["dots"][k] >= m["options"].get("goal", 5):
            m["over"] = True
            n = max([int(x) for x in m["dots"]] + [0]) + 1
            out({"event": "highlight", "match": mid, "conn": c, "kind": "finish", "weight": 3})
            out({"event": "ended", "match": mid, "outcome": {
                "winners": [slot], "reason": "goal", "points": [m["dots"].get(str(i), 0) for i in range(n)], "mode": "race",
                "stats": {k: {"steps": m["steps"][k], "bogus": 1}},
                "unlocks": {k: ["speedy", "first_win"]}}})
            if m["world"]:
                m["phase"] = "lobby"
    elif op == "msg" and "b" in r:
        if not m: return
        c = r["conn"]; slot = m["conns"].get(c); st = r.get("stream", 0)
        cmd = base64.b64decode(r["b"]).decode("latin-1")
        if cmd == "ask":
            out({"event": "msg", "match": mid, "to": c, "stream": st, "b": b64(json.dumps({"bin": h(c)["bin"], "last": h(c)["last"], "bin_events": h(c)["bin_events"]}).encode())})
        elif cmd == "snaps":
            m["bin"] = True
        elif cmd.startswith("echo:"):
            out({"event": "msg", "match": mid, "to": "all", "stream": st, "from": slot, "b": b64(cmd.encode())})
        elif cmd == "team":
            out({"event": "msg", "match": mid, "to": {"team": m.get("team_of", {}).get(c)}, "b": b64(b"team-hello")})
        elif cmd == "standings":
            rows = [{"team": 0, "pos": 1, "time_ms": 312004, "name": "x" * 60}, {"team": 1, "pos": 2, "time_ms": 315000}]
            out({"event": "standings", "match": mid, "rows": rows})
            out({"event": "standings", "match": mid, "rows": [{"team": 1, "pos": 1}]})
        elif cmd == "kick":
            out({"event": "kick", "match": mid, "slot": slot, "reason": "impossible_speed"})
        elif cmd.startswith("log:"):
            out({"event": "log", "match": mid, "level": "warn", "text": cmd[4:]})
        elif cmd == "net":
            try:
                socket.create_connection(("127.0.0.1", 8099), timeout=1).close(); res = "net:open"
            except Exception:
                res = "net:blocked"
            out({"event": "msg", "match": mid, "to": c, "b": b64(res.encode())})
        elif cmd == "files":
            out({"event": "msg", "match": mid, "to": c, "b": b64(files_probe().encode())})
        elif cmd == "ignore_stop":
            m["ignore_stop"] = True
        elif cmd == "big":
            out({"event": "snap", "match": mid, "to": c, "tick": m["tick"], "stream": 3, "b": b64(b"x" * 20000)})
            out({"event": "msg", "match": mid, "to": c, "b": b64(b"after_big")})
        elif cmd == "full":
            out({"event": "snap", "match": mid, "to": c, "tick": 77, "stream": 1, "full": True, "b": b64(b"FULL")})
    elif op == "msg":
        if not m: return
        c = r["conn"]; d = r.get("d") or {}; slot = m["conns"].get(c)
        if d.get("crash"):
            log("boom"); sys.stderr.flush(); os._exit(3)
        if d.get("ask") == "voice":
            out({"event": "msg", "match": mid, "to": c, "d": {"voice": voice_log.get(mid, [])}})
        elif d.get("ask") == "events":
            out({"event": "msg", "match": mid, "to": c, "d": {"events": h(c)["events"], "count": h(c)["count"], "lastd": h(c)["lastd"],
                                                                "bin": h(c)["bin"], "bin_events": h(c)["bin_events"]}})
        elif "ask" in d:
            out({"event": "msg", "match": mid, "to": c, "d": {"inputs": h(c)["inputs"]}})
        if "fast" in d:
            f = d["fast"]
            def fast(mid=mid, c=c, f=f):
                for i in range(f["n"]):
                    out({"event": "snap", "match": mid, "to": c, "tick": i, "stream": f.get("stream", 1), "d": {"fast": i}})
                    time.sleep(1.0 / f["hz"])
            threading.Thread(target=fast, daemon=True).start()
        if "burst" in d:
            f = d["burst"]
            for i in range(f["n"]):
                out({"event": "snap", "match": mid, "to": c, "tick": i, "stream": f.get("stream", 3), "d": {"burst": i}})
        if "flood" in d:
            f = d["flood"]
            def flood(mid=mid, to=f.get("to") or c, f=f):
                pad = b"z" * f["size"]
                for i in range(f["n"]):
                    for st in range(f["streams"]):
                        out({"event": "snap", "match": mid, "to": to, "tick": i, "stream": st, "b": b64(b"F%d:%d:" % (st, i) + pad)})
                    time.sleep(0.01)
                out({"event": "msg", "match": mid, "to": to, "d": {"flood": "done"}})
            threading.Thread(target=flood, daemon=True).start()
        if d.get("checkpoint"):
            out({"event": "checkpoint", "match": mid, "state": {"dots": m["dots"], "steps": m["steps"], "tick": m["tick"]}})
        if "perf" in d:
            out(dict({"event": "perf", "match": mid}, **d["perf"]))
        if d.get("info"):
            out({"event": "msg", "match": mid, "to": [c], "d": {"conn": c, "slot": slot, "joins": h(c)["joins"], "leaves": h(c)["leaves"], "phase": m["phase"],
                                                                "teams": h(c)["teams"], "create": m.get("create"), "blobs": m.get("blobs"),
                                                                "rates": m.get("rates"), "begin": m.get("begin"), "resumed": m.get("resumed", False)}})
        if "status" in d:
            out({"event": "status", "match": mid, "line": d["status"], "fields": d.get("fields", {"mode": "race"})})
        if "highlight" in d:
            out({"event": "highlight", "match": mid, "conn": c, "kind": d["highlight"], "weight": 2})
        if d.get("big"):
            snap_to(mid, m, c, extra={"big": "x" * 20000})
            out({"event": "msg", "match": mid, "to": c, "d": {"after_big": True}})
        if d.get("err"):
            out({"event": "error", "match": mid, "conn": c, "code": "nope", "message": "Not now"})
        if "echo" in d:
            out({"event": "msg", "match": mid, "to": "all", "d": {"echo": d["echo"], "from_slot": slot}})
        for e in d.get("speech") or []:
            out(dict(e, match=mid))
        if "voice" in d:
            # team voice: a player is out ({"slot", "state"}), or everyone is back ({"state": "alive"})
            out(dict({"event": "voice_state", "match": mid}, **d["voice"]))
    elif op == "handoff":
        if not m:
            out({"id": rid, "ok": False, "error": {"code": "no_match", "message": "no match"}}); return
        out({"id": rid, "ok": True, "state": {"dots": m["dots"], "steps": m["steps"], "tick": m["tick"]}})
    elif op == "stop":
        out({"id": rid, "ok": True})
        if m and not m.get("ignore_stop"):
            m["over"] = True
            out({"event": "ended", "match": mid, "outcome": {"winners": [], "reason": "stopped", "by": r.get("by")}})
    elif op == "blob":
        if m is not None:
            m["blobs"].append({"id": r["id"], "kind": r["kind"], "slot": r.get("slot"), "size": r["size"], "data": "data" in r})
            k = r["kind"]
            out({"event": "blob_share", "match": mid, "id": r["id"], "share": k if k in ("all", "team", "none") else "none"})
    elif op == "rates":
        # the instance lowered the rates (auto): run at them from now on
        if m is not None:
            m["rates"].append({"tick_hz": r.get("tick_hz"), "snap_hz": r.get("snap_hz"), "input_hz": r.get("input_hz")})
        out({"id": rid, "ok": True})
    elif op in ("voice_ready", "voice_failed", "voice_status", "voice_progress"):
        # speech answers: one-way, no reply
        voice_log.setdefault(mid, []).append(r)
    elif op == "voice_lobby":
        # the lobby is waiting: say the players' names ahead, for the match that will have this id
        voice_log.setdefault(mid, []).append(r)
        if not r.get("closed"):
            for p in r.get("players") or []:
                n = p.get("name")
                if n and n not in named.setdefault(mid, set()):
                    named[mid].add(n)
                    out({"event": "say", "match": mid, "line": "name-" + n, "text": n + " is here!", "priority": "ahead"})
    elif op == "close":
        matches.pop(mid, None)
        out({"id": rid, "ok": True})
    elif op == "list":
        out({"id": rid, "ok": True, "matches": [{"match": k, "game": v["game"], "conns": len(v["conns"]), "tick": v["tick"]} for k, v in matches.items()]})
    elif op == "shutdown":
        log("shutting down")
        out({"id": rid, "ok": True})
        sys.exit(0)
    else:
        out({"id": rid, "ok": False, "error": {"code": "bad_request", "message": "unknown op"}})


threading.Thread(target=snapper, daemon=True).start()
log("started")
for line in sys.stdin:
    try:
        r = json.loads(line)
    except Exception:
        log("bad json"); continue
    with lock:
        handle(r)
