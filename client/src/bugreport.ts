// "Report a bug": the recent warnings and errors in this app (kept in memory only, never sent
// unless the person ticks "Include recent app logs" and sees them first), and what the report
// says about this app and device.
import { isAndroidApp } from "./android";

const MAX = 150;
const lines: string[] = [];

function text(a: unknown): string {
  if (a instanceof Error) return `${a.name}: ${a.message}`;
  if (typeof a === "string") return a;
  try {
    return JSON.stringify(a);
  } catch {
    return String(a);
  }
}

/** Strips things that identify people or let someone in: tokens, keys, emails, long ids. */
export function scrub(s: string): string {
  return s
    .replace(/(access_token|token|key|password|secret|code)=([^&\s"']+)/gi, "$1=…")
    .replace(/Bearer\s+[A-Za-z0-9._~+/=-]+/g, "Bearer …")
    .replace(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, "(email)")
    .replace(/\b[A-Za-z0-9_-]{32,}\b/g, "…");
}

function push(level: string, args: unknown[]) {
  const t = new Date().toISOString().slice(11, 19);
  lines.push(`${t} ${level} ${scrub(args.map(text).join(" ")).slice(0, 500)}`);
  if (lines.length > MAX) lines.splice(0, lines.length - MAX);
}

let installed = false;
/** Called once at start: keeps a copy of console warnings/errors and uncaught errors. */
export function installLogCapture() {
  if (installed) return;
  installed = true;
  for (const level of ["warn", "error"] as const) {
    const orig = console[level].bind(console);
    console[level] = (...args: unknown[]) => {
      push(level, args);
      orig(...args);
    };
  }
  window.addEventListener("error", (e) => push("uncaught", [e.message, e.filename ? `${e.filename.split("/").pop()}:${e.lineno}` : ""]));
  window.addEventListener("unhandledrejection", (e) => push("unhandled", [e.reason]));
}

export function recentLogs(): string {
  return lines.join("\n");
}

/** Which app this is, for the report. */
export function clientInfo() {
  const platform = isAndroidApp ? "android" : window.llambleNative ? `desktop-${window.llambleNative.platform}` : "web";
  return { app: __APP_VERSION__, platform, device: navigator.userAgent.slice(0, 200) };
}
