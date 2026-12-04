#!/usr/bin/python3
# A tiny referee (protocol referee-jsonl/1) for the Games tests: tic-tac-toe on 9 cells.
# Options: {"clock": {"initial_s": N}} ends the game when the player to move runs out.
# Bots play the first empty cell. Views: every seat sees the same board; "legal" only for
# the seat to move (like real referees hide what isn't yours). Finished games carry per-player
# stats (marks, xp, fastest_win) and unlock "three_in_a_row" for a winner by three in a row.
# Teams: create's "teams" and "roles" show in every view's state (so tests can see them),
# and so do the ids of create's "addons" (the match's add-ons).
# Team voice: action {"type": "voice", "voice": ...} answers with voice_state (who is out) in
# the response; {"type": "voice_event", "voice": {...}} sends a voice_state event instead.
# Blobs: {"op": "blob"} answers share = the blob's kind when it's "all", "team" or "none"
# ("none" otherwise); the views list the blobs it heard about (and whether it got the bytes).
# Saves: "save" gives the table's board, turn and moves; "load" puts a table back from one
# (a player-hosted game moving to a new host reloads its shared save).
import json, sys, threading, time

tables = {}
lock = threading.Lock()
LINES = [(0,1,2),(3,4,5),(6,7,8),(0,3,6),(1,4,7),(2,5,8),(0,4,8),(2,4,6)]

def out(o):
    with lock:
        sys.stdout.write(json.dumps(o) + "\n"); sys.stdout.flush()

def outcome(t):
    return with_stats(t, plain_outcome(t))

def plain_outcome(t):
    if t.get("over"): return t["over"]
    c = t["cells"]
    for a, b, d in LINES:
        if c[a] is not None and c[a] == c[b] == c[d]:
            return {"winners": [c[a]], "reason": "three in a row", "points": []}
    if all(x is not None for x in c):
        return {"winners": [], "reason": "board full", "points": []}
    return None

def with_stats(t, o):
    if o is None: return None
    o = dict(o); w = o.get("winners", [])
    st = {}
    for s in (0, 1):
        d = {"marks": sum(1 for x in t["cells"] if x == s), "xp": 30 if s in w else 10}
        if s in w: d["fastest_win"] = t["moves"]
        st[str(s)] = d
    o["stats"] = st
    if o.get("reason") == "three in a row":
        o["unlocks"] = {str(w[0]): ["three_in_a_row"]}
    return o

def view(t, seat):
    o = outcome(t)
    to_act = [] if o else [t["turn"]]
    st = {"cells": t["cells"], "turn": t["turn"]}
    if t.get("teams") is not None:
        st["teams"] = t["teams"]; st["roles"] = t["roles"]
    if t.get("addons"):
        st["addons"] = [a["id"] for a in t["addons"]]
    if t.get("blobs"):
        st["blobs"] = t["blobs"]
    if t.get("loaded"):
        st["loaded"] = True
    if seat is not None and seat in to_act:
        st["legal"] = [i for i, x in enumerate(t["cells"]) if x is None]
    return {"protocol": 1, "game": "ttt", "seat": seat, "seats": 2, "to_act": to_act, "moves": t["moves"], "outcome": o, "state": st}

def views(t):
    return {"0": view(t, 0), "1": view(t, 1), "spectator": view(t, None)}

def play_bots(t, made):
    while outcome(t) is None and str(t["turn"]) in t["bots"]:
        cell = t["cells"].index(None)
        s = t["turn"]; t["cells"][cell] = s; t["turn"] = 1 - s; t["moves"] += 1; t["since"] = time.time()
        made.append({"seat": s, "action": {"type": "move", "cell": cell}})

def resp(t, rid, with_views):
    r = {"id": rid, "ok": True, "to_act": view(t, None)["to_act"], "outcome": outcome(t), "moves": t["moves"], "bot_moves": t.pop("made", [])}
    if with_views: r["views"] = views(t)
    return r

def clocks():
    while True:
        time.sleep(0.2)
        with lock:
            items = list(tables.items())
        for name, t in items:
            lim = (t["options"].get("clock") or {}).get("initial_s")
            if lim and outcome(t) is None and time.time() - t["since"] > lim:
                t["over"] = {"winners": [1 - t["turn"]], "reason": "time", "points": []}
                out({"event": "game_over", "table": name, "outcome": t["over"]})

