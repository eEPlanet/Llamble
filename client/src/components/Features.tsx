// Settings → Features (the Master Admin): what this whole instance offers. Turning something off
// takes it away for everyone; the server refuses it too (server: features.rs).
import { useEffect, useState } from "react";
import { api } from "../api";
import { openModal, toast } from "../ui";
import { Toggle } from "./common";
import { linkAccount } from "../firstsetup";

export type Key = "dms" | "dms_parents" | "parties" | "calls" | "walkie" | "games" | "lobby_voice" | "apps" | "voice_rooms" | "shows" | "watch" | "cameras" | "screens";
export interface Page {
  on: Record<Key, boolean>;
  games_linked: boolean;
  kids: boolean;
  in_use: Record<string, number>;
  recordings?: Recordings;
}

const people = (n: number) => (n === 1 ? "1 person is" : `${n} people are`);

/** For the check before it goes: its name, and what happens to it. `now` says who is in it. */
export const OFF: Partial<Record<Key, { name: string; points: string[]; now: (n: number) => string }>> = {
  dms: {
    name: "DMs",
    points: ["DMs disappear for everyone, you included.", "Nobody can send one, even from an older app.", "Old messages are hidden, not deleted. They come back if you turn DMs on again.", "Invites to servers arrive in Home, under Notifications."],
    now: (n) => `${people(n)} in a DM call now. It ends.`,
  },
  parties: {
    name: "parties",
    points: ["Parties disappear for everyone, you included.", "Nobody can start one or write in one, even from an older app.", "Their chats are hidden, not deleted. They come back if you turn parties on again."],
    now: (n) => `${people(n)} in a party call now. It ends.`,
  },
  calls: {
    name: "calls",
    points: ["The call buttons disappear for everyone, you included. Voicemail stays only if Walkie is on, for missed Walkie messages.", "Nobody can call, even from an older app.", "Voicemail is hidden, and deleted after 30 days unless calls come back on."],
    now: (n) => `${people(n)} in a call now. It ends.`,
  },
  walkie: {
    name: "Walkie",
    points: ["The Walkie button disappears for everyone, you included.", "Nobody can send one, even from an older app.", "What people chose in their Walkie settings is kept."],
    now: () => "",
  },
  games: {
    name: "games",
    points: ["Play, game lobbies and game spaces disappear for everyone, you included.", "Installed games, scores and achievements are kept."],
    now: (n) => `${people(n)} in a game lobby now. It closes.`,
  },
  lobby_voice: {
    name: "voice in game lobbies",
    points: ["Nobody can talk in a game lobby. Its text chat stays."],
    now: (n) => `${people(n)} on lobby voice now. It ends.`,
  },
  apps: {
    name: "apps",
    points: ["Apps, app spaces and add-on spaces disappear for everyone, you included.", "What people keep in them isn't deleted."],
    now: (n) => `${people(n)} on voice in an app now. It ends.`,
  },
  voice_rooms: {
    name: "voice rooms",
    points: ["Voice & Video spaces disappear from every server, with the chat inside them.", "Nothing is deleted. They come back if you turn voice rooms on again.", "Game lobbies, shows and Watch Parties have their own voice, with their own switches."],
    now: (n) => `${people(n)} in a voice room now. It ends.`,
  },
  shows: {
    name: "shows",
    points: ["Show spaces disappear from every server. Nothing is deleted."],
    now: (n) => `${people(n)} at a show now. It ends.`,
  },
  watch: {
    name: "Watch Parties",
    points: ["Watch Party spaces disappear from every server. Movies and queues are kept."],
    now: (n) => `${people(n)} in a Watch Party now. It ends.`,
  },
  cameras: { name: "cameras", points: ["Nobody can turn on a camera, in calls, voice rooms or shows."], now: (n) => (n === 1 ? "1 camera is on now. It stops." : `${n} cameras are on now. They stop.`) },
  screens: { name: "screen sharing", points: ["Nobody can share their screen, in calls, voice rooms or shows."], now: (n) => (n === 1 ? "1 screen is being shared now. It stops." : `${n} screens are being shared now. They stop.`) },
};

/** "Turn off DMs?" with what happens, and who is in it right now. */
export interface Recordings {
  walkie: number;
  voicemail: number;
  walkie_hours: number;
  voicemail_days: number;
}

/** What happens to what was already recorded. */
const kept = (k: Key, r?: Recordings) => {
  if (k === "walkie" && r?.walkie)
    return [`There ${r.walkie === 1 ? "is 1 Walkie recording" : `are ${r.walkie} Walkie recordings`}. They're hidden now, and still delete themselves ${r.walkie_hours % 24 ? `${r.walkie_hours} hours` : `${r.walkie_hours / 24} days`} after they were sent, unless someone kept them. Turn Walkie back on to see what's left.`];
  if (k === "calls" && r?.voicemail)
    return [`There ${r.voicemail === 1 ? "is 1 voicemail" : `are ${r.voicemail} voicemails`}. ${r.voicemail === 1 ? "It's" : "They're"} hidden now, and DELETED after ${r.voicemail_days} days unless you turn calls back on before then.`];
  return [];
};

