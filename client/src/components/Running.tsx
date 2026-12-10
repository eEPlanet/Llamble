// What's running (for the people who manage games and apps): every game or app program running
// on this Llamble (or on a player's PC), since when and why, with Stop. The program is never
// called a server here ("server" means a Llamble community): it's Running, Starting…, Not
// running, or Hosted by <name>.
import { useEffect, useState } from "react";
import { api } from "../api";
import { runText } from "../apps";
import { openModal, toast } from "../ui";

function ago(ms: number | null | undefined) {
  if (!ms) return "";
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h} h ${m % 60} min ago`;
  return new Date(ms).toLocaleString();
}

function inTime(ms: number | null | undefined) {
  if (!ms) return "";
  const s = Math.max(0, Math.round((ms - Date.now()) / 1000));
  if (s < 60) return "in under a minute";
  return `in ${Math.round(s / 60)} min`;
}

export function WhatsRunning() {
  const [d, setD] = useState<any>(null);
  const [, tick] = useState(0);
  const load = () =>
    api("/api/apps/running")
      .then(setD)
      .catch((e) => toast(e.message, "error"));
  useEffect(() => {
    load();
    const t = setInterval(() => (load(), tick((n) => n + 1)), 10_000);
    return () => clearInterval(t);
  }, []);
  if (!d) return <p className="muted">Loading…</p>;
  const stop = (i: any) =>
    openModal({
      kind: "confirm",
      title: `Stop ${i.name}?`,
      body:
        i.kind === "app"
          ? `${i.name} stops now. Anything in progress is lost, and it starts again when someone opens it.`
          : `${i.name} stops now, and games being played on it end. It starts again when someone starts a game.`,
      danger: true,
      confirmLabel: "Stop",
      onConfirm: () =>
        api("/api/apps/running/stop", { body: i.stop })
          .then((r) => (setD(r), toast(`${i.name} stopped`)))
          .catch((e) => toast(e.message, "error")),
    });
  return (
    <div>
      <h2>What's running</h2>
      <p className="muted small">
        Games and apps run a program on this Llamble while they're used. Apps stop after {Math.round((d.default_idle_s || 600) / 60)} minutes with nobody in them (change it per app in Apps on this Llamble); games stop soon after their last
        game.
      </p>
      {!d.items.length && <p className="muted">Nothing is running.</p>}
      {d.items.map((i: any) => (
        <div key={`${i.kind}:${i.id}:${i.version}:${i.stop?.process ?? ""}:${i.stop?.referee ? "r" : ""}`} className="running-row">
          <div className="grow">
            <div>
              <b>{i.name}</b> <span className="muted small">{i.kind === "app" ? "App" : "Game"} · {i.version}</span>{" "}
              <span className={"role-chip" + (i.state === "running" ? " has" : "")}>{i.hosted_by ? `Hosted by ${i.hosted_by.name}` : runText(i.state)}</span>
              {i.always_on && <span className="role-chip">Always on</span>}
            </div>
            <div className="muted small">
              {i.since ? `Since ${new Date(i.since).toLocaleTimeString()} (${ago(i.since)})` : ""}
              {i.stops_at ? ` · stops ${inTime(i.stops_at)} unless someone opens it` : ""}
            </div>
            <ul className="small">
              {(i.why || []).map((w: any, n: number) => (
                <li key={n}>{w.text}</li>
              ))}
            </ul>
          </div>
          <button className="btn small red" onClick={() => stop(i)}>
            Stop
          </button>
        </div>
      ))}
      {d.not_running?.length > 0 && (
        <>
          <h3>Apps not running</h3>
          {d.not_running.map((a: any) => (
            <div key={a.id} className="running-row">
              <div className="grow">
                <b>{a.name}</b> <span className={"role-chip" + (a.state === "crashed" ? " danger" : "")}>{runText(a.state)}</span>
                {a.always_on && <span className="role-chip">Always on</span>}
                {a.stopped_why && (
                  <div className="muted small">
                    {a.stopped_why[0].toUpperCase() + a.stopped_why.slice(1)} ({ago(a.stopped_at)})
                  </div>
                )}
              </div>
            </div>
          ))}
        </>
      )}
    </div>
  );
}
