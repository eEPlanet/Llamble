// Questions about a game lobby from someone in your call (GAME_ASK). Llamble never pulls you
// into a lobby or moves your voice without a yes:
// - bring: "Outcome wants to bring you into his Classic Board Games lobby. Join / Not now"
// - bring_move: the same, and its voice instead of the call
// - move: (already in the lobby) "...move this call to his lobby voice. OK / Stay in the call"
// - call_move: from another call: join the lobby and move to its voice
// - join_request: (to the host) someone asked to join their lobby: Let in / No
// - let_in: (to who asked) the host let them in: their app joins (no question)
// - still_here: (to everyone in an idle lobby) "Still here?": I'm here / Leave
// They show as a small strip in Llamble (never a pop-up over a game). With Llamble in the
// background the phone says it out loud and shows a notification with the two answers; on a PC
// playing another game, a small box shows on top of it. No answer in about 20 s = Not now.
import { create } from "zustand";
import { androidSend, isAndroidApp, onAndroid } from "./android";
import { call, gameName, joinLobby, leaveLobby } from "./gamehub";
import { sounds } from "./sounds";
import { toast } from "./ui";
import { setGameVoiceWanted } from "./gamevoice";
import { leaveVoice } from "./voice";

export type GameAsk = {
  id: string; kind: "bring" | "bring_move" | "move" | "call_move" | "join_request" | "let_in" | "still_here" | "follow"; lobby: string; package: string; game: string; game_name?: string;
  from: string; from_name: string; channel: string | null; at: number;
};

export const ASK_MS = 20_000;

export const useAsks = create<{ asks: GameAsk[] }>(() => ({ asks: [] }));

/** Following the others into a lobby's voice without being in the lobby (to go back). */
export const useFollowing = create<{ following: { package: string; lobby: string } | null }>(() => ({ following: null }));

const timers = new Map<string, ReturnType<typeof setTimeout>>();

/** The question in words (the strip, the spoken question and the notification). */
export function askText(a: GameAsk): string {
  const game = a.game_name || gameName(a.package, a.game);
  if (a.kind === "follow") return `${a.from_name} switched voice channels. Follow them?`;
  if (a.kind === "move") return `${a.from_name} wants to move this call to the ${game} lobby voice.`;
  if (a.kind === "join_request") return `${a.from_name} wants to join your ${game} lobby.`;
  if (a.kind === "still_here") return `Still here? The ${game} lobby closes in 2 minutes unless someone answers.`;
  if (a.kind === "bring") return `${a.from_name} wants to bring you into the ${game} lobby.`;
  return `${a.from_name} wants to bring you into the ${game} lobby and its voice.`;
}

export function askButtons(a: GameAsk): [string, string] {
  if (a.kind === "join_request") return ["Let in", "No"];
  if (a.kind === "still_here") return ["I'm here", "Leave"];
  if (a.kind === "follow") return ["Follow", "Stay"];
  return a.kind === "move" ? ["OK", "Stay in the call"] : ["Join", "Not now"];
}

export function onGameAsk(d: Omit<GameAsk, "at">) {
  if (d.kind === "let_in") {
    // the host let us in: join right away
    toast(`${d.from_name} let you in`);
    joinLobby(d.package, d.lobby);
    return;
  }
  const a: GameAsk = { ...d, at: Date.now() };
  if (a.kind === "follow") sounds.join();
  useAsks.setState((s) => ({ asks: [...s.asks.filter((x) => x.lobby !== a.lobby || x.kind !== a.kind), a].slice(-5) }));
  // no answer in time = Not now ("Still here?" waits until the lobby closes; the server decides)
  const wait = a.kind === "still_here" ? 120_000 : a.kind === "join_request" ? 60_000 : ASK_MS;
  timers.set(a.id, setTimeout(() => (a.kind === "still_here" ? dropAsk(a.id) : answerAsk(a.id, false)), wait));
  surface(a);
}

/** Answer a question (no answer in time = Not now). */
export async function answerAsk(id: string, yes: boolean) {
  const a = useAsks.getState().asks.find((x) => x.id === id);
  clearTimeout(timers.get(id));
  timers.delete(id);
  useAsks.setState((s) => ({ asks: s.asks.filter((x) => x.id !== id) }));
  unsurface(id);
  if (a?.kind === "still_here") {
    if (yes) await call(a.package, { op: "still_here" });
    else leaveLobby();
    return;
  }
  if (!a || !yes) return;
  if (a.kind === "join_request") {
    await call(a.package, { op: "let_in", user: a.from });
    return;
  }
  if (a.kind === "follow") {
    const r = await call(a.package, { op: "voice_follow", id: a.lobby, on: true });
    if (r.ok) useFollowing.setState({ following: { package: a.package, lobby: a.lobby } });
    return;
  }
  if (a.kind === "move") {
    await call(a.package, { op: "voice_back", on: false });
    return;
  }
  const r = await joinLobby(a.package, a.lobby);
  if (!r.ok) return;
  if (a.kind === "bring_move") await call(a.package, { op: "voice_back", on: false });
  if (a.kind === "call_move") {
    // out of the call, into the lobby's voice
    await leaveVoice();
    setGameVoiceWanted(a.lobby);
  }
}

/** Take a question away without answering it ("Still here?" once someone answered). */
export function dropAsk(id: string) {
  clearTimeout(timers.get(id));
  timers.delete(id);
  useAsks.setState((s) => ({ asks: s.asks.filter((x) => x.id !== id) }));
  unsurface(id);
}

/** "Still here?" for the lobby we're in (and taking it away when someone answered). */
export function onStillHere(package_: string, lobby: string, game: string, ask: boolean) {
  const old = useAsks.getState().asks.find((x) => x.kind === "still_here" && x.lobby === lobby);
  if (old) dropAsk(old.id);
  if (ask) onGameAsk({ id: "still-" + lobby + "-" + Date.now(), kind: "still_here", lobby, package: package_, game, from: "", from_name: "", channel: null });
}

// ---------------------------------------------------------------- when Llamble isn't in front

function inFront(): boolean {
  return !document.hidden && document.hasFocus();
}

function surface(a: GameAsk) {
  if (inFront()) return;
  const [yes, no] = askButtons(a);
  if (isAndroidApp) {
    androidSend("say", { text: askText(a), id: "ask-" + a.id });
    androidSend("ask", { id: a.id, title: "Llamble", body: askText(a), yes, no, timeout: ASK_MS });
    return;
  }
  window.llambleNative?.overlay?.ask?.({ id: a.id, text: askText(a), yes, no });
}

function unsurface(id: string) {
  if (isAndroidApp) androidSend("ask-close", { id });
  window.llambleNative?.overlay?.ask?.(null, id);
}

// answered on the phone's notification, or on the box over a game
onAndroid((m) => {
  if (m.event === "ask-answer" && typeof m.id === "string") answerAsk(m.id, !!m.yes);
});
window.llambleNative?.overlay?.onAskAction?.((a) => answerAsk(a.id, a.yes));
