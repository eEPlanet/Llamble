// The app's first screen (join a Llamble, start one, or skip and just play), and signing in to
// Llamble Play from the app.
import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { appSignin, checkPlay, goPlay, PLAY_SERVER, setPlayServer, setPlayToken, usePlayLink } from "../playlink";

/** "Sign in with your Llamble account" from the app: the browser opens, the app waits. */
export function useAppSignin(server: string, onToken: (token: string) => void) {
  const [code, setCode] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const run = useRef(0);
  useEffect(() => () => void run.current++, []);
  const cancel = () => {
    run.current++;
    setBusy(false);
    setCode("");
  };
  const start = async (register: boolean, invite: string) => {
    setError("");
    const mine = ++run.current;
    setBusy(true);
    try {
      const t = await appSignin(server, register, invite, setCode, () => run.current !== mine);
      if (t && run.current === mine) onToken(t);
    } catch (e: any) {
      if (run.current === mine) setError(e.message);
    } finally {
      if (run.current === mine) cancel();
    }
  };
  return { code, error, busy, start, cancel };
}

export function SigninCode({ code, cancel }: { code: string; cancel: () => void }) {
  return (
    <div className="play-code" role="status">
      <div>Finish in the browser window that opened. It shows this number too:</div>
      <div className="play-code-n">{code}</div>
      <button type="button" className="btn secondary small" onClick={cancel}>
        Cancel
      </button>
    </div>
  );
}

/** Getting into Llamble Play with a Llamble account (the store's, the same one everywhere):
 *  register, which needs an invite code while sign-ups are closed, or log in, which never does.
 *  `start` opens the store for the rest. */
export function PlayAccount({ server, open, busy, error, invite: given = "", start, code, cancel }: {
  server: string; open: boolean; busy: boolean; error: string; invite?: string;
  start: (register: boolean, invite: string) => void;
  /** the number to compare while the browser is open (what was typed stays, for Cancel or an error) */
  code: string; cancel: () => void;
}) {
  const [adult, setAdult] = useState(false);
  const [invite, setInvite] = useState(given);
  const [problem, setProblem] = useState("");
  useEffect(() => void (given && setInvite(given)), [given]);
  const register = async () => {
    setProblem("");
    if (open) {
      if (!adult) return setProblem('Tick "I am 18 or over" first');
      return start(true, "");
    }
    // a whole invite link works too
    const inv = /invite\/([^@/?#\s]+)/i.exec(invite)?.[1] || invite.trim();
    if (!inv) return setProblem("Paste your invite code first. Llamble Play is invite only while we test it.");
    if (!adult) return setProblem('Tick "I am 18 or over" first');
    try {
      await api(`/api/invites/${encodeURIComponent(inv)}`, { server, token: null });
    } catch (e: any) {
      return setProblem(e.status === 0 ? "Can't reach Llamble Play right now. Try again in a moment." : "That invite code isn't valid, or it's used up.");
    }
    start(true, inv);
  };
  if (code) return <SigninCode code={code} cancel={cancel} />;
  return (
    <div className="play-join">
      {!open && (
        <div className="play-invite-code">
          <label htmlFor="play-invite">Invite code</label>
          <input
            id="play-invite"
            value={invite}
            onChange={(e) => setInvite(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), register())}
            placeholder="Paste it here"
            autoComplete="off"
          />
          <div className="muted small">You need one to register while we test.</div>
        </div>
      )}
      <label className="check-row">
        <input type="checkbox" checked={adult} onChange={(e) => setAdult(e.target.checked)} /> I am 18 or over
      </label>
      {(problem || error) && <div className="form-error">{problem || error}</div>}
      <button type="button" className="btn primary wide" disabled={busy} onClick={register}>
        {busy ? "Opening your browser…" : "Register a new account"}
      </button>
      <p className="muted small play-have">
        Already have a Llamble account?{" "}
        <button type="button" className="link-btn small" disabled={busy} onClick={() => (setProblem(""), start(false, ""))}>
          Log in
        </button>
        {" · "}
        <a href="https://store.llamble.com/help" target="_blank" rel="noreferrer">
          Need help?
        </a>
      </p>
    </div>
  );
}

/** Getting into Llamble Play from the app: inside the first screen or the Play page. */
export function PlayJoin({ onDone }: { onDone: () => void }) {
  const { server, open } = usePlayLink();
  const s = useAppSignin(server, (t) => {
    setPlayToken(t);
    onDone();
  });
  return <PlayAccount server={server} open={open} busy={s.busy} error={s.error} start={s.start} code={s.code} cancel={s.cancel} />;
}

/** Testing Llamble Play at another address: nothing shows this but five quick taps on the first
 *  screen's picture or the Play page's title. */
export function useTestTaps() {
  const taps = useRef<number[]>([]);
  return () => {
    const now = Date.now();
    taps.current = [...taps.current.filter((t) => now - t < 3000), now];
    if (taps.current.length >= 5) {
      taps.current = [];
      usePlayLink.setState({ testing: true });
    }
  };
}

/** The address box for testers (see useTestTaps). */
export function PlayAddress() {
  const { server, state, testing } = usePlayLink();
  const [address, setAddress] = useState(server === PLAY_SERVER ? "" : server);
  if (!testing) return null;
  return (
    <form
      className="play-address"
      onSubmit={(e) => {
        e.preventDefault();
        setPlayServer(address);
      }}
    >
      <label htmlFor="play-address">Testing: Llamble Play's address</label>
      <div className="row gap">
        <input id="play-address" className="grow" value={address} onChange={(e) => setAddress(e.target.value)} placeholder="192.168.1.20:8091 (empty: the official one)" autoFocus />
        <button className="btn secondary">Use it</button>
      </div>
      <div className="muted small">{state === "down" ? "No answer from it." : state === "up" ? "Connected." : "Checking…"}</div>
    </form>
  );
}

export function FirstRun({ onJoin }: { onJoin: () => void }) {
  const state = usePlayLink((p) => p.state);
  const token = usePlayLink((p) => p.token);
  const [skip, setSkip] = useState(false);
  const tap = useTestTaps();
  useEffect(() => void checkPlay(), []);
  return (
    <div className="login-bg">
      <div className="titlebar-drag" />
      <div className="login-card first-run">
        <img className="login-logo" src="./logo-banner.jpg" alt="Llamble" onClick={tap} />
        <h1>Welcome to Llamble</h1>
        <p className="muted">Chat, voice and games on a server you or a friend runs.</p>
        <button type="button" className="first-opt" onClick={onJoin}>
          <b>Join a Llamble</b>
          <span className="muted small">You have an address, an invite, or an account on one.</span>
        </button>
        <button type="button" className="first-opt" onClick={() => window.open("https://github.com/eEPlanet/Llamble/blob/main/docs/INSTALL.md", "_blank", "noopener")}>
          <b>Start my own Llamble</b>
          <span className="muted small">Opens the setup guide in your browser. Come back and join it when it's running.</span>
        </button>
        {state === "up" && (
          <div className={"first-opt" + (skip ? " on" : "")}>
            <button type="button" className="first-opt-head" aria-expanded={skip} onClick={() => (token ? goPlay() : setSkip(!skip))}>
              <b>Skip for now, just play</b>
              <span className="muted small">Games, friends and lobbies with voice on Llamble Play. No server needed, and you can join a Llamble later.</span>
            </button>
            {skip && <PlayJoin onDone={() => goPlay()} />}
          </div>
        )}
        <PlayAddress />
      </div>
    </div>
  );
}