export function askOff(going: Key[], use: Record<string, number>, onConfirm: () => Promise<void>, recordings?: Recordings) {
  const words = going.map((k) => OFF[k]!.name);
  const what = words.length === 1 ? words[0] : words.length === 2 ? words.join(" and ") : `${words.length} features`;
  openModal({
    kind: "confirm",
    title: `Turn off ${what}?`,
    body: words.length > 2 ? `${words.join(", ").replace(/, ([^,]*)$/, " and $1").replace(/^./, (c) => c.toUpperCase())}.` : "",
    points: going.flatMap((k) => [...OFF[k]!.points, ...kept(k, recordings), ...(use[k] ? [OFF[k]!.now(use[k])] : [])]),
    danger: true,
    confirmLabel: `Turn off ${what}`,
    onConfirm,
  });
}

/** Games and apps: both need the instance linked to a Llamble account. */
export function LinkRow({ setup }: { setup?: boolean }) {
  return (
    <div className="rs-row ft-link">
      <div className="rs-row-text">
        <b>Link your Llamble account</b>
        <small>Games and apps come from the Llamble Store, so both need it</small>
      </div>
      <button className="btn small primary" onClick={() => linkAccount(setup)}>
        Link account
      </button>
    </div>
  );
}

export function FeaturesPage() {
  const [p, setP] = useState<Page | null>(null);
  const [on, setOn] = useState<Page["on"] | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const took = (r: Page) => (setP(r), setOn(r.on));
  useEffect(() => {
    api("/api/admin/features")
      .then(took)
      .catch((e) => setError(e.message));
  }, []);
  // linked in the browser window that opened: this page shows it by itself
  const unlinked = !!p && !p.games_linked;
  useEffect(() => {
    if (!unlinked) return;
    const t = setInterval(() => api("/api/admin/features").then((r: Page) => r.games_linked && took(r)).catch(() => {}), 3000);
    return () => clearInterval(t);
  }, [unlinked]);
  if (!p || !on) return error ? <div className="form-error">{error}</div> : <p className="muted">Loading…</p>;

  const changed = (Object.keys(on) as Key[]).filter((k) => on[k] !== p.on[k]);
  const put = async () => {
    setBusy(true);
    try {
      took(await api("/api/admin/features", { method: "PUT", body: Object.fromEntries(changed.map((k) => [k, on[k]])) }));
      toast("Saved");
    } finally {
      setBusy(false);
    }
  };
  const save = async () => {
    setBusy(true);
    let use = p.in_use;
    let recordings = p.recordings;
    // (who is in what right now, not when the page was opened)
    await api("/api/admin/features").then((r: Page) => ((use = r.in_use), (recordings = r.recordings))).catch(() => {});
    setBusy(false);
    const going = changed.filter((k) => !on[k] && OFF[k]);
    if (!going.length) return put().catch((e) => toast(e.message, "error"));
    askOff(going, use, put, recordings);
  };

  const talking = on.dms || on.parties;
  const sw = (k: Key, name: string, about?: string, o: { sub?: boolean; can?: boolean } = {}) => (
    <div className={"rs-row ft-row" + (o.sub ? " ft-sub" : "") + (o.can === false ? " ft-off" : "")} data-feature={k}>
      <div className="rs-row-text">
        <b>{name}</b>
        {about && <small>{about}</small>}
      </div>
      <Toggle on={on[k] && o.can !== false} disabled={o.can === false || busy} onChange={(v) => setOn({ ...on, [k]: v })} />
    </div>
  );
  return (
    <div className="ft-page">
      <h2>Features on this instance</h2>
      <p className="muted small">Turn one off and it disappears for everyone, you included. Nothing is deleted: turn it back on and it's all there.</p>
      <div className="rs-cols">
        <div>
          <section className="rs-group">
            <h3>💬 Talking to people</h3>
            {sw("dms", "DMs", "Private chats between two people")}
            {!on.dms && sw("dms_parents", "Kids and their parents can still message", "Messages only, not calls", { sub: true })}
            {sw("parties", "Parties", "Small groups outside any server")}
            {sw("calls", "Calls", "Needs DMs or parties. Voicemail goes too, unless Walkie is on", { can: talking })}
            {sw("walkie", "Walkie", "Hold a button to talk. It rings on their side, or plays out loud if they choose that. Needs DMs or parties", { can: talking })}
          </section>
          <section className="rs-group">
            <h3>📷 Video</h3>
            {sw("cameras", "Cameras", "Everywhere on this instance")}
            {sw("screens", "Screen sharing", "Everywhere on this instance")}
          </section>
        </div>
        <div>
          <section className="rs-group">
            <h3>🎮 Games and apps</h3>
            {!p.games_linked && <LinkRow />}
            {sw("games", "Games", "The Play button, lobbies and matches", { can: p.games_linked })}
            {sw("lobby_voice", "Voice in game lobbies", "Lobbies always have text chat", { sub: true, can: on.games && p.games_linked })}
            {sw("apps", "Apps", "Tools people use together", { can: p.games_linked })}
          </section>
          <section className="rs-group">
            <h3>🏠 In servers</h3>
            {sw("voice_rooms", "Voice rooms", "Voice & Video spaces. Game lobbies have their own switch")}
            {sw("shows", "Shows", "A stage with an audience, with its own voice")}
            {sw("watch", "Watch Parties", "Videos together, with their own voice")}
          </section>
        </div>
      </div>
      <p className="muted small">Always there: text chat in servers, friends, blocking, reporting and help. Server owners and roles can't turn on what's off here.</p>
      <div className="ft-foot">
        <button className="btn primary" disabled={busy || !changed.length} onClick={save}>
          Save
        </button>
      </div>
    </div>
  );
}
