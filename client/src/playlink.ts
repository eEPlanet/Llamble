// Llamble Play from the normal app. The app talks to one server at a time, so Play sits beside
// your own Llamble as a second saved sign-in: the Play page asks it what games it has, and
// opening one moves the app over (a reload, so nothing of one server's state is left in the
// other's). "Back to your Llamble" moves it back. Someone with no Llamble just stays on Play.
//
// Nothing here talks to Llamble Play until the person opens the Play page or the first screen.
import { create } from "zustand";
import { api, ApiError, normalizeServer, session, setSession } from "./api";
import { androidListener, isAndroidApp } from "./android";
import { usePlay } from "./play";
import { useVoice } from "./voice";
import { useGameVoice } from "./gamevoice";
import { openModal } from "./ui";
import type { GamePackage } from "./gamehub";

export const PLAY_SERVER = "https://play.llamble.com";
const LS_PLAY = "llamble.play";
const LS_HOME = "llamble.home";
const LS_AT = "llamble.at";
const SS_OPEN = "llamble.play.open";
const SS_LATER = "llamble.home.later";

type Saved = { server: string; token: string };
const read = (k: string): Saved | null => {
  try {
    const v = JSON.parse(localStorage.getItem(k) || "null");
    return v && typeof v.server === "string" ? { server: v.server, token: String(v.token || "") } : null;
  } catch {
    return null;
  }
};
const write = (k: string, v: Saved | null) => (v ? localStorage.setItem(k, JSON.stringify(v)) : localStorage.removeItem(k));

/** The apps (Windows, Mac, Linux, Android): they pick a server; a browser is already on one. */
export const isApp = () => !!window.llambleNative || isAndroidApp;

/** The app is on Llamble Play now, moved there from this device's own choice. */
export const atPlay = () => localStorage.getItem(LS_AT) === "play";
/** Your own Llamble, kept while the app is on Play. */
export const homeLlamble = () => (atPlay() ? read(LS_HOME) : null);

export const usePlayLink = create<{
  server: string; token: string;
  state: "unknown" | "checking" | "up" | "down";
  /** new accounts need no invite */
  open: boolean;
  games: GamePackage[] | null;
  /** a tester asked for the address box */
  testing: boolean;
}>(() => ({ server: read(LS_PLAY)?.server || PLAY_SERVER, token: read(LS_PLAY)?.token || "", state: "unknown", open: false, games: null, testing: false }));

const save = () => {
  const { server, token } = usePlayLink.getState();
  write(LS_PLAY, server === PLAY_SERVER && !token ? null : { server, token });
};

export function setPlayToken(token: string) {
  usePlayLink.setState({ token, ...(token ? {} : { games: null }) });
  save();
}

/** Another address for Llamble Play (testing). Empty: the usual one. */
export async function setPlayServer(address: string) {
  usePlayLink.setState({ server: normalizeServer(address) || PLAY_SERVER, token: "", games: null, state: "unknown", open: false });
  save();
  await checkPlay();
}

/** Is Llamble Play there? (Asked only from the Play page and the first screen.) */
export async function checkPlay() {
  const { server } = usePlayLink.getState();
  usePlayLink.setState((s) => ({ state: s.state === "up" ? "up" : "checking" }));
  try {
    const i = await api("/api/info", { server, token: null });
    if (usePlayLink.getState().server !== server) return;
    usePlayLink.setState({ state: i.play ? "up" : "down", open: !!i.play_signups_open });
  } catch {
    if (usePlayLink.getState().server === server) usePlayLink.setState({ state: "down" });
  }
}

/** The games on Play (signed in there). */
export async function loadPlayGames() {
  const { server, token } = usePlayLink.getState();
  if (!token) return;
  try {
    const r = await api("/api/games", { server, token });
    if (usePlayLink.getState().token === token) usePlayLink.setState({ games: r.packages || [] });
  } catch (e) {
    // signed out there (or banned): ask to sign in again
    if (e instanceof ApiError && e.status === 401) setPlayToken("");
  }
}

const inVoice = () => !!useVoice.getState().channelId || !!useGameVoice.getState().joined;

