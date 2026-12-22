#!/usr/bin/python3
# A tiny app server for apps_test.py (protocol llamble-app/1, Llamble-SDK docs/APP_PROTOCOL.md):
# it answers requests with what Llamble sent, calls services when asked, pushes, keeps the
# membership events and storage ops it gets, copies uploads into its data folder, and can crash.
# For idle stops (apps_idle_test.py): "slow" answers after a while, "busy" says it's busy or done.
import json, os, socket, sys, threading, time

lock = threading.Lock()
waiting = {}
seq = [0]
state = {"data": None, "events": [], "storage": [], "kinds": []}


def send(msg):
    with lock:
        sys.stdout.write(json.dumps(msg) + "\n")
        sys.stdout.flush()


def call(service, params):
    with lock:
        seq[0] += 1
        cid = f"a{seq[0]}"
        ev = threading.Event()
        waiting[cid] = [ev, None]
    send({"op": "call", "id": cid, "service": service, "params": params})
    ev.wait(30)
    return waiting.pop(cid)[1]


def request(msg):
    m, p = msg["method"], msg.get("params") or {}
    if m == "echo":
        return {"from": msg["from"], "place": msg["place"], "door": msg["door"], "params": p, "uploads": msg.get("uploads")}
    if m == "env":
        return {"env": dict(os.environ), "argv": sys.argv[1:], "cwd": os.getcwd(), "data": state["data"]}
    if m == "net":
        try:
            socket.create_connection(("127.0.0.1", int(p["port"])), timeout=2).close()
            return {"connected": True}
        except OSError:
            return {"connected": False}
    if m == "files":
        # Llamble's database is two folders up from the data folder (<data>/app-data/<app>)
        def readable(path):
            try:
                open(path, "rb").read(16)
                return True
            except OSError:
                return False
        db = os.path.join(os.path.dirname(os.path.dirname(state["data"])), "llamble.db")
        own = os.path.join(state["data"], "probe")
        open(own, "w").write("ok"); os.remove(own)
        return {"db": readable(db), "environ": readable("/proc/%d/environ" % os.getppid()), "own_data": True}
    if m == "keep_upload":
        u = msg["uploads"][0]
        os.makedirs(os.path.join(state["data"], "photos"), exist_ok=True)
        data = open(u["path"], "rb").read()
        open(os.path.join(state["data"], "photos", u["id"]), "wb").write(data)
        return {"size": len(data), "mime": u["mime"], "name": u["name"]}
    if m == "svc":
        return call(p["service"], p.get("params") or {})
    if m == "push":
        send({"op": "push", "to": p["to"], "event": p.get("event", "ping"), "data": p.get("data")})
        return {}
    if m == "log":
        send({"op": "log", "level": "info", "message": p.get("text", "")})
        print("not json, just output", flush=True)
        return {}
    if m == "events":
        return {"events": state["events"], "storage": state["storage"]}
    if m == "fail":
        raise PermissionError("kid_blocked")
    if m == "crash":
        os._exit(3)
    if m == "slow":
        time.sleep(float(p.get("seconds", 1)))
        return {"slept": p.get("seconds", 1), "pid": os.getpid()}
    if m == "busy":
        send({"op": "busy", "busy": bool(p.get("busy"))})
        return {}
    if m == "pid":
        return {"pid": os.getpid()}
    raise ValueError("unknown method " + m)


def handle(msg):
    op = msg.get("op")
    if op == "request":
        try:
            send({"op": "reply", "id": msg["id"], "ok": True, "result": request(msg)})
        except PermissionError as e:
            send({"op": "reply", "id": msg["id"], "ok": False, "error": {"code": str(e), "message": "Kids can't do that."}})
        except Exception as e:  # noqa: BLE001
            send({"op": "reply", "id": msg["id"], "ok": False, "error": {"code": "bad_request", "message": str(e)}})
    elif op in ("place_changed", "place_closed", "person_removed"):
        state["events"].append(msg)
    elif op == "storage.usage":
        send({"op": "reply", "id": msg["id"], "ok": True, "result": {"kinds": {k: {"bytes": 10, "items": 1} for k in state["kinds"]}, "kept": {"bytes": 0, "items": 0}}})
    elif op in ("storage.erase", "storage.purge"):
        state["storage"].append(msg)
        send({"op": "reply", "id": msg["id"], "ok": True, "result": {"erased" if op == "storage.erase" else "purged": 1}})
    elif op == "storage.export":
        d = os.path.join(state["data"], "exports")
        os.makedirs(d, exist_ok=True)
        open(os.path.join(d, msg["person"] + ".json"), "w").write(json.dumps({"person": msg["person"], "notes": ["hi"]}))
        send({"op": "reply", "id": msg["id"], "ok": True, "result": {"path": "exports/" + msg["person"] + ".json"}})


for line in sys.stdin:
    msg = json.loads(line)
    op = msg.get("op")
    if op == "hello":
        state["data"] = msg["data_dir"]
        os.makedirs(state["data"], exist_ok=True)
        open(os.path.join(state["data"], "hello.json"), "w").write(json.dumps(msg))
        state["kinds"] = list(msg["storage_keep"].keys())
        send({"op": "ready", "storage_kinds": state["kinds"]})
    elif op == "reply":
        with lock:
            w = waiting.get(msg["id"])
        if w:
            w[1] = msg
            w[0].set()
    elif op == "shutdown":
        open(os.path.join(state["data"], "shutdown.txt"), "a").write("bye\n")
        sys.exit(0)
    else:
        threading.Thread(target=handle, args=(msg,), daemon=True).start()
