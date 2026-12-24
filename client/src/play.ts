// Llamble Play (a Llamble started with LLAMBLE_PLAY=1): games and voice only for players.
// Staff (admins) get the normal app; players get the Play app (components/Play.tsx).
import { create } from "zustand";
import { api, session } from "./api";

export const usePlay = create<{ on: boolean; open: boolean; loaded: boolean }>(() => ({ on: false, open: false, loaded: false }));

/** Ask the server whether it's Llamble Play (and whether sign-ups are open). */
export async function loadPlay(server = session.server) {
  try {
    const i = await api("/api/info", { server, token: null });
    usePlay.setState({ on: !!i.play, open: !!i.play_signups_open, loaded: true });
    return i;
  } catch {
    usePlay.setState({ loaded: true });
    return null;
  }
}

/** This person sees the Play app: the server is Llamble Play and they aren't staff. */
export const playFor = (me: { is_admin?: boolean } | null | undefined) => usePlay.getState().on && !!me && !me.is_admin;
export const usePlayFor = (me: { is_admin?: boolean } | null | undefined) => usePlay((p) => p.on) && !!me && !me.is_admin;
