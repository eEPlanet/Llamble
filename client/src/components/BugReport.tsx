// "Report a bug" / "Suggest an idea": written here, checked by the person (they see exactly what
// is sent), then sent by this Llamble to the Llamble Store, linked to the store or not
// (server/src/bugs.rs). The same screens run in the browser, the Windows app and the Android app.
import { useEffect, useState } from "react";
import { api } from "../api";
import { closeModal, openModal } from "../ui";
import { useStore } from "../store";
import { clientInfo, recentLogs } from "../bugreport";

type Kind = "bug" | "idea";
type AboutKind = "app" | "server" | "game" | "store";
interface Ctx {
  server_version: string;
  linked: boolean;
  games: { package: string; name: string; version: string; slug: string | null }[];
  areas: { id: string; name: string }[];
  per_hour: number;
}
interface Item {
  id: string;
  number: number | null;
  kind: Kind;
  about: AboutKind;
  title: string;
  status: string;
  update: string;
  fixed_in: string | null;
  created_at: number;
  updated_at: number;
  by?: string;
  what?: string;
  expected?: string;
  steps?: string;
}

const ABOUT: [AboutKind, string, string][] = [
  ["app", "The Llamble app", "Chat, voice, shows, game screens, settings…"],
  ["server", "This Llamble server", "Setup, accounts, storage. Its admins see these too."],
  ["game", "A game", "One of the games on this Llamble"],
  ["store", "The Llamble Store", "Buying, licenses, keys, seats"],
];

export function openBugReport(kind: Kind = "bug") {
  openModal({ kind: "bugReport", report: kind });
}

