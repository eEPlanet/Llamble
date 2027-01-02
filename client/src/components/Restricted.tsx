import { useEffect, useMemo, useState } from "react";
import { api, formatBytes } from "../api";
import { offLine, type Limits, type LimitSwitch } from "../limits";
import { wholeOff } from "../features";
import { useStore } from "../store";
import type { User } from "../types";
import { closeModal, copy, openModal, toast } from "../ui";
import { Avatar, GuildIcon, Icon, Toggle } from "./common";

interface SetRow { id: string; name: string; limits: Limits; saved: boolean }
interface Space { id: string; name: string; kind: string; private: boolean }
interface ServerRow { id: string; name: string; icon_file_id?: string | null; spaces: Space[] }
export interface RestrictOptions {
  sets: SetRow[];
  servers: ServerRow[];
  parties: { id: string; name: string | null }[];
  people: { id: string; username: string; display_name: string; avatar_file_id: string | null }[];
  group_max: number;
}
/** What Accounts shows of a restricted person. */
export interface RestrictedInfo {
  limits: Limits;
  until: number | null;
  paused: boolean;
  ended: boolean;
  group: string | null;
  group_others: number;
  servers: { id: string; name: string }[];
  parties: { id: string; name: string | null }[];
  used_bytes: number;
}

const ABOUT: Record<string, string> = {
  both: "Write, talk and use a camera",
  chat: "Write messages. No voice rooms",
  voice: "Talk in voice rooms. No text chat",
  look: "Read and listen, nothing else",
};
export const START = [
  { kind: "text", label: "💬 Chat", name: "general" },
  { kind: "voice", label: "🔊 Voice & Video", name: "General" },
  { kind: "watch", label: "🍿 Watch Party", name: "Watch Party" },
  { kind: "stage", label: "🎙️ Show", name: "Show" },
  { kind: "forum", label: "🗂️ Forum", name: "Forum" },
];

export const setName = (l: Limits, sets: SetRow[] | undefined) => sets?.find((s) => s.id === l.set)?.name ?? "Custom";
export const shortDate = (t: number) => new Date(t).toLocaleDateString([], { month: "short", day: "numeric", ...(new Date(t).getFullYear() !== new Date().getFullYear() ? { year: "numeric" } : {}) });

export function useRestrictOptions(): [RestrictOptions | null, string, () => void] {
  const [o, setO] = useState<RestrictOptions | null>(null);
  const [error, setError] = useState("");
  const load = () => {
    api("/api/admin/restrict").then(setO).catch((e) => setError(e.message));
  };
  useEffect(load, []);
  return [o, error, load];
}

function Seg<T extends string | number>({ of, v, set, label }: { of: [T, string][]; v: T | null; set: (v: T) => void; label: string }) {
  return (
    <div className="rs-seg" role="group" aria-label={label}>
      {of.map(([k, name]) => (
        <button type="button" key={String(k)} className={v === k ? "on" : ""} aria-pressed={v === k} onClick={() => set(k)}>
          {name}
        </button>
      ))}
    </div>
  );
}

function Row({ name, about, children }: { name: string; about?: string; children: React.ReactNode }) {
  return (
    <div className="rs-row">
      <div className="rs-row-text">
        <b>{name}</b>
        {about && <small>{about}</small>}
      </div>
      {children}
    </div>
  );
}

function Tick({ on, set, icon, name, note }: { on: boolean; set: (v: boolean) => void; icon?: React.ReactNode; name: string; note?: string }) {
  return (
    <label className={"rs-tick" + (on ? "" : " off")}>
      {icon}
      <span className="rs-tick-name">
        {name} {note && <span className="muted small">{note}</span>}
      </span>
      <input type="checkbox" checked={on} onChange={(e) => set(e.target.checked)} />
    </label>
  );
}

const Head = ({ children }: { children: React.ReactNode }) => <div className="start-title rs-head">{children}</div>;

