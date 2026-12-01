#!/usr/bin/python3
# A tiny real-time game server (protocol llamble-rt/1) for the Games tests: every player has a
# dot on a line, inputs {"dx": n} move it, and the first to reach the goal (option "goal",
# default 5) wins. Snaps go out 10 times a second: the dots to "players" and "spectators",
# and a secret only the conn in slot 0 may see. Bots never move.
#
# Reliable messages (rt_send) drive the tests: {"ask": "inputs"} answers with the input seqs
# this conn got through, {"info": true} with the conn's joins and leaves, {"status": line},
# {"highlight": kind}, {"big": true} (a snap over the size cap, then a small one), {"err": true}
# (an error event), {"echo": x} (a message to everyone) and {"crash": true} (the process dies).
import json, os, sys, threading, time

lock = threading.RLock()
matches = {}
history = {}  # conn -> {"joins": [slot...], "leaves": [reason...], "inputs": [seq...]}


def out(o):
    with lock:
        sys.stdout.write(json.dumps(o) + "\n")
        sys.stdout.flush()


def log(s):
    sys.stderr.write("fake rt: " + s + "\n")
    sys.stderr.flush()


def h(conn):
    return history.setdefault(conn, {"joins": [], "leaves": [], "inputs": []})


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
        matches[mid] = nm
        log("create %s %s" % (mid, nm["phase"]))
        out({"id": rid, "ok": True})
        out({"event": "status", "match": mid, "line": "Race to %d" % nm["options"].get("goal", 5), "fields": {"mode": "race"}})
    elif op == "begin":
        if not m:
            out({"id": rid, "ok": False, "error": {"code": "no_match", "message": "no match"}}); return
        set_slots(m, r.get("slots") or [])
        m["phase"] = "play"; m["over"] = False; m["steps"] = {}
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
        out({"id": rid, "ok": True})
        snap_to(mid, m, c, full=True)
    elif op == "leave":
        if m: m["conns"].pop(r["conn"], None)
        h(r["conn"])["leaves"].append(r.get("reason"))
        out({"id": rid, "ok": True})
    elif op == "input":
        if not m: return
        c = r["conn"]; slot = m["conns"].get(c)
        h(c)["inputs"].append(r.get("seq"))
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
    elif op == "msg":
        if not m: return
        c = r["conn"]; d = r.get("d") or {}; slot = m["conns"].get(c)
        if d.get("crash"):
            log("boom"); sys.stderr.flush(); os._exit(3)
        if "ask" in d:
            out({"event": "msg", "match": mid, "to": c, "d": {"inputs": h(c)["inputs"]}})
        if d.get("info"):
            out({"event": "msg", "match": mid, "to": [c], "d": {"conn": c, "slot": slot, "joins": h(c)["joins"], "leaves": h(c)["leaves"], "phase": m["phase"]}})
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
