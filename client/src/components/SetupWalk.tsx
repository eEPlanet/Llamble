// The first-time setup of a new instance, for its Master Admin: walkthrough or advanced, six
// pages, what's ready, and what was left for later on Home. Each page saves when you press Next,
// through the same requests as the Settings pages, so it can be run again at any time.
import { useEffect, useRef, useState } from "react";
import { api, formatBytes, TZ } from "../api";
import { linkAccount, loadSetup, saveSetup, saveText, type SetupState } from "../firstsetup";
import { useStore } from "../store";
import { offerTutorial, useTour } from "../tutorial";
import { closeModal, copy, openModal, toast, useUI } from "../ui";
import { Toggle } from "./common";
import { askOff, LinkRow, type Key, type Page as FeaturePage } from "./Features";
import { inviteLink } from "./Modals";
import { ModelPicker } from "./ModelPicker";
import { RemoteAccess } from "./Settings";
import type { Place } from "./Backups";

const oops = (e: any) => toast(e.message, "error");
const save = (b: Partial<SetupState>) => saveSetup(b).catch(oops);

const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const clock = (m: number) => new Date(2000, 0, 1, Math.floor(m / 60), m % 60).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** Closed for good (or for now): the welcome tour comes next, if they haven't had it. */
async function close(b: Partial<SetupState>, tour = true) {
  const s = await save({ step: "done", ...b });
  if (s && s.tour && tour) offerTutorial();
}

/** Over the whole app while the setup is open. */
export function SetupWalk() {
  const setup = useStore((s) => s.setup);
  const step = setup?.step ?? "done";
  // a page opened with Change on the last page goes back there
  const [fix, setFix] = useState(false);
  // advanced: the settings are open; closing them ends it (a reload opens them again)
  useEffect(() => {
    if (step !== "advanced") return;
    const open = () => useUI.getState().modals.some((m) => m.kind === "userSettings");
    if (!open()) openModal({ kind: "userSettings", tab: "server" });
    return useUI.subscribe(() => {
      if (!open() && useStore.getState().setup?.step === "advanced") close({ hidden: true });
    });
  }, [step]);
  if (!setup || step === "done" || step === "advanced") return null;
  const go = (s: string) => save(s === "ready" ? { step: s, left_at: "" } : { step: s });
  const next = (s: string) => {
    if (fix) setFix(false);
    return go(fix ? "ready" : s);
  };
  const nav = { setup, fix, next, back: (s: string) => next(s) };
  return (
    <div className="login-bg sw" role="dialog" aria-modal="true" aria-label="Set up your instance">
      <div className="titlebar-drag" />
      {step === "choice" && <Choice />}
      {step === "1" && <Who {...nav} />}
      {step === "2" && <What {...nav} />}
      {step === "3" && <GetIn {...nav} />}
      {step === "4" && <Away {...nav} />}
      {step === "router" && <AwaySteps {...nav} />}
      {step === "5" && <Backup {...nav} />}
      {step === "6" && <Bot {...nav} />}
      {step === "ready" && <Ready setup={setup} change={(s) => (setFix(true), go(s))} />}
    </div>
  );
}

interface Nav {
  setup: SetupState;
  fix: boolean;
  next: (s: string) => Promise<any>;
  back: (s: string) => void;
  /** opened from the last page: nothing to finish later */
  last?: boolean;
}