/** Every switch, one page. */
function AllSwitches({ l, change, servers, o, reload, done }: { l: Limits; change: (p: Partial<Limits>) => void; servers: ServerRow[]; o: RestrictOptions; reload: () => void; done: () => void }) {
  const [naming, setNaming] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [from] = useState(() => setName(l, o.sets));
  const [picking, setPicking] = useState(() => Object.values(l.servers).some((x) => x !== null));
  const sw = (k: LimitSwitch, name: string, about?: string) => (
    <Row name={name} about={about}>
      <Toggle on={l[k]} onChange={(v) => change({ [k]: v, set: "custom" })} />
    </Row>
  );
  const pick = (p: Partial<Limits>) => change({ ...p, set: "custom" });
  const mine = servers.filter((s) => s.id in l.servers);
  const off = useStore((s) => wholeOff(s).join(", "));
  const setPick = (on: boolean) => {
    setPicking(on);
    change({ servers: Object.fromEntries(Object.keys(l.servers).map((g) => [g, on ? (servers.find((s) => s.id === g)?.spaces.map((c) => c.id) ?? l.servers[g]) : null])) });
  };
  const save = async () => {
    try {
      const s = await api("/api/admin/restrict/sets", { body: { name: naming, limits: l } });
      reload();
      change({ set: s.id });
      setNaming(null);
      toast(`Saved. ${s.name} is now one of your ready-made sets.`);
    } catch (e: any) {
      setError(e.message);
    }
  };
  const names = (ids: string[], list: { id: string; name?: string | null; display_name?: string }[]) => ids.map((i) => list.find((x) => x.id === i)).filter(Boolean).map((x) => x!.display_name ?? x!.name ?? "Party").join(", ") || "Nobody picked yet";
  return (
    <>
      <h2>What this person can do</h2>
      <p className="muted small rs-sub">
        {l.set === "custom" ? "Custom." : <>Starting from <b>{from}</b>. Changing a switch makes it Custom.</>}
      </p>
      {off && <p className="muted small">Turned off for everyone on this instance, whatever you pick here: {off}.</p>}
      <div className="rs-cols">
        <div>
          <section className="rs-group">
            <h3>💬 Text chat</h3>
            <Row name="Text chat" about="Also covers the chat inside voice rooms">
              <Seg label="Text chat" of={[["off", "Off"], ["read", "Read"], ["write", "Write"]]} v={l.text} set={(text) => pick({ text })} />
            </Row>
            {sw("links", "Post links", "Off: a message with a web link isn't sent")}
            {sw("react", "Reactions and GIFs", "GIFs come from this instance's own library")}
            {sw("voice_messages", "Voice messages", "Recordings sent in a chat. Uses storage")}
            <Row name="Walkie" about="Hold to talk in DMs and parties. Needs text chat at Read">
              <Seg label="Walkie" of={[["off", "Off"], ["listen", "Listen"], ["talk", "Talk"]]} v={l.walkie ?? "off"} set={(walkie) => pick({ walkie })} />
            </Row>
          </section>
          <section className="rs-group">
            <h3>🔊 Voice</h3>
            <Row name="Voice rooms">
              <Seg label="Voice rooms" of={[["off", "Off"], ["listen", "Listen"], ["talk", "Talk"]]} v={l.voice} set={(voice) => pick({ voice })} />
            </Row>
            {sw("camera", "Camera", "Needs voice rooms")}
            {sw("screen", "Share their screen", "Needs voice rooms")}
            {sw("soundboard", "Soundboard", "Play sounds into a room")}
          </section>
          <section className="rs-group">
            <h3>📁 Files and storage</h3>
            {sw("upload", "Upload files and pictures", "Off: they use none of your storage")}
            <Row name="Storage limit" about="For everything they're allowed to keep here">
              <Seg label="Storage limit" of={[[100, "100 MB"], [1024, "1 GB"], [0, "None"]]} v={l.storage_mb} set={(storage_mb) => pick({ storage_mb })} />
            </Row>
            {sw("picture", "Profile picture and voicemail greeting", "Also uses storage")}
            {sw("record", "Record calls and save clips", "On this instance")}
            {sw("open_files", "Open files other people post", "Pictures, videos and downloads")}
          </section>
        </div>
        <div>
          <section className="rs-group">
            <h3>📍 Places</h3>
            <Row name="Servers" about={mine.map((s) => s.name).join(", ") || "None"}>
              <button type="button" className="btn small" onClick={done}>
                Change
              </button>
            </Row>
            {mine.length > 0 && (
              <Row name="Spaces inside them" about="All, or only the ones you tick">
                <Seg label="Spaces inside them" of={[["all", "All"], ["pick", "Pick"]]} v={picking ? "pick" : "all"} set={(v) => setPick(v === "pick")} />
              </Row>
            )}
            {picking &&
              mine.map((s) => {
                const on = l.servers[s.id] ?? s.spaces.map((c) => c.id);
                return (
                  <div key={s.id} className="rs-spaces">
                    <div className="muted small">{s.name}</div>
                    {s.spaces.map((c) => (
                      <Tick key={c.id} name={c.name} note={c.private ? "Private" : undefined} on={on.includes(c.id)} set={(v) => change({ servers: { ...l.servers, [s.id]: v ? [...on, c.id] : on.filter((x) => x !== c.id) } })} />
                    ))}
                  </div>
                );
              })}
            {sw("create_servers", "Create servers")}
            {sw("find_servers", "Find and join other servers")}
            {sw("history", "See messages from before they joined")}
          </section>
          <section className="rs-group">
            <h3>👥 People</h3>
            <Row name="DMs" about={l.dms === "these" ? names(l.dm_people, o.people) : undefined}>
              <Seg label="DMs" of={[["none", "None"], ["these", "Only these"], ["servers", "Their servers"]]} v={l.dms} set={(dms) => pick({ dms })} />
            </Row>
            <Row name="Parties" about={l.parties === "these" ? names(l.party_ids, o.parties) : undefined}>
              <Seg label="Parties" of={[["none", "None"], ["these", "Only these"], ["any", "Any"]]} v={l.parties} set={(parties) => pick({ parties })} />
            </Row>
            <Row name="People they can see" about="Names, profiles and who is online">
              <Seg label="People they can see" of={[["places", "Their places"], ["everyone", "Everyone"]]} v={l.see_people} set={(see_people) => pick({ see_people })} />
            </Row>
            {sw("friends", "Send friend requests")}
            {sw("make_parties", "Start their own parties")}
            {sw("invite", "Invite people", "Whoever they invite gets no more than they have")}
          </section>
          <section className="rs-group">
            <h3>🎮 Games and extras</h3>
            {sw("games", "Play games", "Join lobbies in their servers")}
            {sw("host_lobbies", "Start game lobbies")}
            <Row name="Watch Parties">
              <Seg label="Watch Parties" of={[["off", "Off"], ["watch", "Watch"], ["add", "Add videos"]]} v={l.watch} set={(watch) => pick({ watch })} />
            </Row>
            {sw("apps", "Apps")}
            {sw("ai", "Ask the AI and draw pictures", "Uses your graphics card")}
          </section>
        </div>
      </div>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot rs-foot">
        {naming === null ? (
          <button type="button" className="btn link rs-left" onClick={() => setNaming("")}>
            Save as a ready-made set
          </button>
        ) : (
          <span className="row gap-s rs-left">
            <input autoFocus value={naming} maxLength={40} placeholder="Name of the set" aria-label="Name of the set" onChange={(e) => setNaming(e.target.value)} />
            <button type="button" className="btn small" disabled={!naming.trim()} onClick={save}>
              Save
            </button>
          </span>
        )}
        <button type="button" className="btn primary" onClick={done}>
          Done
        </button>
      </div>
    </>
  );
}

