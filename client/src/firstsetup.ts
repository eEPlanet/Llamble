// The first-time setup of a new instance (server: firstsetup.rs). The Master Admin's app gets it
// at sign-in; the pages are components/SetupWalk.tsx.
import { api, session } from "./api";
import { useStore } from "./store";
import { toast } from "./ui";

export interface SetupState {
  /** "choice", "1" to "6", "router" (the steps after page 4), "ready", "advanced" or "done" */
  step: string;
  /** the page "Finish later" left ("" = none) */
  left_at: string;
  who: "" | "family" | "friends" | "work" | "other";
  away: "" | "home" | "direct" | "relay";
  /** wanted once the Llamble account is linked */
  games: boolean;
  apps: boolean;
  hidden: boolean;
  linked: boolean;
  todo: ("walk" | "away" | "backups" | "link")[];
  /** hasn't had the welcome tour */
  tour?: boolean;
}

export const loadSetup = async () => took(await api("/api/admin/setup"));
export const saveSetup = async (body: Partial<SetupState>) => took(await api("/api/admin/setup", { method: "PUT", body }));

function took(v: SetupState): SetupState {
  const setup = { ...v, tour: useStore.getState().setup?.tour };
  useStore.setState({ setup });
  return setup;
}

/** Sign in to the Llamble account in a browser window. `setup`: games come on only if they said
 *  so in the walkthrough. */
export async function linkAccount(setup = false) {
  try {
    const r = await api("/api/games/admin/link", { body: { server: session.server || location.origin, setup } });
    window.open(r.url, "_blank", "noopener");
    toast("Finish in the browser window that opened");
  } catch (e: any) {
    toast(e.message, "error");
  }
}

export function saveText(name: string, text: string) {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
}
