import { homeOf, selectChannel, useStore } from "./store";

// "Open this chat" from outside the page (a tapped Android notification). The app may hand it
// over before we're signed in or before the chats have loaded (a cold start), so it waits here
// until the chat is known, then opens it. While it waits, startup doesn't pick a place of its own.

type Want = { channel_id: string; guild_id?: string | null; missingSince?: number };
let want: Want | null = null;

/** a chat waiting to open (startup leaves the selection alone while there is one) */
export function pendingOpen(): Want | null {
  return want;
}

export function requestOpenChannel(channel_id: string, guild_id?: string | null) {
  want = { channel_id, guild_id: guild_id || null };
  tryOpen();
}

function tryOpen() {
  if (!want) return;
  const s = useStore.getState();
  if (!s.ready || !s.me) return;
  const ch = s.channels[want.channel_id];
  if (!ch) {
    // signed in and loaded, but not a chat we can see (left it, or it was deleted): give up after a while
    want.missingSince ??= Date.now();
    if (Date.now() - want.missingSince > 10_000) want = null;
    return;
  }
  want = null;
  selectChannel(homeOf(ch), ch.id);
}

useStore.subscribe(tryOpen);
// a chat that never shows up still gets dropped even if nothing else changes
setInterval(() => want?.missingSince && tryOpen(), 2_000);