threading.Thread(target=clocks, daemon=True).start()
for line in sys.stdin:
    try:
        m = json.loads(line)
    except Exception:
        out({"ok": False, "error": {"code": "bad_json", "message": "bad json"}}); continue
    rid, op = m.get("id"), m.get("op")
    try:
        if op == "hello":
            out({"id": rid, "ok": True, "protocol": 1, "games": ["ttt"], "tables": len(tables)})
        elif op == "create":
            t = {"cells": [None] * 9, "turn": 0, "moves": 0, "bots": {k: v for k, v in (m.get("bots") or {}).items()},
                 "options": m.get("options") or {}, "since": time.time(), "teams": m.get("teams"), "roles": m.get("roles"), "addons": m.get("addons")}
            made = []; play_bots(t, made); t["made"] = made
            tables[m["table"]] = t
            out(resp(t, rid, m.get("with_views")))
        elif op == "apply":
            t = tables[m["table"]]; seat = m["seat"]; a = m["action"]
            if a.get("type") == "voice":
                # team voice: who is out, in the response (nothing else changes)
                r = resp(t, rid, m.get("with_views")); r["voice_state"] = a["voice"]; out(r); continue
            if a.get("type") == "voice_event":
                # the same as an event of its own (a new round: everyone back)
                out({"id": rid, "ok": True, "to_act": view(t, None)["to_act"], "outcome": outcome(t), "moves": t["moves"], "bot_moves": []})
                out(dict({"event": "voice_state", "table": m["table"]}, **a["voice"])); continue
            if outcome(t) is not None:
                out({"id": rid, "ok": False, "error": {"code": "game_over", "message": "The game is over"}}); continue
            if a.get("type") == "resign":
                t["over"] = {"winners": [1 - seat], "reason": "resigned", "points": []}
            elif seat != t["turn"]:
                out({"id": rid, "ok": False, "error": {"code": "illegal", "message": "Not your turn"}}); continue
            elif a.get("type") == "move" and t["cells"][a.get("cell", -1)] is None if 0 <= a.get("cell", -1) < 9 else False:
                t["cells"][a["cell"]] = seat; t["turn"] = 1 - seat; t["moves"] += 1; t["since"] = time.time()
            else:
                out({"id": rid, "ok": False, "error": {"code": "illegal", "message": "That cell is taken"}}); continue
            made = []; play_bots(t, made); t["made"] = made
            out(resp(t, rid, m.get("with_views")))
        elif op == "hint":
            t = tables[m["table"]]
            out({"id": rid, "ok": True, "action": {"type": "move", "cell": t["cells"].index(None)}})
        elif op == "view":
            t = tables[m["table"]]
            out({"id": rid, "ok": True, "view": view(t, m.get("seat"))})
        elif op == "blob":
            t = tables[m["table"]]
            t.setdefault("blobs", []).append({"id": m["id"], "seat": m["seat"], "kind": m["kind"], "size": m["size"], "sha256": m["sha256"], "data": "data" in m})
            k = m["kind"]
            out({"id": rid, "ok": True, "share": k if k in ("all", "team", "none") else "none"})
        elif op == "save":
            t = tables[m["table"]]
            out({"id": rid, "ok": True, "save": {"cells": t["cells"], "turn": t["turn"], "moves": t["moves"], "options": t["options"]}, "bots": t["bots"]})
        elif op == "load":
            sv = m.get("save") or {}
            t = {"cells": sv.get("cells") or [None] * 9, "turn": sv.get("turn", 0), "moves": sv.get("moves", 0), "bots": m.get("bots") or {},
                 "options": sv.get("options") or {}, "since": time.time(), "teams": None, "roles": None, "made": [], "loaded": True}
            tables[m["table"]] = t
            out(resp(t, rid, m.get("with_views")))
        elif op == "close":
            tables.pop(m["table"], None); out({"id": rid, "ok": True})
        else:
            out({"id": rid, "ok": False, "error": {"code": "bad_request", "message": op}})
    except KeyError:
        out({"id": rid, "ok": False, "error": {"code": "no_table", "message": "no such table"}})
