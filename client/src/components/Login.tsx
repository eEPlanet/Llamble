import { useEffect, useState } from "react";
import { api, normalizeServer, session, setSession } from "../api";
import { Setup } from "./Setup";
import { Moved } from "./Backups";
import { useStore } from "../store";
import { openModal } from "../ui";
import { ForgotPassword } from "./Recovery";
import { usePlay } from "../play";
import { atPlay, storePage } from "../playlink";
import { PlayAccount, useAppSignin } from "./PlayStart";

export function Login({ onDone, onBack, backLabel = "Back" }: { onDone: (token: string) => void; onBack?: () => void; backLabel?: string }) {
  const linked = sessionStorage.getItem("llamble.invite");
  const [mode, setMode] = useState<"login" | "register">(linked ? "register" : "login");
  const [forgot, setForgot] = useState(false);
  const [server, setServer] = useState(linked && !window.llambleNative ? location.origin : session.server || "");
  const [invite, setInvite] = useState(linked || "");
  const [username, setUsername] = useState("");
  const [display, setDisplay] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  // signed out with a reason (paused, or past an end date)
  const [error, setError] = useState(() => sessionStorage.getItem("llamble.signedOut") ?? "");
  useEffect(() => sessionStorage.removeItem("llamble.signedOut"), []);
  const [preview, setPreview] = useState<any>(null);
  const [needsSetup, setNeedsSetup] = useState<string | null>(null);
  const [inSetup, setInSetup] = useState(false);
  const [moved, setMoved] = useState<{ server: string; to: string[] } | null>(null);
  // Llamble Play: sign-up for adults, with no invite once sign-ups are open
  const play = usePlay();
  // everyone uses their Llamble account; a name and password there is for staff (and early testers)
  const [byName, setByName] = useState(false);
  // Play's own page signs in right here; from the app (or another server's page) the browser does
  const ownPage = !window.llambleNative && normalizeServer(server) === location.origin;
  const app = useAppSignin(normalizeServer(server), (t) => {
    setSession(normalizeServer(server), t);
    sessionStorage.removeItem("llamble.invite");
    onDone(t);
  });

  // detect a brand-new server that still needs first-run setup
  useEffect(() => {
    setNeedsSetup(null);
    const srv = normalizeServer(server);
    if (!srv || srv.length < 10) return;
    const t = setTimeout(() => {
      api("/api/info", { server: srv, token: null })
        .then((i) => {
          usePlay.setState({ on: !!i.play, open: !!i.play_signups_open, loaded: true });
          setMoved(i.moved ? { server: srv, to: i.moved.to || [] } : null);
          if (i.setup_required) {
            setNeedsSetup(srv);
            if (srv === session.server || location.origin === srv) setInSetup(true);
          }
        })
        .catch(() => {});
    }, 400);
    return () => clearTimeout(t);
  }, [server]);

  // accept a pasted full invite link: llamble://invite/CODE@server or https://server/invite/CODE
  useEffect(() => {
    const m = /invite\/([^@/?#\s]+)(?:@([^\s]+))?/i.exec(invite);
    if (m) {
      setInvite(m[1]);
      if (m[2]) setServer(m[2]);
      else {
        const u = /^(https?:\/\/[^/]+)\/invite\//i.exec(invite);
        if (u) setServer(u[1]);
      }
    }
  }, [invite]);

  useEffect(() => {
    return window.llambleNative?.onInvite((v) => {
      const [code, srv] = v.split("@");
      setMode("register");
      setInvite(code);
      if (srv) setServer(srv);
    });
  }, []);

  useEffect(() => {
    setPreview(null);
    if (mode !== "register" || invite.length < 6 || !server) return;
    const t = setTimeout(() => {
      api(`/api/invites/${encodeURIComponent(invite)}`, { server: normalizeServer(server), token: null })
        .then(setPreview)
        .catch(() => setPreview(false));
    }, 400);
    return () => clearTimeout(t);
  }, [invite, server, mode]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (play.on && !byName) return;
    setError("");
    const srv = normalizeServer(server);
    if (!srv) return setError("Enter your server address");
    setBusy(true);
    try {
      await api("/api/info", { server: srv, token: null });
      const device = window.llambleNative ? `Llamble Desktop (${window.llambleNative.platform})` : "Browser";
      const res =
        mode === "login"
          ? await api("/api/auth/login", { server: srv, token: null, body: { username, password, device_name: device } })
          : await api("/api/auth/register", { server: srv, token: null, body: { invite, username, password, display_name: display || undefined, device_name: device } });
      setSession(srv, res.token);
      sessionStorage.removeItem("llamble.invite");
      if (res.recovery_code) setTimeout(() => openModal({ kind: "recoveryCode", code: res.recovery_code }), 800);
      // joined through a server invite: open that server first
      if (mode === "register" && preview?.guild?.id) {
        localStorage.setItem("llamble.lastGuild", preview.guild.id);
        useStore.setState({ selectedGuild: preview.guild.id });
      }
      onDone(res.token);
    } catch (err: any) {
      setError(err.status === 0 ? `Can't reach ${srv}. Check the address and that the server is running.` : err.message);
    } finally {
      setBusy(false);
    }
  };

  // Llamble Play: register or log in with a Llamble account on the store
  const storeSignin = async (register: boolean, code: string) => {
    setError("");
    if (!ownPage) return app.start(register, code);
    const srv = normalizeServer(server);
    try {
      const r = await api("/api/play/signin/start", { server: srv, token: null, body: { server: srv, adult: register, login: !register, invite: code } });
      location.href = storePage(r.url, register);
    } catch (err: any) {
      setError(err.message);
    }
  };

  if (forgot) {
    return (
      <div className="login-bg">
        <ForgotPassword server={normalizeServer(server)} initialUser={username} onDone={onDone} onCancel={() => setForgot(false)} />
      </div>
    );
  }
  if (moved) return <Moved server={moved.server} to={moved.to} go={(u) => (location.origin === moved.server ? (location.href = u) : setServer(u))} />;
  if (inSetup && needsSetup) {
    return <Setup server={needsSetup} onDone={onDone} onCancel={() => setInSetup(false)} onRestored={() => (setNeedsSetup(null), setInSetup(false))} />;
  }

  return (
    <div className="login-bg">
      <div className="titlebar-drag" />
      <form className="login-card" onSubmit={submit}>
        <img className="login-logo" src="./logo-banner.jpg" alt="Llamble" />
        <h1>{play.on ? "Llamble Play" : mode === "login" ? "Welcome back!" : "Create your account"}</h1>
        <p className="muted">
          {play.on ? "Games, friends and lobbies with voice." : mode === "login" ? "Sign in to your Llamble server." : "You'll need an invite from the server owner."}
        </p>
        <label style={play.on && (ownPage || atPlay()) ? { display: "none" } : undefined}>
          Server address
          <input value={server} onChange={(e) => setServer(e.target.value)} placeholder="chat.example.com or 192.168.1.20:8080" autoFocus={!server} />
        </label>
        {needsSetup && (
          <div className="invite-preview setup-banner">
            This server is brand new and hasn't been set up yet.
            <button type="button" className="btn primary small" onClick={() => setInSetup(true)}>
              Set it up
            </button>
          </div>
        )}
        {play.on && !byName && (
          <>
            <PlayAccount server={normalizeServer(server)} open={play.open} busy={app.busy} error={error || app.error} invite={invite} start={storeSignin} code={app.code} cancel={app.cancel} />
            <p className="muted small">
              <a href="#" className="play-by-name" onClick={(e) => (e.preventDefault(), setMode("login"), setError(""), setByName(true))}>
                Staff sign-in
              </a>
              {onBack && (
                <>
                  {" · "}
                  <a href="#" className="login-back" onClick={(e) => (e.preventDefault(), onBack())}>
                    {backLabel}
                  </a>
                </>
              )}
            </p>
          </>
        )}
        {!(play.on && !byName) && (<>
        {mode === "register" && (
          <>
            <label>
              Invite code or link
              <input value={invite} onChange={(e) => setInvite(e.target.value.trim())} placeholder="e.g. Xk3pQ9aB2z" />
            </label>
            {preview && (
              <div className="invite-preview">
                {preview.guild ? (
                  <>
                    You're invited to <b>{preview.guild.name}</b> · {preview.guild.member_count} member{preview.guild.member_count === 1 ? "" : "s"}
                  </>
                ) : (
                  <>Valid account invite ✓</>
                )}
              </div>
            )}
            {preview === false && <div className="form-error">That invite is invalid or expired.</div>}
          </>
        )}
        <label>
          Username
          <input value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" autoFocus={!!server} />
        </label>
        {mode === "register" && (
          <label>
            Display name <span className="muted">(optional)</span>
            <input value={display} onChange={(e) => setDisplay(e.target.value)} />
          </label>
        )}
        <label>
          Password
          <input type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete={mode === "login" ? "current-password" : "new-password"} />
        </label>
        {error && <div className="form-error">{error}</div>}
        <button className="btn primary wide" disabled={busy}>
          {busy ? "…" : mode === "login" ? "Log In" : "Create Account"}
        </button>
        <p className="muted small">
          {mode === "login" ? (
            <>
              <a href="#" onClick={(e) => (e.preventDefault(), normalizeServer(server) ? setForgot(true) : setError("Enter your server address first"))}>
                Forgot password?
              </a>
              {" · "}
              {play.on ? (
                <a href="#" onClick={(e) => (e.preventDefault(), setError(""), setByName(false))}>
                  Use a Llamble account
                </a>
              ) : (
                <>
                  Have an invite?{" "}
                  <a href="#" onClick={(e) => (e.preventDefault(), setMode("register"))}>
                    Register
                  </a>
                </>
              )}
            </>
          ) : (
            <>
              Already have an account?{" "}
              <a href="#" onClick={(e) => (e.preventDefault(), setMode("login"))}>
                Log in
              </a>
            </>
          )}
          {onBack && (
            <>
              {" · "}
              <a href="#" className="login-back" onClick={(e) => (e.preventDefault(), onBack())}>
                {backLabel}
              </a>
            </>
          )}
        </p>
        </>)}
      </form>
    </div>
  );
}
