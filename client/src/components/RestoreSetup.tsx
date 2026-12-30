import { useEffect, useRef, useState } from "react";
import { api, formatBytes } from "../api";
import { Bar, emptyPlace, placeBody, PlaceFields, sendBackup, when, type Backup } from "./Backups";

// A new install's first page: start new, move an instance here, or restore from a backup.

export type StartChoice = "new" | "move" | "restore";

export function SetupStart({ left, onPick, onCancel }: { left: number | null; onPick: (c: StartChoice) => void; onCancel?: () => void }) {
  const [c, setC] = useState<StartChoice>("new");
  const opt = (id: StartChoice, name: string, about: string) => (
    <button type="button" className={"first-opt" + (c === id ? " on" : "")} aria-pressed={c === id} onClick={() => setC(id)}>
      <b>{name}</b>
      <span className="muted small">{about}</span>
    </button>
  );
  return (
    <div className="login-card">
      <img className="login-logo" src="./logo-banner.jpg" alt="Llamble" />
      <h1>Set up your Llamble instance</h1>
      {opt("new", "Start new", "Make the first account and an empty instance")}
      {opt("move", "Move an instance here", "Bring everything over from one that's still running")}
      {opt("restore", "Restore from a backup", "From a file, a PC, a server or cloud storage")}
      <SetupLeft left={left} />
      <button className="btn primary wide" disabled={left === 0} onClick={() => onPick(c)}>
        Next
      </button>
      {onCancel && (
        <p className="small center">
          <a href="#" onClick={(e) => (e.preventDefault(), onCancel())}>
            Back
          </a>
        </p>
      )}
    </div>
  );
}

