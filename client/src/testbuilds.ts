import { useSyncExternalStore } from "react";
import { androidSend, isAndroidApp } from "./android";

// "Get test builds" (Settings → About), for the Windows and Android apps. Off: the app stays on
// stable releases, except that it follows a server running a newer test build (docs/RELEASES.md).
// On: the app takes every test build as soon as it's out.
const KEY = "llamble.testBuilds";
const subs = new Set<() => void>();
let on = localStorage.getItem(KEY) === "1";

export function useTestBuilds(): boolean {
  return useSyncExternalStore(
    (f) => {
      subs.add(f);
      return () => subs.delete(f);
    },
    () => on,
  );
}

export function setTestBuilds(v: boolean) {
  on = v;
  if (v) localStorage.setItem(KEY, "1");
  else localStorage.removeItem(KEY);
  subs.forEach((f) => f());
}

/** Tell the app (Windows or Android) what its server runs and what this person chose. */
export function sendUpdatePrefs(server: string, testBuilds: boolean) {
  const v = server && server !== "0.0.0" ? server : "";
  window.llambleNative?.updatePrefs?.({ server: v, testBuilds });
  if (isAndroidApp) androidSend("update-prefs", { server: v, test_builds: testBuilds });
}

/** Only the apps update themselves; the web app is always the server's own. */
export const appUpdates = () => !!window.llambleNative?.updatePrefs || isAndroidApp;