/** One page: where you are, what it asks, and Back and Next. */
function Step({ n, title, about, nav, back, onNext, label, off, hint, children }: { n: number; title: string; about: string; nav: Nav; back: string; /** saves; false = stay here */ onNext: () => Promise<any>; label?: string; off?: boolean; hint?: string; children: React.ReactNode }) {
  const [busy, setBusy] = useState(false);
  const top = useRef<HTMLHeadingElement>(null);
  useEffect(() => top.current?.focus(), []);
  const go = async () => {
    setBusy(true);
    try {
      await onNext();
    } catch (e) {
      oops(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="login-card wide-card sw-card" data-step={n}>
      <div className="sw-top">
        <span>Step {n} of 6</span>
        {!nav.fix && !nav.last && (
          <button className="btn link" onClick={() => close({ left_at: String(n), hidden: false })}>
            Finish later
          </button>
        )}
      </div>
      <div className="sw-bar" aria-hidden="true">
        {[1, 2, 3, 4, 5, 6].map((k) => (
          <i key={k} className={k <= n ? "on" : ""} />
        ))}
      </div>
      <h1 ref={top} tabIndex={-1}>
        {title}
      </h1>
      <p className="muted sw-about">{about}</p>
      {children}
      {hint && <p className="muted small sw-left">{hint}</p>}
      <div className="sw-foot">
        <button className="btn" onClick={() => nav.back(back)}>
          Back
        </button>
        <button className="btn primary" disabled={busy || off} onClick={go}>
          {nav.fix ? "Save" : (label ?? "Next")}
        </button>
      </div>
    </div>
  );
}

function Opt({ on, name, about, pick }: { on: boolean; name: string; about: string; pick: () => void }) {
  return (
    <button type="button" className={"first-opt" + (on ? " on" : "")} role="radio" aria-checked={on} onClick={pick}>
      <b>{name}</b>
      <span className="muted small">{about}</span>
    </button>
  );
}

function Row({ name, about, sub, off, children }: { name: string; about?: React.ReactNode; sub?: boolean; off?: boolean; children?: React.ReactNode }) {
  return (
    <div className={"rs-row" + (sub ? " ft-sub" : "") + (off ? " ft-off" : "")}>
      <div className="rs-row-text">
        <b>{name}</b>
        {about && <small>{about}</small>}
      </div>
      {children}
    </div>
  );
}

// ---------------------------------------------------------------- before the pages

function Choice() {
  const [walk, setWalk] = useState(true);
  return (
    <div className="login-card">
      <h1>Set up your instance</h1>
      <p className="muted">Your account is ready, so the timer is gone. Take as long as you like.</p>
      <div role="radiogroup" aria-label="How to set it up">
        <Opt on={walk} name="Walk me through it" about="Six short pages, about 5 minutes" pick={() => setWalk(true)} />
        <Opt on={!walk} name="Advanced setup" about="Skip the walkthrough and go straight to all the settings" pick={() => setWalk(false)} />
      </div>
      <button className="btn primary wide" onClick={() => save({ step: walk ? "1" : "advanced" })}>
        Next
      </button>
      <p className="muted small sw-mid">You can change everything later, whichever you pick.</p>
    </div>
  );
}

// ---------------------------------------------------------------- 1: who is it for

const WHO = {
  family: { name: "Family", icon: "🏡", about: "Everything on. Only admins make servers", people: "Family", create: "admin", search: "everyone", games: true },
  friends: { name: "Friends", icon: "🎮", about: "Everything on. Anyone can make a server", people: "Friends", create: "all", search: "connections", games: true },
  work: { name: "Work, a club or a school", icon: "💼", about: "Games off. Only admins make servers", people: "Contacts", create: "admin", search: "everyone", games: false },
  other: { name: "Something else", icon: "✨", about: "Llamble's usual settings", people: "Friends", create: "admin", search: "connections", games: true },
} as const;
type Who = keyof typeof WHO;

function useSettings() {
  const [s, setS] = useState<any>(null);
  useEffect(() => {
    api("/api/admin/settings")
      .then((r) => setS(r.settings))
      .catch(oops);
  }, []);
  return [s, (k: string, v: any) => setS((x: any) => ({ ...x, [k]: v }))] as const;
}
const putSettings = (body: any) => api("/api/admin/settings", { method: "PUT", body });

function Who(nav: Nav) {
  const [who, setWho] = useState(nav.setup.who);
  const [s, set] = useSettings();
  if (!s) return null;
  const pick = (w: Who) => (setWho(w), set("people_name", WHO[w].people));
  const next = async () => {
    const w = who ? WHO[who] : null;
    // only a new answer fills in the other pages: what they changed there stays
    const fresh = w && who !== nav.setup.who;
    await putSettings({ people_name: s.people_name, ...(fresh ? { guild_create: w.create, invite_search: w.search } : {}) });
    if (fresh) {
      if (nav.setup.linked) await api("/api/admin/features", { method: "PUT", body: { games: w.games } });
      await saveSetup({ who, games: w.games });
    }
    await nav.next("2");
  };
  return (
    <Step n={1} title="Who is it for?" about="This fills in the next pages for you. You can change any of it there." nav={nav} back="choice" onNext={next}>
      <div className="rs-tiles" role="radiogroup" aria-label="Who is it for?">
        {(Object.keys(WHO) as Who[]).map((w) => (
          <button key={w} type="button" className={"rs-tile" + (who === w ? " on" : "")} role="radio" aria-checked={who === w} data-who={w} onClick={() => pick(w)}>
            <b>
              {WHO[w].icon} {WHO[w].name}
            </b>
            <span>{WHO[w].about}</span>
          </button>
        ))}
      </div>
      <label>
        What to call the list of people you know here
        <select className="sw-people" value={s.people_name} onChange={(e) => set("people_name", e.target.value)}>
          {[...new Set(["Friends", "Family", "Contacts", "Classmates", "Team", s.people_name])].map((x) => (
            <option key={x}>{x}</option>
          ))}
        </select>
      </label>
    </Step>
  );
}

// ---------------------------------------------------------------- 2: what's on

function What(nav: Nav) {
  const [p, setP] = useState<FeaturePage | null>(null);
  const [on, setOn] = useState<FeaturePage["on"] | null>(null);
  const took = (r: FeaturePage) => (setP(r), setOn(r.on));
  useEffect(() => {
    api("/api/admin/features").then(took).catch(oops);
  }, []);
  // linked in the browser window that opened: the switches wake up by themselves
  const waiting = !!p && !p.games_linked;
  useEffect(() => {
    if (!waiting) return;
    const t = setInterval(
      () =>
        api("/api/admin/features")
          .then((r: FeaturePage) => {
            if (!r.games_linked) return;
            // (what they've switched on this page stays)
            setP(r);
            setOn((x) => ({ ...(x ?? r.on), games: r.on.games, apps: r.on.apps }));
            loadSetup().catch(() => {});
          })
          .catch(() => {}),
      3000,
    );
    return () => clearInterval(t);
  }, [waiting]);
  if (!p || !on) return null;
  const linked = p.games_linked;
  const next = async () => {
    const changed = (Object.keys(on) as Key[]).filter((k) => on[k] !== p.on[k]);
    const put = async () => {
      if (changed.length) await api("/api/admin/features", { method: "PUT", body: Object.fromEntries(changed.map((k) => [k, on[k]])) });
      if (linked) await saveSetup({ games: on.games, apps: on.apps });
      await nav.next("3");
    };
    // someone is in it right now (the walkthrough can be run again later): say what happens
    const going = changed.filter((k) => !on[k] && (p.in_use[k] || (k === "walkie" && p.recordings?.walkie) || (k === "calls" && p.recordings?.voicemail)));
    if (going.length) askOff(going, p.in_use, put, p.recordings);
    else await put();
  };
  const talking = on.dms || on.parties;
  const sw = (k: Key, name: string, about?: string, can = true, sub = false) => (
    <div data-feature={k}>
      <Row name={name} about={about} off={!can} sub={sub}>
        <Toggle on={on[k] && can} disabled={!can} onChange={(v) => setOn({ ...on, [k]: v })} />
      </Row>
    </div>
  );
  return (
    <Step n={2} title="What should people be able to do?" about="Anything you turn off disappears for everyone. Text chat is always there." nav={nav} back="1" onNext={next}>
      <div className="rs-cols sw-feats">
        <div>
          <section className="rs-group">
            <h3>💬 Talking to people</h3>
            {sw("dms", "DMs", "Private chats between two people")}
            {!on.dms && sw("dms_parents", "Kids and their parents can still message", "Messages only, not calls", true, true)}
            {sw("parties", "Parties", "Small groups outside any server")}
            {sw("calls", "Calls", "Voicemail comes with it", talking)}
            {sw("walkie", "Walkie", "Hold a button to talk. It rings on their side, or plays out loud if they choose that", talking)}
          </section>
          <section className="rs-group">
            <h3>📷 Video</h3>
            {sw("cameras", "Cameras")}
            {sw("screens", "Screen sharing")}
          </section>
        </div>
        <div>
          <section className="rs-group">
            <h3>🎮 Games and apps</h3>
            {!linked && <LinkRow setup />}
            {sw("games", "Games", "Lobbies and matches", linked)}
            {sw("apps", "Apps", "Tools people use together", linked)}
          </section>
          <section className="rs-group">
            <h3>🏠 In servers</h3>
            {sw("voice_rooms", "Voice rooms")}
            {sw("shows", "Shows", "A stage with an audience")}
            {sw("watch", "Watch Parties", "Videos together")}
          </section>
        </div>
      </div>
    </Step>
  );
}

// ---------------------------------------------------------------- 3: who can get in

function GetIn(nav: Nav) {
  const [s, set] = useSettings();
  if (!s) return null;
  const next = async () => {
    await putSettings({ member_invites: s.member_invites, guild_create: s.guild_create, invite_search: s.invite_search });
    await nav.next("4");
  };
  return (
    <Step n={3} title="Who can get in?" about="Nobody gets in without an invite. These say who can send one." nav={nav} back="2" onNext={next}>
      <section className="rs-group">
        <Row name="Members can invite people" about="A one-time link that runs out after 7 days. Kids can't make one">
          <Toggle on={s.member_invites !== false} onChange={(v) => set("member_invites", v)} />
        </Row>
        <Row name="Who can make new servers" about="Servers are the groups down the left side">
          <select aria-label="Who can make new servers" value={s.guild_create} onChange={(e) => set("guild_create", e.target.value)}>
            <option value="admin">Admins only</option>
            <option value="all">Anyone with an account</option>
          </select>
        </Row>
        <Row name="When inviting someone to a server, search finds" about="Kids never show up in search">
          <select aria-label="Search finds" value={s.invite_search} onChange={(e) => set("invite_search", e.target.value)}>
            <option value="everyone">Everyone on this instance</option>
            <option value="connections">Friends and people they share a server with</option>
          </select>
        </Row>
      </section>
    </Step>
  );
}

// ---------------------------------------------------------------- 4: away from home

function Away(nav: Nav) {
  const [r, setR] = useState<any>(null);
  const [away, setAway] = useState(nav.setup.away);
  useEffect(() => {
    api("/api/admin/remote")
      .then((d) => {
        setR(d);
        // (what's set up now, when nothing was answered here yet)
        setAway((x) => (d.enabled ? d.mode : x || "home"));
      })
      .catch(oops);
  }, []);
  if (!r) return null;
  const next = async () => {
    const go = async () => {
      await saveSetup({ away });
      // from the last page, the steps come first, then back there
      if (away === "home") await nav.next("5");
      else await saveSetup({ step: "router" });
    };
    if (away !== "home" || !r.enabled) return go();
    openModal({
      kind: "confirm",
      title: "Turn off remote access?",
      body: `People away from home can't connect through ${r.domain} any more, you included.`,
      danger: true,
      confirmLabel: "Turn it off",
      onConfirm: async () => {
        await api("/api/admin/remote", { method: "PUT", body: { enabled: false, mode: r.mode, domain: r.domain, ddns_provider: r.ddns_provider, email: r.email || "", relay_addr: r.relay_addr || "" } });
        await go();
      },
    });
  };
  return (
    <Step n={4} title="Will people use it away from home?" about="At home it works already. Reaching it from outside takes a little more setup." nav={nav} back="3" onNext={next}>
      <div role="radiogroup" aria-label="Will people use it away from home?">
        <Opt on={away === "home"} name="Home only" about="Only devices on your home network can connect. Talking and cameras need the Llamble app, not a web browser" pick={() => setAway("home")} />
        <Opt on={away === "direct"} name="From anywhere, through your router" about="Free and fastest. People who look up your address can see your home IP" pick={() => setAway("direct")} />
        <Opt on={away === "relay"} name="From anywhere, through a rented server" about="Hides your home IP and needs no router setup. About $4 to $6 a month" pick={() => setAway("relay")} />
      </div>
      {away !== "home" && <div className="backup-warn">The next page shows the steps{away === "direct" ? " for your router" : ""}. You can leave them for later, and your Home page will remind you.</div>}
    </Step>
  );
}

function AwaySteps(nav: Nav) {
  const mode = nav.setup.away === "relay" ? "relay" : "direct";
  const [up, setUp] = useState(false);
  useEffect(() => {
    const look = () =>
      api("/api/admin/remote")
        .then((d) => setUp(d.enabled && d.mode === mode && d.status?.tls_state === "ready"))
        .catch(() => {});
    look();
    const t = setInterval(look, 4000);
    return () => clearInterval(t);
  }, [mode]);
  return (
    // (Back goes to the choice, also when it was opened from the last page)
    <Step n={4} title={mode === "direct" ? "Open the way in on your router" : "Set up your rented server"} about="Do these now, or leave them for later. The same steps are in Settings, Remote Access." nav={{ ...nav, fix: false, last: nav.fix, back: () => save({ step: "4" }) }} back="4" label={up ? "Next" : "Do this later"} onNext={() => nav.next("5")}>
      <RemoteAccess only={mode} />
    </Step>
  );
}

// ---------------------------------------------------------------- 5: backups

function Backup(nav: Nav) {
  const [p, setP] = useState<any>(null);
  const [on, setOn] = useState(true);
  const [every, setEvery] = useState("day");
  const [at, setAt] = useState(240);
  const [pw, setPw] = useState("");
  const [kept, setKept] = useState(false);
  const load = () => api("/api/admin/backups").then((r) => (setP(r), r));
  useEffect(() => {
    load()
      .then(async (r) => {
        // on from the start here, until they've had their say about it
        setOn(r.tools && (r.on || !r.password_saved));
        setEvery(r.every === "day" ? "day" : String(r.weekday));
        setAt(r.at);
        if (!r.password_saved && r.tools) setPw((await api("/api/admin/backups/password", { body: { password: "" } })).password);
      })
      .catch(oops);
  }, []);
  if (!p) return null;
  const next = async () => {
    if (on) {
      if (!p.password_saved) await api("/api/admin/backups/password", { body: { saved: true } });
      await api("/api/admin/backups", { method: "PUT", body: { on: true, tz: TZ || p.tz || "UTC", at, ...(every === "day" ? { every: "day" } : { every: "week", weekday: Number(every) }) } });
    } else if (p.on) await api("/api/admin/backups", { method: "PUT", body: { on: false } });
    await nav.next("6");
  };
  const needs = on && !p.password_saved && !kept;
  const times = [...new Set([...Array(24).keys()].map((h) => h * 60).concat(at))].sort((a, b) => a - b);
  const keep = p.weekly ? `${p.weekly} week${p.weekly === 1 ? "" : "s"}` : `${p.daily} day${p.daily === 1 ? "" : "s"}`;
  return (
    <Step n={5} title="Keep a backup?" about="If this machine breaks, a backup brings everything back: accounts, messages, files and settings." nav={nav} back="4" onNext={next} off={needs} hint={needs ? "Save the password and tick the box to go on, or turn backups off for now." : undefined}>
      <section className="rs-group">
        <Row name="Back up by itself" about={p.tools ? "Nobody is disconnected while it runs" : "The backup tools are missing from this install"} off={!p.tools}>
          <Toggle on={on} disabled={!p.tools} onChange={setOn} />
        </Row>
        {on && (
          <>
            <Row name="When">
              <span className="sw-picks">
                <select aria-label="How often" value={every} onChange={(e) => setEvery(e.target.value)}>
                  <option value="day">Every day</option>
                  {DAYS.map((d, i) => (
                    <option key={d} value={i}>
                      Every {d}
                    </option>
                  ))}
                </select>
                <select aria-label="Time" value={at} onChange={(e) => setAt(Number(e.target.value))}>
                  {times.map((m) => (
                    <option key={m} value={m}>
                      {clock(m)}
                    </option>
                  ))}
                </select>
              </span>
            </Row>
            <Row name="Where" about={(p.places as Place[]).filter((x) => x.on).map((x) => x.name).join(", ")}>
              <button className="btn small" onClick={() => openModal({ kind: "backup", v: { view: "place", done: load } })}>
                Add another place
              </button>
            </Row>
          </>
        )}
      </section>
      {on && pw && (
        <>
          <div className="profile-section">Your backup password</div>
          <div className="backup-code words" onClick={() => copy(pw)}>
            {pw}
          </div>
          <div className="sw-two left">
            <button className="btn small" onClick={() => copy(pw)}>
              Copy
            </button>
            <button className="btn small" onClick={() => saveText("Llamble backup password.txt", `Backup password for your Llamble instance\r\n\r\n${pw}\r\n\r\nYou need it to restore a backup. Keep it somewhere that isn't the machine Llamble runs on.\r\n`)}>
              Save as a file
            </button>
          </div>
          <div className="backup-warn">
            <b>You need it to restore.</b> Without it nobody can open these backups, us included. Keep it somewhere that isn't this machine.
            <label className="check-row">
              <input type="checkbox" checked={kept} onChange={(e) => setKept(e.target.checked)} /> I saved it
            </label>
          </div>
        </>
      )}
      {on && <p className="muted small sw-left">A post someone deletes stays inside older backups for up to {keep}.</p>}
    </Step>
  );
}

// ---------------------------------------------------------------- 6: the AI bot

function Bot(nav: Nav) {
  const [ai, setAi] = useState<any>(null);
  const [pick, setPick] = useState<string>("");
  const [more, setMore] = useState(false);
  const load = () =>
    api("/api/admin/ai")
      .then((a) => {
        setAi(a);
        setPick(a.status.repo || "");
      })
      .catch(oops);
  useEffect(() => {
    load();
  }, []);
  if (!ai) return null;
  const cat = ai.catalog as { repo: string; quant: string; name: string; size_gb: number; note: string }[];
  const now: string = ai.status.repo || "";
  // the four that suit most machines, and the one that's on
  const shown = [...cat].sort((a, b) => a.size_gb - b.size_gb).filter((m, i) => i < 4 || m.repo === now);
  const other = now && !cat.some((m) => m.repo === now);
  const ram = ai.system.ram_gb ?? 0;
  const next = async () => {
    // (in the long list, a model starts when it's picked)
    if (!more && pick !== now) {
      const m = cat.find((x) => x.repo === pick);
      if (m) await api("/api/admin/ai", { body: { repo: m.repo, quant: m.quant, ctx: ai.status.ctx || 8192 } });
      else await api("/api/admin/ai", { method: "DELETE" });
    }
    await nav.next("ready");
  };
  const card = (id: string, name: string, size: string, about: string, o: { note?: string; click?: () => void } = {}) => (
    <button key={id || name} type="button" className={"model-card" + (pick === id && !o.click ? " on" : "")} aria-pressed={pick === id && !o.click} onClick={o.click ?? (() => setPick(id))}>
      <div className="row center-v">
        <b className="grow">{name}</b>
        <span className="muted small">{size}</span>
      </div>
      <div className="muted small">{about}</div>
      {o.note && <div className="form-error small">{o.note}</div>}
    </button>
  );
  return (
    <Step n={6} title="Want an AI bot?" about="It answers questions in chat, and runs on this machine. Nothing people type is sent to an AI company." nav={nav} back="5" onNext={next} label="Finish">
      {ai.status.state === "external" ? (
        <div className="backend ok">Already set up: this instance uses the AI server at {ai.external_url}.</div>
      ) : more ? (
        <>
          <button className="btn small" onClick={() => (setMore(false), load())}>
            Back to the short list
          </button>
          <ModelPicker compact />
        </>
      ) : (
        <>
          <p className="muted small sw-left">
            This machine: {ai.system.cpus} CPU threads{ram ? ` · ${ram} GB RAM` : ""}
            {ai.system.disk_free_gb != null ? ` · ${ai.system.disk_free_gb} GB free disk` : ""}
          </p>
          <div className="model-grid sw-models">
            {card("", "No AI bot", "", "You can add one any time")}
            {other && card(now, now.split("/")[1] ?? now, "", "On now")}
            {shown.map((m) => {
              const need = m.size_gb * 1.3 + 1;
              return card(m.repo, m.name, `${m.size_gb.toFixed(1)} GB`, m.note, { note: ram > 0 && need > ram ? `Needs ~${Math.ceil(need)} GB RAM` : undefined });
            })}
            {card("more", "More models", "", "Bigger ones, or any from Hugging Face", { click: () => setMore(true) })}
          </div>
          <p className="muted small sw-left">If you pick one, it downloads while you carry on.</p>
        </>
      )}
    </Step>
  );
}

// ---------------------------------------------------------------- the end

const FEATURE_WORDS: [Key, string][] = [["dms", "DMs"], ["parties", "parties"], ["calls", "calls"], ["walkie", "Walkie"], ["cameras", "cameras"], ["screens", "screen sharing"], ["games", "games"], ["apps", "apps"], ["voice_rooms", "voice rooms"], ["shows", "shows"], ["watch", "Watch Parties"]];
const list = (w: string[]) => (w.length < 2 ? w.join("") : `${w.slice(0, -1).join(", ")} and ${w[w.length - 1]}`);

function Ready({ setup, change }: { setup: SetupState; change: (s: string) => void }) {
  const [d, setD] = useState<any>(null);
  const [link, setLink] = useState("");
  const gid = useStore((s) => s.guildOrder.find((g) => s.guilds[g]?.owner_id === s.me?.id));
  const load = async () => {
    const get = (p: string) => api(p).catch(() => null);
    const [s, f, r, b, a] = await Promise.all([get("/api/admin/settings"), get("/api/admin/features"), get("/api/admin/remote"), get("/api/admin/backups"), get("/api/admin/ai")]);
    setD({ s: s?.settings, f, r, b, a });
  };
  useEffect(() => {
    load();
    const t = setInterval(load, 4000);
    return () => clearInterval(t);
  }, []);
  if (!d) return null;
  const { s, f, r, b, a } = d;
  // until the account is linked, games and apps are off for that reason only
  const wanted: string[] = !f || f.games_linked ? [] : [setup.games && "games", f.on.apps && "apps"].filter(Boolean);
  const off = f ? FEATURE_WORDS.filter(([k]) => !f.on[k] && !wanted.includes(k)).map(([, w]) => w) : [];
  const later = wanted.length ? `${wanted.join(" and ")} until you link your account` : "";
  const features = off.length || later ? `Everything on, except ${[off.length ? list(off) : "", later].filter(Boolean).join(", and ")}` : "Everything on";
  const up = r?.enabled && r.status?.tls_state === "ready";
  const away = r?.enabled || setup.away === "direct" || setup.away === "relay";
  const relay = (r?.enabled ? r.mode : setup.away) === "relay";
  const model = a?.catalog.find((m: any) => m.repo === a.status.repo)?.name ?? a?.status.repo?.split("/")[1];
  const loading = a && ["resolving", "downloading", "starting"].includes(a.status.state);
  const pct = a?.status.total_bytes ? ` · ${formatBytes(a.status.downloaded_bytes)} of ${formatBytes(a.status.total_bytes)}` : "";
  const row = (step: string, name: string, about: React.ReactNode) => (
    <Row name={name} about={about}>
      <button className="btn small" onClick={() => change(step)}>
        Change
      </button>
    </Row>
  );
  const invite = async () => {
    try {
      const url = link || inviteLink((await api(`/api/guilds/${gid}/invites`, { body: { expires_in: 7 * 86400, max_uses: 0, add_friend: true } })).code);
      setLink(url);
      copy(url, "Invite link copied");
    } catch (e) {
      oops(e);
    }
  };
  return (
    <div className="login-card wide-card sw-card" data-step="ready">
      <h1 className="sw-mid">Your instance is ready</h1>
      <p className="muted sw-mid">Everything here is also in Settings.</p>
      <section className="rs-group">
        {row("1", "For", setup.who ? WHO[setup.who].name : "Not picked")}
        {row("2", "Features", features)}
        {s && row("3", "Who can get in", `${s.member_invites !== false ? "Members can invite" : "Only admins can invite"}. ${s.guild_create === "all" ? "Anyone can make servers" : "Only admins make servers"}`)}
        {away && !up ? (
          <Row name="Away from home" about={<span className="sw-wait">{relay ? "Waiting for your rented server" : "Waiting for your router"}</span>}>
            <button className="btn small primary" onClick={() => change("router")}>
              See the steps
            </button>
          </Row>
        ) : (
          row("4", "Away from home", up ? `Anyone with an account can connect at ${r.domain}` : "Home only")
        )}
        {b && row("5", "Backups", b.on ? `${b.every === "day" ? "Every day" : `Every ${DAYS[b.weekday]}`} at ${clock(b.at)}, ${b.places.filter((x: any) => x.on).every((x: any) => x.kind === "local") ? "on this machine" : `in ${list(b.places.filter((x: any) => x.on).map((x: any) => x.name))}`}` : "Off")}
        {a && row("6", "AI bot", a.status.state === "external" ? "On, on your own AI server" : model ? `${model}${loading ? ` · getting ready${pct}` : a.status.state === "error" ? " · it couldn't start" : ""}` : "None")}
      </section>
      <div className="profile-section">Bring people in</div>
      <div className="sw-two left">
        {gid && (
          <button className="btn" onClick={invite}>
            Copy an invite link
          </button>
        )}
        {setup.who === "family" && (
          <button className="btn" onClick={() => close({ hidden: false }, false).then(() => openModal({ kind: "userSettings", tab: "family" }))}>
            Add a kid account
          </button>
        )}
      </div>
      {link && <div className="sw-link">{link}</div>}
      {link && !up && <p className="muted small sw-left">It works on your home network for now.</p>}
      <button className="btn primary wide" onClick={() => close({ hidden: false })}>
        Open Llamble
      </button>
    </div>
  );
}

// ---------------------------------------------------------------- left for later, on Home

export function SetupTodo() {
  const setup = useStore((s) => s.setup);
  const touring = useTour((t) => t.active);
  const busy = !!setup?.todo.length && setup.step === "done" && !touring;
  // the router was set up, or a place was added, in the settings meanwhile
  useEffect(() => {
    if (!busy) return;
    const t = setInterval(() => loadSetup().catch(() => {}), 15_000);
    return () => clearInterval(t);
  }, [busy]);
  const settings = useUI((u) => u.modals.length);
  useEffect(() => {
    if (busy && !settings) loadSetup().catch(() => {});
  }, [settings]);
  if (!busy) return null;
  const has = (k: SetupState["todo"][number]) => setup.todo.includes(k);
  const want = [setup.games && "games", setup.apps && "apps"].filter(Boolean).join(" and ");
  const open = (tab: string) => openModal({ kind: "userSettings", tab });
  return (
    <section className="sw-todo">
      <div className="sw-todo-head">
        <b>Finish setting up your instance</b>
        <span className="muted small">Only you see this</span>
      </div>
      {has("walk") && (
        <Row name="Carry on with the walkthrough" about={`You stopped at page ${setup.left_at} of 6`}>
          <button className="btn small primary" onClick={() => save({ step: setup.left_at, left_at: "" })}>
            Carry on
          </button>
        </Row>
      )}
      {has("away") && (
        <Row name={setup.away === "relay" ? "Set up your rented server" : "Forward the ports on your router"} about="Until then, people can only connect at home">
          <button className="btn small primary" onClick={() => open("remote")}>
            See the steps
          </button>
        </Row>
      )}
      {has("backups") && (
        <Row name="Save backups somewhere else too" about="Your only backups are on this machine">
          <button className="btn small" onClick={() => openModal({ kind: "backup", v: { view: "place", done: () => loadSetup().catch(() => {}) } })}>
            Add a place
          </button>
        </Row>
      )}
      {has("link") && (
        <Row name={`Link your Llamble account to turn on ${want}`}>
          <button className="btn small" onClick={() => linkAccount(true)}>
            Link account
          </button>
        </Row>
      )}
      <button className="btn link small" onClick={() => save({ hidden: true })}>
        Hide this
      </button>
    </section>
  );
}

// ---------------------------------------------------------------- in the settings

/** Start the walkthrough from the settings, on what they have now. */
const walk = async () => {
  await save({ step: "1", hidden: false });
  while (useUI.getState().modals.length) closeModal();
};

export function AdvancedStrip() {
  const on = useStore((s) => s.setup?.step === "advanced");
  if (!on) return null;
  return (
    <div className="sw-strip">
      <div className="grow">
        <b>Advanced setup</b>
        <div className="muted small">Everything starts on Llamble's usual settings. Change what you want, in any order.</div>
      </div>
      <button className="btn" onClick={walk}>
        Walk me through it
      </button>
      {/* (closing the settings any other way ends it too) */}
      <button className="btn primary" onClick={closeModal}>
        Open Llamble
      </button>
    </div>
  );
}

/** Settings & Updates: the Llamble account, and the walkthrough again. */
export function SetupRows() {
  const [s, setS] = useState<SetupState | null>(null);
  const linked = s?.linked;
  useEffect(() => {
    const load = () => api("/api/admin/setup").then(setS).catch(() => {});
    load();
    if (linked) return;
    const t = setInterval(load, 4000);
    return () => clearInterval(t);
  }, [linked]);
  if (!s) return null;
  return (
    <>
      <div className="perm-row">
        <div>
          <div className="bold">Llamble account</div>
          <div className="muted small">{s.linked ? "Linked. Games on this Llamble has the details" : "Not linked. Games and apps need it"}</div>
        </div>
        {!s.linked && (
          <button className="btn small" onClick={() => linkAccount(s.step === "advanced")}>
            Link account
          </button>
        )}
      </div>
      <div className="perm-row">
        <div>
          <div className="bold">Setup walkthrough</div>
          <div className="muted small">Go through the six setup pages again. They show what you have now</div>
        </div>
        <button className="btn small" onClick={walk}>
          Start
        </button>
      </div>
    </>
  );
}
