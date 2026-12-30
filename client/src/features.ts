/** What the whole instance has turned off (Settings → Features; server: features.rs, which
 *  refuses every one of these). The app reads it to leave out what isn't there for anyone.
 *  A restricted member's own limits are a separate thing (limits.ts). */
import { useStore } from "./store";
import type { MsgTab, State } from "./store";

export interface Features {
  dms: boolean;
  /** with DMs off, kids and their parents can still message each other */
  dms_parents: boolean;
  parties: boolean;
  /** calls and voicemail (needs DMs or parties) */
  calls: boolean;
  /** hold to talk (needs DMs or parties) */
  walkie: boolean;
  voice_rooms: boolean;
  shows: boolean;
  lobby_voice: boolean;
  apps: boolean;
  cameras: boolean;
  screens: boolean;
}

/** Is this on here? (An older server doesn't say: then everything is.) */
export const featureOn = (k: keyof Features, s: State = useStore.getState()): boolean => s.config.features?.[k] !== false;
export const useFeature = (k: keyof Features): boolean => useStore((s) => featureOn(k, s));

/** Your kids, or your parents, when they're the only people you can message here. */
export const familyOnly = (s: State) => !featureOn("dms", s) && featureOn("dms_parents", s) && s.family.length > 0;

/** Can I message this person (null: anyone at all)? */
export const canMessage = (userId: string | null, s: State = useStore.getState()): boolean =>
  featureOn("dms", s) || (familyOnly(s) && (userId === null || s.family.some((u) => u.id === userId)));
export const useCanMessage = (userId: string | null): boolean => useStore((s) => canMessage(userId, s));

/** Can I call one person? (Kids and parents can message with DMs off, never call.) */
export const canCall = (s: State = useStore.getState()): boolean => featureOn("dms", s) && featureOn("calls", s);
export const useCanCall = (): boolean => useStore((s) => canCall(s));

/** What's left of Talk. None: the Talk button isn't there either. */
export function talkTabs(s: State = useStore.getState()): MsgTab[] {
  const tabs: MsgTab[] = [];
  if (canMessage(null, s)) tabs.push("@me");
  if (featureOn("parties", s)) tabs.push("@parties");
  // (missed Walkie messages wait in Voicemail too)
  if ((featureOn("calls", s) || s.config.walkie?.on) && (featureOn("dms", s) || featureOn("parties", s))) tabs.push("@voicemail");
  return tabs;
}

/** What's off for everyone, in words. */
export function wholeOff(s: State): string[] {
  const words: [keyof Features, string][] = [["dms", "DMs"], ["parties", "parties"], ["calls", "calls"], ["walkie", "Walkie"], ["voice_rooms", "voice rooms"], ["shows", "shows"], ["lobby_voice", "voice in game lobbies"], ["apps", "apps"], ["cameras", "cameras"], ["screens", "screen sharing"]];
  const off = words.filter(([k]) => !featureOn(k, s)).map(([, w]) => w);
  if (s.config.games?.on === false) off.push("games");
  if (s.config.watch?.on === false) off.push("Watch Parties");
  return off;
}

/** The page you're on may be gone (it was turned off while you had it open): back to Home. */
export function leaveGone(s: State): Partial<State> {
  const home: Partial<State> = { selectedGuild: "@home", homePage: "board" };
  const g = s.selectedGuild;
  if (g === "@me" || g === "@parties" || g === "@voicemail") {
    const tabs = talkTabs(s);
    return tabs.includes(g) ? {} : tabs.length ? { selectedGuild: tabs[0] } : home;
  }
  if ((g.startsWith("@app:") || g.startsWith("@device:") || g === "@lobby" || (g === "@home" && s.homePage === "apps")) && !featureOn("apps", s)) return home;
  return {};
}