/** Moving to the other server ends voice here: say so first. */
function leaving(to: string, go: () => void, ask = true) {
  if (!ask || !inVoice()) return go();
  openModal({ kind: "confirm", title: `Go to ${to}?`, body: "You're in voice here. Going there leaves it.", confirmLabel: "Leave voice and go", onConfirm: go });
}

/** Move the app to Llamble Play (and open a game there). */
export function goPlay(openPackage?: string) {
  leaving("Llamble Play", () => {
    const { server, token } = usePlayLink.getState();
    if (!atPlay()) {
      write(LS_HOME, session.server && session.token ? { server: session.server, token: session.token } : null);
      localStorage.setItem(LS_AT, "play");
    }
    if (openPackage) sessionStorage.setItem(SS_OPEN, openPackage);
    setSession(server, token);
    listenHome();
    location.reload();
  });
}

/** Back to your own Llamble; with none yet, to the screen where you join one. */
export function leavePlay(invite?: string, later?: Record<string, unknown>, ask = true) {
  leaving("your Llamble", () => {
    const home = homeLlamble();
    // "Join a Llamble" while playing goes to the joining page; "Back" on Play's sign-in page doesn't
    const joining = !!session.token || !!invite;
    localStorage.removeItem(LS_AT);
    localStorage.removeItem(LS_HOME);
    if (invite) sessionStorage.setItem("llamble.invite", "invite/" + invite);
    if (later) sessionStorage.setItem(SS_LATER, JSON.stringify(later));
    setSession(home?.server || "", home?.token || "");
    if (!home) localStorage.removeItem("llamble.server");
    if (!home && joining) sessionStorage.setItem("llamble.first", "join");
    location.reload();
  }, ask);
}

/** Signed out of Play while the app is on it: forget that sign-in only, never your Llamble's. */
export function playSignedOut() {
  setPlayToken("");
  localStorage.setItem("llamble.server", usePlayLink.getState().server);
}

/** The Android app keeps notifying about your own Llamble while you're on Play. */
export function listenHome() {
  const home = homeLlamble();
  if (home) androidListener(home.server, home.token);
}

/** The game to open after moving to Play (once). */
export function takePlayOpen(): string | null {
  const v = sessionStorage.getItem(SS_OPEN);
  sessionStorage.removeItem(SS_OPEN);
  return v;
}

/** A tapped notification from your own Llamble while on Play: done after moving back (once). */
export function takeHomeLater(): any {
  const v = sessionStorage.getItem(SS_LATER);
  sessionStorage.removeItem(SS_LATER);
  return v ? JSON.parse(v) : null;
}

/** On Play: the sign-in made on its own page is the one to keep. */
export function keepPlaySession() {
  if (!atPlay() || !session.token) return;
  usePlayLink.setState({ server: session.server, token: session.token });
  save();
}

export const playHere = () => usePlay.getState().on;

// ---------------------------------------------------------------- signing in from the app

/** The store's page for it: someone not signed in there gets "create an account" or "sign in". */
export const storePage = (url: string, register: boolean) => (register ? `${url}&new=1` : url);

/** Sign in to Play with a Llamble account from the app: opens the browser, then waits until
 *  the person said yes there. Returns the session. `onCode` gets the number to show. */
export async function appSignin(server: string, register: boolean, invite: string, onCode: (code: string) => void, stopped: () => boolean): Promise<string | null> {
  const r = await api("/api/play/signin/start", { server, token: null, body: { server, adult: register, login: !register, invite, app: true } });
  if (!r.poll) throw new Error("Llamble Play needs an update before you can sign in from the app.");
  if (!/^https?:\/\//i.test(String(r.url))) throw new Error("That didn't work. Try again.");
  onCode(r.code);
  window.open(storePage(r.url, register), "_blank", "noopener");
  while (!stopped()) {
    await new Promise((f) => setTimeout(f, 2000));
    if (stopped()) return null;
    try {
      const p = await api("/api/play/signin/poll", { server, token: null, body: { poll: r.poll } });
      if (p.token) return p.token;
    } catch (e) {
      // a dropped connection: keep asking
      if (!(e instanceof ApiError && e.status === 0)) throw e;
    }
  }
  return null;
}