export function SetupLeft({ left }: { left: number | null }) {
  if (left === 0)
    return <div className="form-error">Setup closed for safety. Restart your Llamble server (the Restart button where you installed it), then come back and finish setup within 10 minutes.</div>;
  if (left === null || left >= 600) return null;
  return (
    <div className="muted small center">
      For safety, setup closes in {Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")}. Restarting the server opens it again.
    </div>
  );
}

interface Status {
  working: boolean;
  finished: boolean;
  step: string;
  done: number;
  total: number;
  error: string;
  info: { accounts?: number; servers?: number; after?: After };
}
interface After {
  domain: string | null;
  relay: boolean;
  ports: { kind: string; port: number; to: number }[];
  other: { name: string; to: string }[];
}

const KEY = "llamble.setupClaim";
const count = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;

export function RestoreSetup({ server, how, onBack, onReady }: { server: string; how: "move" | "restore"; onBack: () => void; onReady: () => void }) {
  const claim = useRef(sessionStorage.getItem(KEY) || "");
  const [ready, setReady] = useState(false);
  const [err, setErr] = useState("");
  const [st, setSt] = useState<Status | null>(null);
  const [back, setBack] = useState(false); // it answers again, set up
  const last = useRef<Status | null>(null);

  const call = async (path: string, body?: unknown) => {
    const r = await fetch(server + path, { method: body === undefined ? "GET" : "POST", headers: { "content-type": "application/json", "x-setup-claim": claim.current }, body: body === undefined ? undefined : JSON.stringify(body) }).catch(() => {
      throw new Error("Can't reach the server");
    });
    const d = await r.json().catch(() => null);
    if (!r.ok) throw new Error(d?.error || `It didn't work (${r.status})`);
    return d;
  };
  useEffect(() => {
    call("/api/setup/claim", {})
      .then((r) => {
        claim.current = r.claim;
        sessionStorage.setItem(KEY, r.claim);
        setReady(true);
        poll();
      })
      .catch((e) => setErr(e.message));
  }, []);

  const poll = async () => {
    try {
      const s: Status = await call("/api/setup/restore");
      if (s.working || s.finished || last.current) {
        last.current = s;
        setSt(s);
      }
    } catch {
      // starting again: ask whether it's set up now
      if (!last.current?.finished) return;
      const i = await api("/api/info", { server, token: null }).catch(() => null);
      if (i && !i.setup_required) {
        sessionStorage.removeItem(KEY);
        setBack(true);
      }
    }
  };
  const running = !!st && (st.working || st.finished) && !back;
  useEffect(() => {
    if (!running) return;
    const t = setInterval(poll, 700);
    return () => clearInterval(t);
  }, [running]);

  const begin = () => {
    const s: Status = { working: true, finished: false, step: "find", done: 0, total: 0, error: "", info: {} };
    last.current = s;
    setSt(s);
    setErr("");
  };
  const failed = (e: any) => {
    last.current = null;
    setSt(null);
    setErr(e.message);
  };

  let page;
  if (back && last.current) page = <AllDone server={server} moved={how === "move"} info={last.current.info} onReady={onReady} />;
  else if (st && (st.working || st.finished)) page = how === "move" ? <Moving st={st} /> : <Restoring st={st} />;
  else {
    const e = err || st?.error || "";
    page =
      how === "move" ? (
        <MoveForm err={e} ready={ready} go={(address, code) => (begin(), call("/api/setup/restore/move", { address, code, here: location.origin.startsWith("http") && !window.llambleNative ? location.origin : server }).catch(failed))} />
      ) : (
        <RestoreForm
          err={e}
          ready={ready}
          look={(place, password) => call("/api/setup/restore/look", { place, password })}
          fromPlace={(place, password, snap) => (begin(), call("/api/setup/restore/place", { place, password, snap }).catch(failed))}
          fromFile={(file, pw) => (begin(), sendBackup(server + "/api/setup/restore/file", file, { "x-setup-claim": claim.current, "x-backup-password": encodeURIComponent(pw) }, () => {}).catch(failed))}
        />
      );
    page = (
      <>
        {page}
        <p className="small center">
          <a href="#" onClick={(x) => (x.preventDefault(), onBack())}>
            Back
          </a>
        </p>
      </>
    );
  }
  return <div className="login-card">{page}</div>;
}

function MoveForm({ go, err, ready }: { go: (address: string, code: string) => void; err: string; ready: boolean }) {
  const [address, setAddress] = useState("");
  const [code, setCode] = useState("");
  return (
    <form onSubmit={(e) => (e.preventDefault(), go(address, code))}>
      <h1>Move an instance here</h1>
      <p className="muted">
        On the old instance, open <b>Settings → Backups → Move this instance</b>. It shows the two things to type here.
      </p>
      <label>
        The old instance's address
        <input value={address} onChange={(e) => setAddress(e.target.value)} placeholder="192.168.1.105:8090" autoFocus autoCapitalize="off" spellCheck={false} />
      </label>
      <label>
        Move code
        <input className="backup-code-in" value={code} onChange={(e) => setCode(e.target.value.toUpperCase())} placeholder="XXXX-XXXX-XXXX-XXXX" autoComplete="off" spellCheck={false} />
      </label>
      {err && <div className="form-error">{err}</div>}
      <button className="btn primary wide" disabled={!ready || !address.trim() || code.replace(/[^A-Z0-9]/g, "").length !== 16}>
        Move it here
      </button>
    </form>
  );
}

function RestoreForm({ look, fromPlace, fromFile, err, ready }: { look: (p: any, pw: string) => Promise<{ backups: Backup[] }>; fromPlace: (p: any, pw: string, snap: string) => void; fromFile: (f: File, pw: string) => void; err: string; ready: boolean }) {
  const [where, setWhere] = useState<"file" | "place">("file");
  const [file, setFile] = useState<File | null>(null);
  const [f, setF] = useState(emptyPlace);
  const [pw, setPw] = useState("");
  const [found, setFound] = useState<Backup[] | null>(null);
  const [snap, setSnap] = useState("");
  const [off, setOff] = useState(false);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const go = async (e: React.FormEvent) => {
    e.preventDefault();
    setBad("");
    if (where === "file") return fromFile(file!, pw);
    if (found) return fromPlace(placeBody(f), pw, snap);
    setBusy(true);
    try {
      const r = await look(placeBody(f), pw);
      if (!r.backups.length) throw new Error("There are no Llamble backups there.");
      setFound(r.backups);
      setSnap(r.backups[0].snap!);
    } catch (x: any) {
      setBad(x.message);
    }
    setBusy(false);
  };
  const opt = (id: "file" | "place", name: string, about: string) => (
    <button type="button" className={"first-opt" + (where === id ? " on" : "")} aria-pressed={where === id} onClick={() => (setWhere(id), setFound(null), setBad(""))}>
      <b>{name}</b>
      <span className="muted small">{about}</span>
    </button>
  );
  const last = where === "file" || !!found;
  return (
    <form onSubmit={go}>
      <h1>Restore from a backup</h1>
      {!found && (
        <>
          {opt("file", "A file on this device", "A backup you downloaded")}
          {opt("place", "A place it was saved", "A PC, a server or cloud storage")}
        </>
      )}
      {where === "file" ? (
        <label>
          Backup file
          <input type="file" accept=".llamble-backup" onChange={(e) => setFile(e.target.files?.[0] || null)} />
        </label>
      ) : found ? (
        <label>
          {count(found.length, "backup")} found
          <select value={snap} onChange={(e) => setSnap(e.target.value)}>
            {found.map((b) => (
              <option key={b.snap} value={b.snap}>
                {when(b.at)} · {formatBytes(b.bytes)}
              </option>
            ))}
          </select>
        </label>
      ) : (
        <div className="backup-where">
          <PlaceFields f={f} set={setF} />
        </div>
      )}
      {!found && (
        <label>
          Backup password
          <input value={pw} onChange={(e) => setPw(e.target.value)} placeholder="six words" autoComplete="off" autoCapitalize="off" spellCheck={false} />
        </label>
      )}
      {last && (
        <div className="backup-warn">
          <b>Is the old instance switched off?</b> Two copies running at once would fight over your web address and your store games.
          <label className="check-row">
            <input type="checkbox" checked={off} onChange={(e) => setOff(e.target.checked)} />
            <span>Yes, this one replaces it</span>
          </label>
        </div>
      )}
      {(bad || err) && <div className="form-error">{bad || err}</div>}
      <button className="btn primary wide" disabled={!ready || busy || !pw || (where === "file" && !file) || (last && !off)}>
        {last ? "Restore" : busy ? "Looking…" : "Find backups"}
      </button>
    </form>
  );
}

function Steps({ steps, at }: { steps: string[]; at: number }) {
  return (
    <div className="backup-steps">
      {steps.map((s, i) => (
        <div key={i} className={i < at ? "done" : i === at ? "now" : ""}>
          <span>{i < at ? "✓" : i === at ? "●" : "○"}</span>
          <span>{s}</span>
        </div>
      ))}
    </div>
  );
}

function Moving({ st }: { st: Status }) {
  const order = ["find", "copy", "pause", "check", "switch", "done"];
  const at = Math.max(0, order.indexOf(st.step));
  // time left, from how fast it has gone so far
  const began = useRef<[number, number] | null>(null);
  if (st.step === "copy" && !began.current && st.done > 0) began.current = [Date.now(), st.done];
  const b = began.current;
  const rate = b && Date.now() - b[0] > 4000 ? (st.done - b[1]) / (Date.now() - b[0]) : 0;
  const mins = rate > 0 ? Math.ceil((st.total - st.done) / rate / 60_000) : 0;
  const i = st.info;
  return (
    <>
      <h1>Moving your instance</h1>
      {at === 1 ? (
        <>
          <Bar done={st.done} total={st.total} />
          <div className="muted small">
            {formatBytes(st.done)} of {formatBytes(st.total)}
            {mins > 0 && ` · about ${count(mins, "minute")} left`}
          </div>
        </>
      ) : (
        <Bar done={0} total={0} />
      )}
      <Steps
        at={st.finished ? 5 : at}
        steps={[
          i.accounts !== undefined ? `Found your instance: ${count(i.accounts, "account")}, ${count(i.servers || 0, "server")}` : "Finding your instance",
          "Copying files. The old one still works for everyone",
          "Short pause while the last messages come over",
          "Check that everything arrived",
          "Switch over",
        ]}
      />
      <div className="backup-warn">If anything fails, the old instance carries on as if nothing happened.</div>
    </>
  );
}

function Restoring({ st }: { st: Status }) {
  const at = st.finished ? 2 : st.step === "check" ? 1 : 0;
  return (
    <>
      <h1>Restoring your instance</h1>
      <Bar done={at === 0 ? st.done : 0} total={at === 0 ? st.total : 0} />
      {at === 0 && st.done > 0 && (
        <div className="muted small">
          {formatBytes(st.done)}
          {st.total > 0 && ` of ${formatBytes(st.total)}`}
        </div>
      )}
      <Steps at={at} steps={["Fetching the backup", "Checking that it's all there", "Starting"]} />
    </>
  );
}

function AllDone({ server, moved, info, onReady }: { server: string; moved: boolean; info: Status["info"]; onReady: () => void }) {
  const a = info.after;
  const here = /^https?:\/\/([^:/]+)/.exec(server)?.[1] || "this machine";
  const [ok, setOk] = useState<boolean | null>(null);
  const check = async () => {
    if (!a?.domain) return;
    setOk(null);
    // is it this instance that answers there, and not the old one or nothing?
    const get = (u: string) => fetch(u + "/api/instance", { signal: AbortSignal.timeout(8000) }).then((r) => (r.ok ? r.json() : null)).catch(() => null);
    const [x, y] = await Promise.all([get(`https://${a.domain}`), get(server)]);
    setOk(!!x && !!y && JSON.stringify(x) === JSON.stringify(y));
  };
  useEffect(() => {
    check();
  }, []);
  return (
    <>
      <h1>{moved ? "Your instance has moved" : "Your instance is back"}</h1>
      <p className="muted">
        {moved ? "Everyone keeps their account, messages and games." : `${count(info.accounts || 0, "account")} and ${count(info.servers || 0, "server")} restored. Everyone signs in again with their usual password.`}
      </p>
      {!!a?.ports.length && (
        <>
          <div className="bold">One thing left: your router</div>
          <div className="muted small">Send these ports to the new place so people outside your home can connect.</div>
          <table className="backup-ports">
            <tbody>
              {a.ports.map((p) => (
                <tr key={p.kind + p.port}>
                  <td>
                    {p.kind} {p.port}
                  </td>
                  <td>
                    {here} : {p.to}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      {a?.relay && <div className="backup-warn">People outside your home reach you through your rented server. It keeps working with this instance by itself.</div>}
      {a?.domain && (
        <div className={"backup-stat" + (ok ? "" : " some")}>
          <span className="small grow">{ok === null ? `Trying ${a.domain}…` : ok ? `${a.domain} reaches this instance` : `${a.domain} doesn't reach this instance yet, or can't be tried from inside your home`}</span>
          {ok === false && (
            <button className="btn small" onClick={check}>
              Check again
            </button>
          )}
        </div>
      )}
      {!!a?.other.length && (
        <div className="backup-warn">
          Remote Access also sends {a.other.map((o) => o.name).join(", ")} to {a.other.length === 1 ? "an app that was" : "apps that were"} beside the old instance. Put {a.other.length === 1 ? "its" : "their"} full address in Settings → Remote Access.
        </div>
      )}
      <div className="backup-warn">AI models aren't copied, because they're large and free to fetch. The one you use downloads again by itself.</div>
      <button className="btn primary wide" onClick={onReady}>
        Sign in
      </button>
    </>
  );
}
