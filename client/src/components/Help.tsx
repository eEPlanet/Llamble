// Help: contact eE Planet's official help desk ("Llamble support"), report a bug, suggest an idea.
// In My Settings → Help and on Llamble Play's You page. Server: server/src/support.rs. The words
// live on the Llamble Store; answers show here and in Notifications.
import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { clientInfo } from "../bugreport";
import { useStore } from "../store";
import { useNotices } from "../notifications";
import { closeModal, openModal, useUI } from "../ui";
import { BugReportsTab } from "./BugReport";

interface Msg { id: number; from: "you" | "support"; text: string; ai: boolean; at: number }
interface Ticket { number: number; topic_name: string; subject: string; status: "open" | "answered" | "closed"; updated: number; messages?: Msg[] }
interface Ctx { items: Ticket[]; error: string | null; topics: { id: string; name: string }[]; help_url: string; linked: boolean }

const STATUS: Record<Ticket["status"], string> = { open: "Waiting for us", answered: "Answered", closed: "Closed" };
const nonce = () => crypto.getRandomValues(new Uint32Array(4)).join("-");

export function openSupport(ticket?: number) {
  openModal({ kind: "support", ticket });
}

export function HelpTab({ play }: { play?: boolean }) {
  const me = useStore((s) => s.me);
  return (
    <div className="help-tab">
      {!play && <h2>Help</h2>}
      {me?.is_kid ? <p className="muted">Need help with Llamble? Ask your parent to write to the help desk for you.</p> : <Support play={play} />}
      <BugReportsTab />
    </div>
  );
}

function Support({ play }: { play?: boolean }) {
  const [ctx, setCtx] = useState<Ctx | null>(null);
  const [error, setError] = useState("");
  const modals = useUI((s) => s.modals.some((m) => m.kind === "support"));
  const answers = useNotices((s) => s.list.filter((n) => n.kind === "support_answer" && !n.read_at).length);
  useEffect(() => {
    // again when the conversation window closes, and when an answer arrives
    if (!modals) api<Ctx>("/api/support").then((c) => (setCtx(c), setError(c.error || "")), (e) => setError(e.message));
  }, [modals, answers]);
  return (
    <>
      <h3>Llamble support</h3>
      <p className="muted small">
        Purchases, keys, seats, your Llamble account, or how something works: ask the people who make Llamble. A person sends every answer.
        {!play && " For invites, accounts and rules on this Llamble instance, ask whoever runs it."}
      </p>
      <button className="btn primary" onClick={() => openSupport()}>Contact support</button>
      {error && <div className="form-error">{error}</div>}
      {(ctx?.items || []).map((t) => (
        <button key={t.number} className="help-row" onClick={() => openSupport(t.number)}>
          <span className="bold ellipsis">{t.subject}</span>
          <span className={"help-status s-" + t.status}>{STATUS[t.status]}</span>
        </button>
      ))}
    </>
  );
}

function When({ at }: { at: number }) {
  return <>{new Date(at * 1000).toLocaleString([], { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })}</>;
}

export function SupportModal({ ticket }: { ticket?: number }) {
  const [t, setT] = useState<Ticket | null>(null);
  const [number, setNumber] = useState(ticket);
  const answered = useNotices((s) => s.list.find((n) => n.kind === "support_answer" && !n.read_at && n.data?.number === number)?.id);
  const [error, setError] = useState("");
  const load = useCallback(() => {
    if (number) api<Ticket>(`/api/support/${number}`).then((x) => (setT(x), setError("")), (e) => setError(e.message));
  }, [number]);
  useEffect(load, [load, answered]);
  if (!number) return <NewTicket sent={(x) => (setT(x), setNumber(x.number))} />;
  return (
    <div className="modal help-modal">
      <h2>{t?.subject || "Llamble support"}</h2>
      {t && <p className="muted small">{t.topic_name} · {STATUS[t.status]}</p>}
      <div className="help-talk">
        {(t?.messages || []).map((m) => (
          <div key={m.id} className={"help-msg " + m.from}>
            <div className="muted small">
              {m.from === "support" ? "Llamble support" : "You"} · <When at={m.at} />
              {m.ai ? " · drafted with AI, checked by a person" : ""}
            </div>
            <div className="help-text">{m.text}</div>
          </div>
        ))}
        {!t && !error && <p className="muted">Loading…</p>}
        {t?.status === "open" && <p className="muted small">We've got it. The answer will show here and in your notifications.</p>}
      </div>
      {error && <div className="form-error">{error}</div>}
      {t && <Reply t={t} changed={setT} />}
    </div>
  );
}

function Reply({ t, changed }: { t: Ticket; changed: (t: Ticket) => void }) {
  const [text, setText] = useState("");
  const [once, setOnce] = useState(nonce);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const run = async (path: string, body: any, then?: () => void) => {
    setBusy(true);
    setError("");
    try {
      changed(await api<Ticket>(`/api/support/${t.number}${path}`, { method: "POST", body }));
      then?.();
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={(e) => (e.preventDefault(), run("", { text, nonce: once }, () => (setText(""), setOnce(nonce()))))}>
      <label>
        {t.status === "closed" ? "Still need help? Write here and it opens again" : "Write back"}
        <textarea value={text} onChange={(e) => setText(e.target.value)} rows={3} maxLength={5000} />
      </label>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>Done</button>
        {t.status !== "closed" && <button type="button" className="btn" disabled={busy} onClick={() => run("/close", {})}>It's sorted</button>}
        <button className="btn primary" disabled={busy || !text.trim()}>Send</button>
      </div>
    </form>
  );
}

function NewTicket({ sent }: { sent: (t: Ticket) => void }) {
  const [ctx, setCtx] = useState<Ctx | null>(null);
  const [topic, setTopic] = useState("");
  const [subject, setSubject] = useState("");
  const [text, setText] = useState("");
  const [once] = useState(nonce);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    api<Ctx>("/api/support").then(setCtx, (e) => setError(e.message));
  }, []);
  const send = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      sent(await api<Ticket>("/api/support", { body: { topic, subject, text, client: clientInfo(), nonce: once } }));
    } catch (err: any) {
      setError(err.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form className="modal help-modal" onSubmit={send}>
      <h2>Contact support</h2>
      <label>
        What's it about?
        <select value={topic} onChange={(e) => setTopic(e.target.value)}>
          <option value="">Pick one…</option>
          {ctx?.topics.map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
        </select>
      </label>
      <label>
        In a few words
        <input value={subject} onChange={(e) => setSubject(e.target.value)} maxLength={150} />
      </label>
      <label>
        What do you need help with?
        <textarea value={text} onChange={(e) => setText(e.target.value)} maxLength={5000} rows={5} />
      </label>
      <p className="muted small">
        Never send a password or card number. Your message goes through this Llamble instance's server, so whoever runs it could read it. For something private,{" "}
        {ctx ? <a href={ctx.help_url} target="_blank" rel="noreferrer">use the Help page on the Llamble Store</a> : "use the Help page on the Llamble Store"}.
      </p>
      <p className="muted small">
        Sent with it: your app's and this instance's versions{ctx?.linked ? ", and which Llamble account you linked here, so we can look at your purchases" : ". Not your name or account here"}.
      </p>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>Cancel</button>
        <button className="btn primary" disabled={busy || !topic || !subject.trim() || !text.trim()}>{busy ? "Sending…" : "Send"}</button>
      </div>
    </form>
  );
}