/** Add a person or a party to "Only these". */
function AddPlace({ o, l, change, not }: { o: RestrictOptions; l: Limits; change: (p: Partial<Limits>) => void; not?: string }) {
  const [q, setQ] = useState<string | null>(null);
  const hit = (s: string) => s.toLowerCase().includes((q ?? "").trim().toLowerCase());
  const people = o.people.filter((p) => p.id !== not && !l.dm_people.includes(p.id) && (hit(p.display_name) || hit(p.username))).slice(0, 6);
  const parties = o.parties.filter((p) => !l.party_ids.includes(p.id) && hit(p.name ?? "Party")).slice(0, 4);
  if (q === null)
    return (
      <button type="button" className="rs-add" onClick={() => setQ("")}>
        + Add a person or a party
      </button>
    );
  return (
    <div className="rs-group rs-find">
      <input autoFocus value={q} placeholder="Name of a person or a party" aria-label="Name of a person or a party" onChange={(e) => setQ(e.target.value)} />
      {people.map((p) => (
        <button type="button" key={p.id} className="rs-hit" onClick={() => (change({ dms: l.dms === "none" ? "these" : l.dms, dm_people: [...l.dm_people, p.id] }), setQ(null))}>
          <Avatar user={p as unknown as User} size={24} /> {p.display_name} <span className="muted small">@{p.username}</span>
        </button>
      ))}
      {parties.map((p) => (
        <button type="button" key={p.id} className="rs-hit" onClick={() => (change({ parties: l.parties === "none" ? "these" : l.parties, party_ids: [...l.party_ids, p.id] }), setQ(null))}>
          <Icon name="users" size={20} /> {p.name ?? "Party"} <span className="muted small">Party</span>
        </button>
      ))}
      {!people.length && !parties.length && <div className="muted small">Nobody by that name. Only parties you're in are listed.</div>}
      <button type="button" className="btn link small" onClick={() => setQ(null)}>
        Cancel
      </button>
    </div>
  );
}

const dayEnd = (d: string) => new Date(d + "T23:59:59").getTime();
const isoDay = (t: number) => {
  const d = new Date(t);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
};

function HowLong({ until, set }: { until: number | null; set: (t: number | null) => void }) {
  const [mode, setMode] = useState(until ? "date" : "always");
  const go = (m: string) => {
    setMode(m);
    if (m === "always") set(null);
    else set(m === "date" ? (until ?? dayEnd(isoDay(Date.now() + 7 * 86400_000))) : Date.now() + Number(m) * 86400_000);
  };
  return (
    <>
      <Head>How long</Head>
      <select value={mode} aria-label="How long" onChange={(e) => go(e.target.value)}>
        <option value="always">Until I change it</option>
        <option value="1">For 1 day</option>
        <option value="7">For 1 week</option>
        <option value="30">For 30 days</option>
        <option value="date">Until a date I pick</option>
      </select>
      {mode === "date" && until && <input type="date" aria-label="Last day" value={isoDay(until)} min={isoDay(Date.now())} onChange={(e) => e.target.value && set(dayEnd(e.target.value))} />}
      {until !== null && <div className="muted small rs-note">After {new Date(until).toLocaleString([], { month: "short", day: "numeric", year: "numeric", hour: "numeric", minute: "2-digit" })} they're signed out and can't get back in. Nothing they posted is deleted.</div>}
    </>
  );
}

/** Where and with whom: shared by the invite and by Change limits. */
function Places({ l, change, servers, o, before, not, group, children }: { l: Limits; change: (p: Partial<Limits>) => void; servers: ServerRow[]; o: RestrictOptions; before?: Limits; not?: string; group?: boolean; children?: React.ReactNode }) {
  const both = l.dms === "none" && l.parties === "none" ? "none" : l.dms === "these" && l.parties === "these" ? "these" : l.dms === "servers" && l.parties === "any" ? "servers" : null;
  const people = [...new Set([...(before?.dm_people ?? []), ...l.dm_people])];
  const parties = [...new Set([...(before?.party_ids ?? []), ...l.party_ids])];
  const flip = (list: string[], id: string, on: boolean) => (on ? [...list, id] : list.filter((x) => x !== id));
  return (
    <>
      <Head>Servers they can use</Head>
      {servers.map((s) => {
        const on = s.id in l.servers;
        const was = before ? s.id in before.servers : on;
        return (
          <Tick
            key={s.id}
            icon={<span className="rs-gicon"><GuildIcon name={s.name} iconId={s.icon_file_id ?? null} /></span>}
            name={s.name}
            note={on === was ? undefined : on ? "Will be added" : "Will be removed"}
            on={on}
            set={(v) => {
              const next = { ...l.servers };
              if (v) next[s.id] = before?.servers[s.id] ?? null;
              else delete next[s.id];
              change({ servers: next });
            }}
          />
        );
      })}
      {!servers.length && <div className="muted small">You aren't in a server you can invite people to yet.</div>}
      {!l.find_servers && servers.length > 0 && <div className="muted small rs-note">They can't see, search for or join the others.</div>}
      {children}
      <Head>{group ? "DMs and parties with other people" : "DMs and parties"}</Head>
      <Seg
        label="DMs and parties"
        of={[["none", "None"], ["these", "Only these"], ["servers", "Anyone in their servers"]]}
        v={both}
        set={(v) => change({ dms: v, parties: v === "servers" ? "any" : v })}
      />
      {(l.dms === "these" || l.parties === "these") && (
        <div className="rs-list">
          {l.dms === "these" &&
            people.map((id) => {
              const p = o.people.find((x) => x.id === id);
              return p && <Tick key={id} icon={<Avatar user={p as unknown as User} size={28} />} name={p.display_name} note="DM" on={l.dm_people.includes(id)} set={(v) => change({ dm_people: flip(l.dm_people, id, v) })} />;
            })}
          {l.parties === "these" &&
            parties.map((id) => <Tick key={id} icon={<Icon name="users" size={22} />} name={o.parties.find((x) => x.id === id)?.name ?? "Party"} note="Party" on={l.party_ids.includes(id)} set={(v) => change({ party_ids: flip(l.party_ids, id, v) })} />)}
          <AddPlace o={o} l={l} change={change} not={not} />
        </div>
      )}
      {both === "these" && <div className="muted small rs-note">They can't start or join any other.{!before && " To let someone into just a party or a DM, tick no servers."}</div>}
    </>
  );
}

/** What they can do: the ready-made sets, and the way to every switch. */
function Sets({ l, change, o, reload, open }: { l: Limits; change: (p: Partial<Limits>) => void; o: RestrictOptions; reload: () => void; open: () => void }) {
  const use = (s: SetRow) => {
    // the set says what they can do; who and where stay as picked
    const { servers, dm_people, party_ids, only_here, dms, parties } = l;
    change({ ...s.limits, set: s.id, servers, dm_people, party_ids, only_here, ...(s.saved ? {} : { dms, parties }) });
  };
  const del = (s: SetRow) => api(`/api/admin/restrict/sets/${s.id}`, { method: "DELETE" }).then(() => (l.set === s.id && change({ set: "custom" }), reload())).catch((e) => toast(e.message, "error"));
  return (
    <>
      <Head>What they can do</Head>
      <div className="rs-tiles">
        {o.sets.map((s) => (
          <div key={s.id} className="rs-tile-wrap">
            <button type="button" className={"rs-tile" + (l.set === s.id ? " on" : "")} aria-pressed={l.set === s.id} onClick={() => use(s)}>
              <b>{s.name}</b>
              <span>{ABOUT[s.id] ?? offLine(s.limits)}</span>
            </button>
            {s.saved && (
              <button type="button" className="icon-btn tiny rs-del" title={`Delete the set ${s.name}`} aria-label={`Delete the set ${s.name}`} onClick={() => del(s)}>
                <Icon name="x" size={14} />
              </button>
            )}
          </div>
        ))}
      </div>
      <div className="rs-sum">
        <span>
          {!o.sets.some((s) => s.id === l.set) && <b>Custom. </b>}
          {offLine(l)}
        </span>
        <button type="button" className="btn link small" onClick={open}>
          All switches ›
        </button>
      </div>
    </>
  );
}

/** The two kinds of invite, at the top of Invite someone to Llamble (instance admins). */
export function InviteKind({ restricted, set }: { restricted: boolean; set: (v: boolean) => void }) {
  return (
    <div className="rs-tiles">
      <button type="button" className={"rs-tile" + (restricted ? "" : " on")} aria-pressed={!restricted} onClick={() => set(false)}>
        <b>Full member</b>
        <span>Can use everything your members can</span>
      </button>
      <button type="button" className={"rs-tile" + (restricted ? " on" : "")} aria-pressed={restricted} onClick={() => set(true)}>
        <b>Restricted member</b>
        <span>Only what you allow, only where you allow</span>
      </button>
    </div>
  );
}

export function RestrictedInvite({ kind, link }: { kind: React.ReactNode; link: (code: string) => string }) {
  const [o, loadError, reload] = useRestrictOptions();
  const watchOn = useStore((s) => s.config.watch?.on ?? false);
  const [l, setL] = useState<Limits | null>(null);
  const [all, setAll] = useState(false);
  const [people, setPeople] = useState(1);
  const [until, setUntil] = useState<number | null>(null);
  const [server, setServer] = useState<{ name: string; on: string[] } | null>(null);
  const [party, setParty] = useState<string | null>(null);
  const [made, setMade] = useState<any>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (o && !l) setL({ ...o.sets[1].limits, dms: "these", parties: "these" });
  }, [o]);
  if (loadError || !o || !l)
    return (
      <div className="modal limits">
        <h2>Invite someone to Llamble</h2>
        {kind}
        {loadError ? <div className="form-error">{loadError}</div> : <p className="muted small">Loading…</p>}
      </div>
    );
  const change = (p: Partial<Limits>) => (setL((x) => ({ ...x!, ...p })), setError(""));
  if (all)
    return (
      <div className="modal limits rs-wide" key="all">
        <AllSwitches l={l} change={change} servers={o.servers} o={o} reload={reload} done={() => setAll(false)} />
      </div>
    );
  if (made)
    return (
      <div className="modal limits">
        <h2>Your invite link is ready</h2>
        <p className="muted small">
          {made.max_uses > 1 ? `It works for ${made.max_uses} people` : "It works once"}, and runs out in 7 days. It's only for people who don't have an account here yet. Whoever joins with it gets the limits you picked.
        </p>
        <div className="copy-row">
          <input readOnly aria-label="Invite link" value={link(made.code)} onFocus={(e) => e.target.select()} />
          <button className="btn primary" onClick={() => copy(link(made.code), "Invite link copied")}>
            Copy
          </button>
        </div>
        {(made.made.server || made.made.party) && <p className="small">Made for them: {[made.made.server && `the server ${made.made.server.name}`, made.made.party && `the party ${made.made.party.name}`].filter(Boolean).join(" and ")}.</p>}
        {!useStore.getState().config.public_domain && <p className="muted small">This home address only works on your network until Remote Access is on.</p>}
        <p className="muted small">Change or pause them any time in Settings → Accounts.</p>
        <div className="modal-foot">
          <button className="btn primary" onClick={closeModal}>
            Done
          </button>
        </div>
      </div>
    );
  const group = people > 1;
  const partyName = party?.trim();
  const places = [...o.servers.filter((s) => s.id in l.servers).map((s) => s.name), ...(server?.name.trim() ? [server.name.trim()] : []), ...o.parties.filter((p) => l.parties === "these" && l.party_ids.includes(p.id)).map((p) => p.name ?? "Party"), ...(partyName ? [partyName] : [])];
  const setCount = (n: number) => {
    // a group starts out kept to where you put them
    if (n > 1 && people === 1) change({ only_here: true });
    if (n === 1) change({ only_here: false });
    setPeople(n);
  };
  const make = async () => {
    setBusy(true);
    setError("");
    try {
      const spaces = START.filter((s) => server?.on.includes(s.kind)).map(({ kind, name }) => ({ kind, name }));
      setMade(await api("/api/admin/restrict/invites", { body: { limits: { ...l, dm_people: l.dms === "these" ? l.dm_people : [], party_ids: l.parties === "these" ? l.party_ids : [] }, until, people, server: server ? { name: server.name, spaces } : undefined, party: party ?? undefined } }));
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="modal limits" key="main">
      <h2>Invite someone to Llamble</h2>
      {kind}
      <Head>How many people</Head>
      <div className="rs-sum">
        <span>{group ? `One link that works for ${people} people` : "One link that works once"}</span>
        <span className="rs-count">
          <button type="button" className="btn small" aria-label="Fewer people" disabled={people <= 1} onClick={() => setCount(people - 1)}>
            −
          </button>
          <b>{people}</b>
          <button type="button" className="btn small" aria-label="More people" disabled={people >= o.group_max} onClick={() => setCount(people + 1)}>
            +
          </button>
        </span>
      </div>
      <Sets l={l} change={change} o={o} reload={reload} open={() => setAll(true)} />
      <Places l={l} change={change} servers={o.servers} o={o} group={group}>
        <div className="rs-group">
          <Row name="Make a new server for them" about="You own it. They join it with this link">
            <Toggle on={!!server} onChange={(v) => setServer(v ? { name: "", on: ["text", "voice"] } : null)} />
          </Row>
          {server && (
            <div className="rs-more">
              <input autoFocus value={server.name} maxLength={60} placeholder="Name of the server" aria-label="Name of the server" onChange={(e) => setServer({ ...server, name: e.target.value })} />
              <div className="muted small">Start with</div>
              <div className="start-chips">
                {START.filter((s) => s.kind !== "watch" || watchOn).map((s) => {
                  const on = server.on.includes(s.kind);
                  return (
                    <button type="button" key={s.kind} className={"start-chip" + (on ? " on" : "")} aria-pressed={on} onClick={() => setServer({ ...server, on: on ? server.on.filter((x) => x !== s.kind) : [...server.on, s.kind] })}>
                      {s.label}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
        <Head>Party for this invite</Head>
        <div className="rs-group">
          <Row name="Make a party for them" about="You and everyone who uses this link">
            <Toggle on={party !== null} onChange={(v) => setParty(v ? "" : null)} />
          </Row>
          {party !== null && (
            <div className="rs-more">
              <input autoFocus value={party} maxLength={60} placeholder="Name of the party" aria-label="Name of the party" onChange={(e) => setParty(e.target.value)} />
            </div>
          )}
        </div>
        {group && (
          <>
            <Head>Talking to each other</Head>
            <div className="rs-group">
              <OnlyHere on={l.only_here} set={(only_here) => change({ only_here })} places={places} />
            </div>
          </>
        )}
      </Places>
      <HowLong until={until} set={setUntil} />
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button type="button" className="btn primary" disabled={busy || (!!server && !server.name.trim()) || (party !== null && !partyName)} onClick={make}>
          {busy ? "Making…" : "Make invite link"}
        </button>
      </div>
    </div>
  );
}

function OnlyHere({ on, set, places }: { on: boolean; set: (v: boolean) => void; places: string[] }) {
  const where = places.length ? places.slice(0, -1).join(", ") + (places.length > 1 ? " and " : "") + places[places.length - 1] : "the places you pick";
  return (
    <Row
      name="Only here"
      about={on ? `They can talk to each other in ${where}, and nowhere else. No DMs, calls, other parties or friend requests between them.` : "Off: your DM and party choices decide if they can talk to each other in private. Nothing else changes."}
    >
      <Toggle on={on} onChange={set} />
    </Row>
  );
}

/** Change limits (or start them, for a full member). */
export function RestrictModal({ user, info, done }: { user: User; info: RestrictedInfo | null; done: () => void }) {
  const [o, loadError, reload] = useRestrictOptions();
  const [l, setL] = useState<Limits | null>(info?.limits ?? null);
  const [all, setAll] = useState(false);
  const [until, setUntil] = useState<number | null>(info?.until ?? null);
  const [whole, setWhole] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!o || l) return;
    // a full member keeps the servers they're in until you untick one
    const members = useStore.getState().members;
    setL({ ...o.sets[1].limits, dms: "these", parties: "these", servers: Object.fromEntries(o.servers.filter((s) => members[s.id]?.[user.id]).map((s) => [s.id, null])) });
  }, [o]);
  // servers and parties they already have but you aren't in are listed too
  const opts = useMemo(() => o && { ...o, people: o.people, parties: [...o.parties, ...(info?.parties ?? []).filter((p) => !o.parties.some((x) => x.id === p.id))] }, [o]);
  const servers = useMemo<ServerRow[]>(() => (o ? [...o.servers, ...(info?.servers ?? []).filter((s) => !o.servers.some((x) => x.id === s.id)).map((s) => ({ ...s, spaces: [] }))] : []), [o]);
  if (!opts || !l) return <div className="modal limits">{loadError ? <div className="form-error">{loadError}</div> : <p className="muted small">Loading…</p>}</div>;
  const change = (p: Partial<Limits>) => (setL((x) => ({ ...x!, ...p })), setError(""));
  if (all)
    return (
      <div className="modal limits rs-wide" key="all">
        <AllSwitches l={l} change={change} servers={servers} o={opts} reload={reload} done={() => setAll(false)} />
      </div>
    );
  const run = async (f: () => Promise<any>, say: string) => {
    setBusy(true);
    setError("");
    try {
      await f();
      toast(say);
      closeModal();
      done();
    } catch (e: any) {
      setError(e.message);
      setBusy(false);
    }
  };
  const save = () =>
    run(async () => {
      await api(`/api/admin/users/${user.id}/restrict`, { method: "PUT", body: { limits: { ...l, dm_people: l.dms === "these" ? l.dm_people : [], party_ids: l.parties === "these" ? l.party_ids : [] }, until, paused: info?.paused ?? false } });
      if (info?.group && info.group_others > 0 && whole && l.only_here !== info.limits.only_here) await api(`/api/admin/restrict/groups/${info.group}`, { method: "PUT", body: { only_here: l.only_here } });
    }, info ? `Saved. ${user.display_name}'s limits changed right away.` : `${user.display_name} is now a restricted member.`);
  const gone = info ? servers.filter((s) => s.id in info.limits.servers && !(s.id in l.servers)).map((s) => s.name) : [];
  return (
    <div className="modal limits" key="main">
      <div className="rs-who">
        <Avatar user={user} size={36} />
        <div className="grow">
          <h2>{user.display_name}</h2>
          <span className="muted small">@{user.username}</span>
        </div>
        {info && <span className="role-chip limited">{info.paused ? "Paused" : info.ended ? "Ended" : "Restricted"}</span>}
      </div>
      <Sets l={l} change={change} o={opts} reload={reload} open={() => setAll(true)} />
      <Places l={l} change={change} servers={servers} o={opts} before={info?.limits} not={user.id}>
        {info?.group && info.group_others > 0 && (
          <>
            <Head>The {info.group_others === 1 ? "other person" : `other ${info.group_others} people`} from their invite</Head>
            <div className="rs-group">
              <OnlyHere on={l.only_here} set={(only_here) => change({ only_here })} places={[]} />
              {l.only_here !== info.limits.only_here && <Tick name="Change this for the others too" on={whole} set={setWhole} />}
            </div>
          </>
        )}
      </Places>
      <HowLong until={until} set={setUntil} />
      <p className="muted small rs-note">
        {gone.length > 0 ? `Saving takes ${user.display_name} out of ${gone.join(" and ")} right away. Their old messages stay there.` : info ? "Changes take effect as soon as you save." : `${user.display_name} leaves every server and party you don't tick. Their old messages stay.`}
      </p>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot rs-foot">
        {info && (
          <span className="rs-left row gap-s">
            <button type="button" className="btn" disabled={busy} onClick={() => openModal(freeModal(user, () => (closeModal(), done())))}>
              Make full member
            </button>
            <button type="button" className="btn" disabled={busy} onClick={() => run(() => pause(user, !info.paused), info.paused ? `${user.display_name} can sign in again.` : `${user.display_name} is paused.`)}>
              {info.paused ? "Let back in" : "Pause"}
            </button>
          </span>
        )}
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button type="button" className="btn primary" disabled={busy} onClick={save}>
          {busy ? "Saving…" : info ? "Save" : "Restrict"}
        </button>
      </div>
    </div>
  );
}

export const pause = (u: User, paused: boolean) => api(`/api/admin/users/${u.id}/pause`, { body: { paused } });

const freeModal = (u: User, done: () => void) => ({
  kind: "confirm" as const,
  title: `Make ${u.display_name} a full member?`,
  body: "All their limits come off right away. They keep the servers they're in, and can use everything your other members can.",
  confirmLabel: "Make full member",
  onConfirm: () => api(`/api/admin/users/${u.id}/restrict`, { method: "DELETE" }).then(done).catch((e: any) => toast(e.message, "error")),
});

/** The line under a restricted person's name in Accounts. */
export function restrictedLine(r: RestrictedInfo, sets: SetRow[] | undefined): string {
  const l = r.limits;
  const n = (c: number, one: string, many: string) => `${c} ${c === 1 ? one : many}`;
  const who = [l.dms === "these" && l.dm_people.length ? n(l.dm_people.length, "DM", "DMs") : "", l.parties === "these" && r.parties.length ? n(r.parties.length, "party", "parties") : ""].filter(Boolean).join(", ");
  return [setName(l, sets), r.servers.map((s) => s.name).join(", ") || "No servers", who, r.until ? `${r.ended ? "ended" : "until"} ${shortDate(r.until)}` : "", `uses ${formatBytes(r.used_bytes)}`].filter(Boolean).join(" · ");
}

export function RestrictButtons({ u, info, done }: { u: User; info: RestrictedInfo | null; done: () => void }) {
  const limits = () => openModal({ kind: "restrict", user: u, info, done });
  if (!info)
    return (
      <button className="btn small" title="Limit what they can do and where" onClick={limits}>
        Restrict
      </button>
    );
  return (
    <>
      <button className="btn small" onClick={() => pause(u, !info.paused).then(done).catch((e) => toast(e.message, "error"))}>
        {info.paused ? "Let back in" : "Pause"}
      </button>
      <button className="btn small" onClick={limits}>
        Change limits
      </button>
      <button className="btn small primary" onClick={() => openModal(freeModal(u, done))}>
        Make full member
      </button>
    </>
  );
}
