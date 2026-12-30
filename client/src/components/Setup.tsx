import { useEffect, useState } from "react";
import { api, session, setSession } from "../api";
import { useStore } from "../store";
import { copy } from "../ui";
import { saveText } from "../firstsetup";
import { RestoreSetup, SetupLeft, SetupStart, type StartChoice } from "./RestoreSetup";

/** A new instance (it has no accounts yet): the owner's account and its recovery code. The rest of
 *  the first-time setup runs signed in (SetupWalk.tsx). */

export function Setup({ server, onDone, onCancel, onRestored }: { server: string; onDone: (token: string) => void; onCancel?: () => void; onRestored: () => void }) {
  // a page that was reloaded in the middle of a move or restore goes back to it
  const [how, setHow] = useState<StartChoice | null>(() => (sessionStorage.getItem("llamble.setupHow") as StartChoice) || null);
  const pick = (c: StartChoice | null) => {
    if (c && c !== "new") sessionStorage.setItem("llamble.setupHow", c);
    else sessionStorage.removeItem("llamble.setupHow");
    setHow(c);
  };
  const [step, setStep] = useState<1 | 2>(1);
  const [username, setUsername] = useState("");
  const [display, setDisplay] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [serverName, setServerName] = useState("");
  const [token, setToken] = useState("");
  const [code, setCode] = useState("");
  const [guildId, setGuildId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // setup is only open for a few minutes after the server starts (so nobody can take over a
  // forgotten install); this counts down, and says what to do once it has closed
  const [closesAt, setClosesAt] = useState<number | null>(null);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    api("/api/info", { server, token: null })
      .then((i) => typeof i.setup_left_s === "number" && setClosesAt(Date.now() + i.setup_left_s * 1000))
      .catch(() => {});
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [server]);
  const left = closesAt === null ? null : Math.max(0, Math.round((closesAt - now) / 1000));

  const create = async (e: React.FormEvent) => {
    e.preventDefault();
    setError("");
    if (password !== confirm) return setError("Passwords don't match");
    setBusy(true);
    try {
      const device = window.llambleNative ? `Llamble Desktop (${window.llambleNative.platform})` : "Browser";
      const r = await api("/api/setup", {
        server,
        token: null,
        body: { username, password, display_name: display || undefined, server_name: serverName || undefined, device_name: device },
      });
      setToken(r.token);
      setGuildId(r.guild_id);
      setCode(r.recovery_code || "");
      setStep(2);
    } catch (err: any) {
      setError(err.message);
    } finally {
      setBusy(false);
    }
  };

  const finish = () => {
    if (guildId) {
      // open the new server first
      localStorage.setItem("llamble.lastGuild", guildId);
      useStore.setState({ selectedGuild: guildId });
    }
    setSession(server, token);
    onDone(token);
  };

  if (how !== "new")
    return (
      <div className="login-bg">
        <div className="titlebar-drag" />
        {how ? <RestoreSetup server={server} how={how} onBack={() => pick(null)} onReady={() => (pick(null), onRestored())} /> : <SetupStart left={left} onPick={pick} onCancel={onCancel} />}
      </div>
    );
  return (
    <div className="login-bg">
      <div className="titlebar-drag" />
      {step === 1 ? (
        <form className="login-card" onSubmit={create}>
          <img className="login-logo" src="./logo-banner.jpg" alt="Llamble" />
          <h1>Make your account</h1>
          <p className="muted">You own this instance, so this account runs it.</p>
          <div className="muted small center">{server}</div>
          <SetupLeft left={left} />
          <label>
            Username
            <input value={username} onChange={(e) => setUsername(e.target.value)} autoFocus autoComplete="username" />
          </label>
          <label>
            Display name <span className="muted">(optional)</span>
            <input value={display} onChange={(e) => setDisplay(e.target.value)} />
          </label>
          <label>
            Password
            <input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" />
          </label>
          <label>
            Confirm password
            <input type="password" value={confirm} onChange={(e) => setConfirm(e.target.value)} autoComplete="new-password" />
          </label>
          <label>
            Name your first server <span className="muted">(optional)</span>
            <input value={serverName} onChange={(e) => setServerName(e.target.value)} placeholder="Our House" />
          </label>
          {error && <div className="form-error">{error}</div>}
          <button className="btn primary wide" disabled={busy || !username || password.length < 8}>
            {busy ? "One moment…" : "Make my account"}
          </button>
          <p className="small center">
            <a href="#" onClick={(e) => (e.preventDefault(), pick(null))}>
              Back
            </a>
          </p>
        </form>
      ) : (
        <div className="login-card">
          <h1>Save your recovery code</h1>
          <p className="muted">It gets you back in if you forget your password. Nobody can show it to you again.</p>
          <div className="recovery-code" onClick={() => copy(code, "Code copied")}>
            {code}
          </div>
          <div className="sw-two">
            <button className="btn" onClick={() => copy(code, "Code copied")}>
              Copy
            </button>
            <button
              className="btn"
              onClick={() => saveText("Llamble recovery code.txt", `Recovery code for ${username} on the Llamble instance at ${server || session.server || location.origin}\r\n\r\n${code}\r\n\r\nIt lets you set a new password if you forget yours. It works once, then you get a new one.\r\n`)}
            >
              Save as a file
            </button>
          </div>
          <button className="btn primary wide" onClick={finish}>
            I saved it
          </button>
        </div>
      )}
    </div>
  );
}
