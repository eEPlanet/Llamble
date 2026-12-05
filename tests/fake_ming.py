#!/usr/bin/env python3
# Stand-in for the Ming-3.0-tts Rust port's worker (`ming-tts-wgpu worker --model_path DIR
# --device DEV`): the same protocol (one JSON request per line on stdin; answers on stdout as
# "@@MING@@{json}" lines between log lines), no model. Writes a 44.1 kHz float WAV as long as
# the real one would be (65 ms a character) and takes RTF x that long to "make" it.
#   FAKE_MING_RTF_FILE  a file holding the real-time factor (default 0.05), read per request
#   FAKE_MING_LOG       every request, one JSON line each (and "start <device>")
#   FAKE_MING_NO_GPU=1  refuse any device but cpu (exit before ready)
import json, os, struct, sys, time

args = sys.argv[1:]
dev = args[args.index("--device") + 1] if "--device" in args else "cuda:0"
model = args[args.index("--model_path") + 1] if "--model_path" in args else ""
LOG = os.environ.get("FAKE_MING_LOG", "/tmp/fake_ming.log")


def log(o):
    with open(LOG, "a") as f:
        f.write((o if isinstance(o, str) else json.dumps(o, ensure_ascii=False)) + "\n")


def emit(o):
    sys.stdout.write("@@MING@@" + json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def rtf():
    try:
        return float(open(os.environ["FAKE_MING_RTF_FILE"]).read().strip())
    except Exception:
        return 0.05


def wav(path, seconds):
    n = int(44100 * seconds)
    data = struct.pack("<%df" % n, *([0.1] * n))
    fmt = struct.pack("<HHIIHH", 3, 1, 44100, 44100 * 4, 4, 32)
    body = b"WAVE" + b"fmt " + struct.pack("<I", 16) + fmt + b"fact" + struct.pack("<II", 4, n) + b"data" + struct.pack("<I", len(data)) + data
    open(path, "wb").write(b"RIFF" + struct.pack("<I", len(body)) + body)


log("start " + dev)
if os.environ.get("FAKE_MING_NO_GPU") and dev != "cpu":
    sys.stderr.write("no adapter\n")
    sys.exit(1)
if not os.path.exists(os.path.join(model, "model.safetensors")):
    sys.stderr.write("no model\n")
    sys.exit(1)
print("worker: loading (log line, not protocol)")
emit({"event": "ready", "pid": os.getpid(), "model_path": model, "device": dev})
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    r = json.loads(line)
    if r.get("cmd") == "shutdown":
        emit({"id": r.get("id", ""), "ok": True, "event": "shutdown"})
        break
    if r.get("cmd") == "ping":
        emit({"id": r.get("id", ""), "ok": True, "event": "pong"})
        continue
    log(r)
    text = r.get("text", "")
    if "[fail]" in text:
        emit({"id": r["id"], "ok": False, "error": "asked to fail"})
        continue
    secs = max(0.2, len(text) * 0.065)
    t0 = time.time()
    time.sleep(secs * rtf())
    print("decode step log noise")
    wav(r["output"], secs)
    emit({"id": r["id"], "ok": True, "output": r["output"], "elapsed_ms": int((time.time() - t0) * 1000)})
