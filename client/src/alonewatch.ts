// Runs the "You're the only one here" rule (alone.ts) for the voice room you're in, and tells
// you with a notification when the app isn't in front (it's how you find out you're still in
// there). The notice itself is AloneBar in components/Calls.tsx.
import { quiet } from "./silence";
import { create } from "zustand";
import { ALONE_MS, NOT_ALONE, aloneStay, aloneStep, type Alone } from "./alone";
import { useStore } from "./store";
import { useVoice } from "./voice";

export const useAlone = create<Alone>(() => NOT_ALONE);

/** for tests: `localStorage["llamble.aloneMs"]` shortens the wait */
function after(): number {
  const n = Number(localStorage.getItem("llamble.aloneMs"));
  return n > 0 ? n : ALONE_MS;
}

function tick() {
  const v = useVoice.getState();
  const s = useStore.getState();
  const ch = v.channelId ? s.channels[v.channelId] : undefined;
  // a server's voice room only: DM and party calls ring and end by themselves
  const room = ch?.guild_id && v.status !== "idle" ? ch.id : null;
  const me = s.me?.id;
  let others = 0;
  if (room) for (const st of Object.values(s.voiceStates)) if (st.channel_id === room && st.user_id !== me) others++;
  const was = useAlone.getState();
  const now = aloneStep(was, room, others, Date.now(), after());
  if (now === was) return;
  useAlone.setState(now, true);
  if (now.show && !was.show) tell(ch?.name || "the voice room", ch?.id, ch?.guild_id);
}

function tell(name: string, channel_id?: string, guild_id?: string | null) {
  if (!document.hidden && document.hasFocus()) return;
  if (quiet("other")) return;
  if (localStorage.getItem("llamble.notifications") === "off" || !("Notification" in window)) return;
  try {
    if (Notification.permission !== "granted") return;
    const n = new Notification("You're the only one here", { body: `You're still in ${name}, and your mic may be on.`, silent: true, tag: "alone", data: { channel_id, guild_id: guild_id || null } });
    n.onclick = () => {
      (window as any).llambleNative?.focus?.();
      window.focus();
    };
  } catch {}
}

export function stayAlone() {
  useAlone.setState(aloneStay(useAlone.getState()), true);
}

setInterval(tick, 5000);
useVoice.subscribe((v, p) => v.channelId !== p.channelId && tick());
useStore.subscribe((s, p) => s.voiceStates !== p.voiceStates && tick());
