// Questions about a game lobby from someone in your call (GAME_ASK). Llamble never pulls you
// into a lobby or moves your voice without a yes:
// - bring: "Outcome wants to bring you into his Classic Board Games lobby. Join / Not now"
// - bring_move: the same, and its voice instead of the call
// - move: (already in the lobby) "...move this call to his lobby voice. OK / Stay in the call"
// - call_move: from another call: join the lobby and move to its voice
// They show as a small strip in Llamble (never a pop-up over a game). With Llamble in the
// background the phone says it out loud and shows a notification with the two answers; on a PC
// playing another game, a small box shows on top of it. No answer in about 20 s = Not now.
import { create } from "zustand";
import { androidSend, isAndroidApp, onAndroid } from "./android";
import { call, gameName, joinLobby } from "./gamehub";
import { setGameVoiceWanted } from "./gamevoice";
import { leaveVoice } from "./voice";

export type GameAsk = {
  id: string; kind: "bring" | "bring_move" | "move" | "call_move"; lobby: string; package: string; game: string; game_name?: string;
  from: string; from_name: string; channel: string | null; at: number;
};

export const ASK_MS = 20_000;

export const useAsks = create<{ asks: GameAsk[] }>(() => ({ asks: [] }));

const timers = new Map<string, ReturnType<typeof setTimeout>>();

/** The question in words (the strip, the spoken question and the notification). */
export function askText(a: GameAsk): string {
  const game = a.game_name || gameName(a.package, a.game);
  if (a.kind === "move") return `${a.from_name} wants to move this call to the ${game} lobby voice.`;
  if (a.kind === "bring") return `${a.from_name} wants to bring you into the ${game} lobby.`;
  return `${a.from_name} wants to bring you into the ${game} lobby and its voice.`;
}

export function askButtons(a: GameAsk): [string, string] {
  return a.kind === "move" ? ["OK", "Stay in the call"] : ["Join", "Not now"];
}

export function onGameAsk(d: Omit<GameAsk, "at">) {
  const a: GameAsk = { ...d, at: Date.now() };
  useAsks.setState((s) => ({ asks: [...s.asks.filter((x) => x.lobby !== a.lobby || x.kind !== a.kind), a].slice(-5) }));
  timers.set(a.id, setTimeout(() => answerAsk(a.id, false), ASK_MS));
  surface(a);
}

/** Answer a question (no answer in time = Not now). */
export async function answerAsk(id: string, yes: boolean) {
  const a = useAsks.getState().asks.find((x) => x.id === id);
  clearTimeout(timers.get(id));
  timers.delete(id);
  useAsks.setState((s) => ({ asks: s.asks.filter((x) => x.id !== id) }));
  unsurface(id);
  if (!a || !yes) return;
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