export function BugReportModal({ kind: initialKind }: { kind?: Kind }) {
  const [ctx, setCtx] = useState<Ctx | null>(null);
  const [kind, setKind] = useState<Kind>(initialKind || "bug");
  const [about, setAbout] = useState<AboutKind | "">("");
  const [area, setArea] = useState("");
  const [game, setGame] = useState("");
  const [title, setTitle] = useState("");
  const [what, setWhat] = useState("");
  const [expected, setExpected] = useState("");
  const [steps, setSteps] = useState("");
  const [withLogs, setWithLogs] = useState(false);
  const [logs] = useState(() => recentLogs());
  const [step, setStep] = useState<"write" | "check" | "sent">("write");
  const [body, setBody] = useState<any>(null);
  const [sent, setSent] = useState<{ number: number | null; update: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    api<Ctx>("/api/bugs/context").then(setCtx, (e) => setError(e.message));
  }, []);

  const draft = () => ({
    kind,
    about: { kind: about, area: about === "app" ? area : undefined, game: about === "game" ? game : undefined },
    title,
    what,
    expected: kind === "bug" ? expected : "",
    steps: kind === "bug" ? steps : "",
    client: clientInfo(),
    logs: kind === "bug" && withLogs ? logs : "",
  });

  const check = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      const r = await api<{ body: any }>("/api/bugs/preview", { body: draft() });
      setBody(r.body);
      setStep("check");
    } catch (err: any) {
      setError(err.message);
    } finally {
      setBusy(false);
    }
  };
  const send = async () => {
    setBusy(true);
    setError("");
    try {
      setSent(await api("/api/bugs", { body: draft() }));
      setStep("sent");
    } catch (err: any) {
      setError(err.message);
    } finally {
      setBusy(false);
    }
  };

  const ready = !!about && (about !== "game" || !!game) && (about !== "app" || !!area) && title.trim() && what.trim();
  const noun = kind === "bug" ? "report" : "idea";

  if (step === "sent")
    return (
      <div className="modal bug-modal">
        <h2>{kind === "bug" ? "Thanks, your report is in" : "Thanks for the idea"}</h2>
        <p>
          {sent?.number ? <b>Number {sent.number}. </b> : null}
          {sent?.update || "Received"}.
        </p>
        <p className="muted small">
          You'll see what happens to it ({kind === "bug" ? "being worked on, fixed in which version" : "being looked at, planned, shipped"}) under My Settings → Report a bug.
        </p>
        <div className="modal-foot">
          <button className="btn" onClick={() => { closeModal(); openModal({ kind: "userSettings", tab: "bugs" }); }}>
            See my reports
          </button>
          <button className="btn primary" onClick={closeModal}>
            Done
          </button>
        </div>
      </div>
    );

  if (step === "check" && body)
    return (
      <div className="modal wide bug-modal">
        <h2>Check what's sent</h2>
        <p className="muted small">
          This goes to the Llamble Store{body.about?.kind === "game" ? ", which passes it to the game's makers" : ""}
          {body.about?.kind === "server" ? ". The admins of this Llamble see it too" : ""}. It's signed by this Llamble so the store knows where it came from.
          It doesn't include your name, your account or your chats: the store only sees the ID below, which stands for you on this Llamble.
        </p>
        <SentSummary body={body} ctx={ctx} />
        <details className="bug-raw">
          <summary>The exact data</summary>
          <pre className="bug-sent" data-testid="bug-sent">{JSON.stringify(body, null, 2)}</pre>
        </details>
        {error && <div className="form-error">{error}</div>}
        <div className="modal-foot">
          <button className="btn link" onClick={() => setStep("write")} disabled={busy}>
            Back
          </button>
          <button className="btn primary" onClick={send} disabled={busy}>
            {busy ? "Sending…" : `Send ${noun}`}
          </button>
        </div>
      </div>
    );

  return (
    <form className="modal bug-modal" onSubmit={check}>
      <h2>{kind === "bug" ? "Report a bug" : "Suggest an idea"}</h2>
      <div className="bug-kind" role="tablist">
        <button type="button" role="tab" aria-selected={kind === "bug"} className={"btn" + (kind === "bug" ? " primary" : "")} onClick={() => setKind("bug")}>
          Something's wrong
        </button>
        <button type="button" role="tab" aria-selected={kind === "idea"} className={"btn" + (kind === "idea" ? " primary" : "")} onClick={() => setKind("idea")}>
          I have an idea
        </button>
      </div>
      <label>What's it about?</label>
      <div className="bug-about">
        {ABOUT.filter(([k]) => k !== "game" || (ctx?.games.length ?? 0) > 0).map(([k, name, hint]) => (
          <label key={k} className={"kind-opt" + (about === k ? " on" : "")}>
            <input type="radio" name="about" checked={about === k} onChange={() => setAbout(k)} />
            <div>
              <div>{name}</div>
              <div className="muted small">{hint}</div>
            </div>
          </label>
        ))}
      </div>
      {about === "app" && (
        <label>
          Which part?
          <select value={area} onChange={(e) => setArea(e.target.value)}>
            <option value="">Pick one…</option>
            {ctx?.areas.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {about === "game" && (
        <label>
          Which game?
          <select value={game} onChange={(e) => setGame(e.target.value)}>
            <option value="">Pick one…</option>
            {ctx?.games.map((g) => (
              <option key={g.package} value={g.package}>
                {g.name} ({g.version})
              </option>
            ))}
          </select>
        </label>
      )}
      <label>
        {kind === "bug" ? "In a few words" : "Your idea in a few words"}
        <input value={title} onChange={(e) => setTitle(e.target.value)} maxLength={200} placeholder={kind === "bug" ? "Mic stops working after a few minutes" : "Reply to one message in a thread"} />
      </label>
      <label>
        {kind === "bug" ? "What happened?" : "Tell us more"}
        <textarea value={what} onChange={(e) => setWhat(e.target.value)} maxLength={8000} rows={4} />
      </label>
      {kind === "bug" && (
        <>
          <label>
            What did you expect? <span className="muted small">(optional)</span>
            <textarea value={expected} onChange={(e) => setExpected(e.target.value)} maxLength={4000} rows={2} />
          </label>
          <label>
            How can we make it happen again? <span className="muted small">(optional: steps, one per line)</span>
            <textarea value={steps} onChange={(e) => setSteps(e.target.value)} maxLength={4000} rows={3} placeholder={"1. Join a voice room\n2. Wait 5 minutes"} />
          </label>
          <label className="radio-row">
            <input type="checkbox" checked={withLogs} onChange={(e) => setWithLogs(e.target.checked)} disabled={!logs} /> Include recent app logs
            <span className="muted small">{logs ? `${logs.split("\n").length} ${logs.split("\n").length === 1 ? "line" : "lines"}, shown on the next screen` : "nothing logged yet"}</span>
          </label>
        </>
      )}
      <p className="muted small">
        Added for you: this app's version ({clientInfo().app}, {clientInfo().platform}) and this Llamble's ({ctx?.server_version ?? "…"})
        {about === "game" ? ", and the game's version" : ""}. You'll see everything before it's sent.
      </p>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !ready || !ctx}>
          {busy ? "Checking…" : "Next: check what's sent"}
        </button>
      </div>
    </form>
  );
}

/** What's sent, in plain words (the exact data sits under it, folded). */
function SentSummary({ body, ctx }: { body: any; ctx: Ctx | null }) {
  const a = body.about || {};
  const area = ctx?.areas.find((x) => x.id === a.area)?.name;
  const about = a.kind === "app" ? `The Llamble app: ${area || a.area}` : a.kind === "game" ? `${a.game_name || a.game} (version ${a.game_version})` : ABOUT.find(([k]) => k === a.kind)?.[1];
  const v = body.versions || {};
  const rows: [string, React.ReactNode][] = [
    [body.kind === "idea" ? "Idea" : "Bug", body.title],
    ["About", about],
    [body.kind === "idea" ? "Details" : "What happened", body.what],
  ];
  if (body.expected) rows.push(["Expected", body.expected]);
  if (body.steps) rows.push(["Steps", body.steps]);
  rows.push(["Versions", `App ${v.app} (${v.platform}), this Llamble ${v.server}${v.game ? `, game ${v.game}` : ""}`]);
  rows.push(["Device", v.device]);
  rows.push(["You", <span key="r">shown only as <code>{body.reporter}</code></span>]);
  return (
    <div className="bug-summary">
      {rows.map(([k, val]) => (
        <div className="bug-sum-row" key={k}>
          <div className="bug-sum-k">{k}</div>
          <div className="bug-sum-v">{val}</div>
        </div>
      ))}
      {body.logs && (
        <div className="bug-sum-row">
          <div className="bug-sum-k">App logs</div>
          <pre className="bug-sent bug-sum-v">{body.logs}</pre>
        </div>
      )}
    </div>
  );
}

const ABOUT_LABEL: Record<string, string> = { app: "Llamble app", server: "This Llamble server", game: "Game", store: "Store" };

function Row({ it, admin }: { it: Item; admin?: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="bug-row">
      <div className="bug-row-head" onClick={() => admin && setOpen(!open)} style={admin ? { cursor: "pointer" } : undefined}>
        <span className={"bug-status s-" + it.status}>{it.kind === "idea" ? "Idea" : "Bug"}{it.number ? ` ${it.number}` : ""}</span>
        <div className="bug-row-text">
          <div className="bold ellipsis">{it.title}</div>
          <div className="muted small">
            {ABOUT_LABEL[it.about] || it.about} · {new Date(it.created_at).toLocaleDateString()}
            {admin && it.by ? ` · from ${it.by}` : ""}
          </div>
        </div>
        <div className="bug-update">{it.update}</div>
      </div>
      {open && (
        <div className="bug-row-body small">
          <p>{it.what}</p>
          {it.expected && <p><b>Expected:</b> {it.expected}</p>}
          {it.steps && <pre className="bug-steps">{it.steps}</pre>}
        </div>
      )}
    </div>
  );
}

/** My Settings → Report a bug: the buttons, the person's reports, and for admins the server's. */
export function BugReportsTab() {
  const me = useStore((s) => s.me);
  const [items, setItems] = useState<Item[] | null>(null);
  const [server, setServer] = useState<Item[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    api<{ items: Item[] }>("/api/bugs/mine").then((r) => setItems(r.items), (e) => setError(e.message));
    if (me?.is_admin) api<{ items: Item[] }>("/api/bugs/server").then((r) => setServer(r.items), () => setServer([]));
  }, [me?.is_admin]);
  return (
    <div className="bug-tab">
      <h2>Report a bug</h2>
      <p className="muted small">
        Llamble is in beta: if something breaks or feels wrong, tell us. Reports go to the Llamble Store, where the people who build Llamble (or the game's makers) read them.
        You see exactly what's sent first.
      </p>
      <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
        <button className="btn primary" onClick={() => openBugReport("bug")}>
          Report a bug
        </button>
        <button className="btn" onClick={() => openBugReport("idea")}>
          Suggest an idea
        </button>
      </div>
      <h3>Your reports</h3>
      {error && <div className="form-error">{error}</div>}
      {items === null ? <p className="muted">Loading…</p> : items.length === 0 ? <p className="muted">Nothing yet.</p> : items.map((it) => <Row key={it.id} it={it} />)}
      {me?.is_admin && (
        <>
          <h3>About this Llamble server</h3>
          <p className="muted small">Reports anyone here sent about this server. You can often fix these yourself. Tap one to read it.</p>
          {server === null ? <p className="muted">Loading…</p> : server.length === 0 ? <p className="muted">None.</p> : server.map((it) => <Row key={it.id} it={it} admin />)}
        </>
      )}
    </div>
  );
}
