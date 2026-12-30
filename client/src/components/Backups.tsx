import { useEffect, useRef, useState } from "react";
import { api, formatBytes, session, TZ } from "../api";
import { useStore } from "../store";
import { closeModal, copy, openModal, toast } from "../ui";
import { Toggle } from "./common";
import { dutiesPath, everyWords, nameOf, pill, stateWords, useDuties, type Duty, type DutyList } from "../duties";
import { StaffRow } from "./StaffDuties";

// Settings → Backups: backing up the whole instance, restoring it, and moving it to another
// machine. The server's side is server/src/backup/.

export interface Place {
  id: string;
  kind: "local" | "smb" | "sftp" | "s3";
  name: string;
  on: boolean;
  where: string;
  ok_at: number;
  tried_at: number;
  error: string;
  away: boolean;
  stored: number;
  free?: number | null;
  edit?: { host: string; port: number; user: string; path: string; endpoint: string; region: string; has_key: boolean };
}
export interface Backup {
  id: string;
  snap?: string;
  at: number;
  version: string;
  bytes: number;
  before: boolean;
  places: string[];
}
interface Page {
  can: { run: boolean; download: boolean; change: boolean; master: boolean };
  on: boolean;
  every: "day" | "week";
  weekday: number;
  at: number;
  tz: string;
  daily: number;
  weekly: number;
  password_saved: boolean;
  places: Place[];
  backups: Backup[];
  now: { what: string; step: string; done: number; total: number } | null;
  note: string;
  version: string;
}

export type BackupView =
  | { view: "password"; first: boolean; then?: () => void }
  | { view: "place"; place?: Place; done: () => void }
  | { view: "restore"; backup?: Backup; done: () => void }
  | { view: "move" };

const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const clock = (m: number) => new Date(2000, 0, 1, Math.floor(m / 60), m % 60).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });

/** "Today, 4:00 AM" */
export function when(ms: number): string {
  const d = new Date(ms);
  const t = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const ago = Math.round((day(new Date()) - day(d)) / 86_400_000);
  if (ago === 0) return `Today, ${t}`;
  if (ago === 1) return `Yesterday, ${t}`;
  return `${d.toLocaleDateString([], { month: "short", day: "numeric", year: d.getFullYear() === new Date().getFullYear() ? undefined : "numeric" })}, ${t}`;
}

/** in the middle of a sentence */
export const low = (t: string) => t.replace(/^(Today|Yesterday)/, (x) => x.toLowerCase());

const places = (n: number) => `${n} place${n === 1 ? "" : "s"}`;

export function Bar({ done, total }: { done: number; total: number }) {
  return (
    <div className={"backup-bar" + (total ? "" : " busy")} role="progressbar" aria-valuenow={total ? Math.round((100 * done) / total) : undefined}>
      <i style={total ? { width: `${Math.min(100, (100 * done) / total)}%` } : undefined} />
    </div>
  );
}

/** Get a link for this press and hand it to the browser, which shows the download's progress. */
export async function downloadBackup(id = "") {
  try {
    const r = await api("/api/admin/backups/download", { body: { id } });
    const a = document.createElement("a");
    a.href = session.server + r.url;
    a.download = "";
    document.body.appendChild(a);
    a.click();
    a.remove();
    toast(`Downloading about ${formatBytes(r.bytes)}. The file is locked with the backup password.`);
  } catch (e: any) {
    toast(e.message, "error");
  }
}

export function Backups() {
  const [p, setP] = useState<Page | null>(null);
  const [err, setErr] = useState("");
  const [all, setAll] = useState(false);
  const [away, setAway] = useState(false);
  const restoring = useRef(false);
  const load = async () => {
    try {
      const r: Page = await api("/api/admin/backups");
      // the instance came back after a restore: everything in the app is from before it
      if (restoring.current && r.now?.what !== "restore") {
        if (r.note.startsWith("failed:")) restoring.current = false;
        else {
          sessionStorage.setItem("llamble.settings", "backups");
          location.reload();
          return;
        }
      }
      if (r.now?.what === "restore") restoring.current = true;
      setAway(false);
      setErr("");
      setP(r);
    } catch (e: any) {
      if (restoring.current) setAway(true);
      else setErr(e.message);
    }
  };
  useEffect(() => {
    load();
  }, []);
  const quick = !!p?.now || away;
  useEffect(() => {
    const t = setInterval(load, quick ? 1000 : 15_000);
    return () => clearInterval(t);
  }, [quick]);

  if (!p) return <div>{err ? <p className="form-error">{err}</p> : <p className="muted">Loading…</p>}</div>;
  const change = p.can.change;
  const put = async (body: any) => {
    try {
      setP(await api("/api/admin/backups", { method: "PUT", body }));
    } catch (e: any) {
      toast(e.message, "error");
      load();
    }
  };
  // the first backup is the moment to write the password down
  const withPassword = (then: () => void) => (p.password_saved ? then() : p.can.master ? openModal({ kind: "backup", v: { view: "password", first: true, then } }) : toast("The Master Admin has to save the backup password first.", "error"));
  const run = () =>
    withPassword(async () => {
      try {
        await api("/api/admin/backups/run", { method: "POST" });
      } catch (e: any) {
        toast(e.message, "error");
      }
      load();
    });
  const on = p.places.filter((x) => x.on);
  const good = on.filter((x) => x.ok_at && !x.error);
  const last = Math.max(0, ...on.map((x) => x.ok_at));
  const newest = p.backups[0];
  const trouble = on.filter((x) => x.error);
  const onlyHere = on.length > 0 && on.every((x) => x.kind === "local");
  const shown = all ? p.backups : p.backups.slice(0, 4);
  const weeks = p.weekly ? `${p.weekly} week${p.weekly === 1 ? "" : "s"}` : `${p.daily} day${p.daily === 1 ? "" : "s"}`;
  const times = [...new Set([...Array(24).keys()].map((h) => h * 60).concat(p.at))].sort((a, b) => a - b);

  return (
    <div className="backups">
      <h2>Backups</h2>
      <p className="muted small" style={{ marginRight: 50 }}>
        Everything on this instance: accounts, messages, files, settings, and the key your store games belong to.
      </p>

      {p.note && p.can.master && !p.now && !away && (
        <div className={"backup-stat" + (p.note.startsWith("failed:") ? " bad" : "")}>
          <div className="grow">
            <div className="bold">{p.note.startsWith("failed:") ? "The restore didn't happen" : "The backup is restored"}</div>
            <div className="muted small">
              {p.note.startsWith("failed:") ? p.note.slice(7) : `This instance is back to ${low(when(Number(p.note.split(":")[1])))}. How it was before is saved in the list below, for two weeks.`}
            </div>
          </div>
          <button className="btn small" onClick={() => put({ clear_note: true })}>
            OK
          </button>
        </div>
      )}

      {p.now || away ? (
        <div className="backup-stat">
          <div className="grow">
            <div className="bold">{away ? "Starting again…" : `${p.now!.what === "restore" ? "Restoring a backup" : "Backing up"}…`}</div>
            <div className="muted small">
              {away ? "This page comes back by itself." : p.now!.step}
              {!away && p.now!.total > 0 && ` · ${formatBytes(p.now!.done)} of ${formatBytes(p.now!.total)}`}
            </div>
            <Bar done={away ? 0 : p.now!.done} total={away ? 0 : p.now!.total} />
          </div>
        </div>
      ) : (
        <div className={"backup-stat" + (!last || (trouble.length && !good.length) ? " bad" : trouble.length ? " some" : "")}>
          <div className="grow">
            <div className="bold">{last ? `Last backup: ${low(when(last))}` : "Nothing is backed up yet"}</div>
            <div className="muted small">
              {last && newest ? `${formatBytes(newest.bytes)} in ${places(newest.places.length)} · checked and complete` : "If this machine breaks now, everything on it is gone."}
            </div>
          </div>
          {p.can.run && (
            <button className="btn primary" onClick={run} disabled={!on.length}>
              Back up now
            </button>
          )}
        </div>
      )}

      <div className="perm-row" id="backups-auto">
        <div className="grow">
          <div className="bold">Back up by itself</div>
          <div className="muted small">Nobody is disconnected while it runs</div>
        </div>
        <Toggle on={p.on} disabled={!change || (!p.on && !p.can.master)} onChange={(v) => (v ? withPassword(() => put({ on: true, tz: TZ || "UTC" })) : put({ on: false }))} />
      </div>
      {p.on && (
        <>
          <div className="perm-row">
            <div className="grow">
              <div className="bold">When</div>
              {p.tz !== TZ && <div className="muted small">{p.tz.replace(/_/g, " ")} time</div>}
            </div>
            <div className="backup-picks">
              <select aria-label="How often" value={p.every === "day" ? "day" : String(p.weekday)} disabled={!change} onChange={(e) => put(e.target.value === "day" ? { every: "day" } : { every: "week", weekday: Number(e.target.value) })}>
                <option value="day">Every day</option>
                {DAYS.map((d, i) => (
                  <option key={d} value={i}>
                    Every {d}
                  </option>
                ))}
              </select>
              <select aria-label="Time" value={p.at} disabled={!change} onChange={(e) => put({ at: Number(e.target.value), tz: TZ || p.tz })}>
                {times.map((m) => (
                  <option key={m} value={m}>
                    {clock(m)}
                  </option>
                ))}
              </select>
            </div>
          </div>
        </>
      )}
      <div className="perm-row">
        <div className="grow">
          <div className="bold">Keep</div>
          <div className="muted small">Older backups are deleted, so they never fill the disk</div>
        </div>
        <div className="backup-picks">
          <select aria-label="Daily backups to keep" value={p.daily} disabled={!change} onChange={(e) => put({ daily: Number(e.target.value) })}>
            {[...new Set([3, 7, 14, 30, p.daily])].sort((a, b) => a - b).map((n) => (
              <option key={n} value={n}>
                {n} daily
              </option>
            ))}
          </select>
          <select aria-label="Weekly backups to keep" value={p.weekly} disabled={!change} onChange={(e) => put({ weekly: Number(e.target.value) })}>
            {[...new Set([0, 4, 8, 12, 26, 52, p.weekly])].sort((a, b) => a - b).map((n) => (
              <option key={n} value={n}>
                {n ? `${n} weekly` : "No weekly"}
              </option>
            ))}
          </select>
        </div>
      </div>

      <div className="profile-section" id="backups-places">Where backups are saved</div>
      {p.places.map((x) => (
        <PlaceRow key={x.id} x={x} page={p} load={load} />
      ))}
      {onlyHere && <div className="backup-warn">Your only backups are on this machine. If it breaks or is stolen, they go with it. Add a PC, a server or cloud storage too.</div>}
      {change && (
        <button className="btn" onClick={() => openModal({ kind: "backup", v: { view: "place", done: load } })}>
          + Add a place
        </button>
      )}

      <div className="profile-section">Backups you can go back to</div>
      {!p.backups.length && <p className="muted small">None yet.</p>}
      {shown.map((b) => (
        <div key={b.id} className="member-trow">
          <i className="backup-dot" />
          <div className="grow">
            <div className="bold">{when(b.at)}</div>
            <div className="muted small" title={b.places.join(", ")}>
              {b.before ? "Made just before a restore · " : ""}
              {b.version && b.version !== "0.0.0" ? `Llamble ${b.version} · ` : ""}
              {b.places.length === 1 ? b.places[0] : places(b.places.length)}
            </div>
          </div>
          {p.can.download && (
            <button className="btn small" onClick={() => downloadBackup(b.id)}>
              Download
            </button>
          )}
          {p.can.master && (
            <button className="btn small" disabled={!!p.now} onClick={() => openModal({ kind: "backup", v: { view: "restore", backup: b, done: load } })}>
              Restore
            </button>
          )}
        </div>
      ))}
      {p.backups.length > shown.length && (
        <button className="btn link" onClick={() => setAll(true)}>
          Show all {p.backups.length}
        </button>
      )}
      <div className="backup-warn">A post someone deletes stays inside older backups until those backups are deleted, up to {weeks} with these settings.</div>

      {p.can.master && (
        <>
          <Keepers />
          <div className="profile-section">Password and files</div>
          {p.password_saved && (
            <div className="perm-row">
              <div className="grow">
                <div className="bold">Backup password</div>
                <div className="muted small">Nobody can open a backup without it, us included</div>
              </div>
              <button className="btn small" onClick={() => openModal({ kind: "backup", v: { view: "password", first: false } })}>
                Show
              </button>
            </div>
          )}
          <div className="perm-row">
            <div className="grow">
              <div className="bold">Restore from a file</div>
              <div className="muted small">A backup you downloaded, from this instance or another one</div>
            </div>
            <button className="btn small" disabled={!!p.now} onClick={() => openModal({ kind: "backup", v: { view: "restore", done: load } })}>
              Choose…
            </button>
          </div>

          <div className="profile-section">Move to another machine</div>
          <div className="perm-row">
            <div className="grow">
              <div className="bold">Move this instance</div>
              <div className="muted small">To a new computer, a NAS, or a different kind of install. Everyone keeps their account.</div>
            </div>
            <button className="btn" disabled={!!p.now} onClick={() => openModal({ kind: "backup", v: { view: "move" } })}>
              Move…
            </button>
          </div>
        </>
      )}
    </div>
  );
}

/** Who has the backup duty, and whether they did it (the duties themselves: StaffDuties.tsx). */
function Keepers() {
  const rev = useDuties((s) => s.rev);
  const [list, setList] = useState<Duty[]>([]);
  useEffect(() => {
    let on = true;
    api<DutyList>(dutiesPath())
      .then((l) => on && setList(l.duties.filter((d) => d.kind === "backups")))
      .catch(() => {});
    return () => {
      on = false;
    };
  }, [rev]);
  return (
    <>
      <div className="profile-section">Who looks after backups</div>
      {list.map((d) => (
        <StaffRow key={d.id} tone={pill(d).tone} title={nameOf(d.who)} sub={`Downloads a copy ${everyWords(d)} · ${stateWords(d)}`}>
          <button className="btn small" onClick={() => openModal({ kind: "userSettings", tab: "stafflog", log: { kind: "backups", who: d.who.id } })}>
            What they've done
          </button>
          <button className="btn small" onClick={() => openModal({ kind: "giveDuty", dutyId: d.id })}>
            Edit
          </button>
        </StaffRow>
      ))}
      {!list.length && <p className="muted small">Someone can get a reminder to download a copy, and you see if they did it. It can be you too.</p>}
      <button className="btn" onClick={() => openModal({ kind: "giveDuty", what: "backups" })}>
        + Give someone this duty
      </button>
    </>
  );
}

function PlaceRow({ x, page, load }: { x: Place; page: Page; load: () => void }) {
  const change = page.can.change;
  const bits: string[] = [];
  if (!x.on) bits.push("Turned off");
  else if (x.error) bits.push(x.error + (page.on ? " Llamble tries again every half hour." : ""));
  if (x.id !== "here") bits.push({ local: "Folder on this machine", smb: "Shared folder", sftp: "Another server", s3: "Cloud storage" }[x.kind]);
  if (!x.error && x.ok_at) bits.push(`saved ${low(when(x.ok_at))}`);
  if (x.error && x.ok_at) bits.push(`last saved ${low(when(x.ok_at))}`);
  if (x.stored) bits.push(`${formatBytes(x.stored)} used`);
  if (x.free != null) bits.push(`${formatBytes(x.free)} free`);
  const line = bits.join(" · ");
  const flip = async () => {
    try {
      await api(`/api/admin/backups/places/${x.id}`, { method: "PUT", body: { on: !x.on } });
    } catch (e: any) {
      toast(e.message, "error");
    }
    load();
  };
  return (
    <div className="member-trow">
      <i className={"backup-dot" + (!x.on ? " off" : x.error ? (x.away ? " some" : " bad") : x.ok_at ? "" : " off")} />
      <div className="grow">
        <div className="bold">{x.name}</div>
        <div className="muted small">{line.charAt(0).toUpperCase() + line.slice(1)}</div>
      </div>
      {change && x.id === "here" && (
        <button className="btn small" onClick={flip}>
          {x.on ? "Turn off" : "Turn on"}
        </button>
      )}
      {change && x.id !== "here" && (x.kind !== "local" || page.can.master) && (
        <button className="btn small" onClick={() => openModal({ kind: "backup", v: { view: "place", place: x, done: load } })}>
          Edit
        </button>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- windows

export function BackupModal({ v }: { v: BackupView }) {
  if (v.view === "password") return <PasswordModal first={v.first} then={v.then} />;
  if (v.view === "place") return <PlaceModal place={v.place} done={v.done} />;
  if (v.view === "restore") return <RestoreModal backup={v.backup} done={v.done} />;
  return <MoveModal />;
}

function PasswordModal({ first, then }: { first: boolean; then?: () => void }) {
  const [pw, setPw] = useState("");
  const [mine, setMine] = useState("");
  const [err, setErr] = useState("");
  const show = async (password?: string) => {
    setErr("");
    try {
      setPw((await api("/api/admin/backups/password", { body: { password: password || "" } })).password);
    } catch (e: any) {
      setErr(e.message);
    }
  };
  useEffect(() => {
    if (first) show();
  }, []);
  const file = () => {
    const a = document.createElement("a");
    const text = `Backup password for the Llamble instance at ${session.server}\r\n\r\n${pw}\r\n\r\nYou need it to restore a backup. Keep it somewhere that isn't the machine Llamble runs on.\r\n`;
    a.href = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
    a.download = "Llamble backup password.txt";
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
  };
  const saved = async () => {
    try {
      if (first) await api("/api/admin/backups/password", { body: { saved: true } });
      closeModal();
      then?.();
    } catch (e: any) {
      setErr(e.message);
    }
  };
  if (!pw)
    return (
      <form className="modal" onSubmit={(e) => (e.preventDefault(), show(mine))}>
        <h2>Show the backup password</h2>
        {!first && (
          <label>
            Your account password
            <input type="password" value={mine} onChange={(e) => setMine(e.target.value)} autoFocus autoComplete="current-password" />
          </label>
        )}
        {err && <div className="form-error">{err}</div>}
        <div className="modal-foot">
          <button type="button" className="btn link" onClick={closeModal}>
            Cancel
          </button>
          <button className="btn primary" disabled={!mine}>
            Show
          </button>
        </div>
      </form>
    );
  const w = pw.split("-");
  return (
    <div className="modal">
      <h2>{first ? "Save your backup password" : "Your backup password"}</h2>
      <p className="muted">Backups are locked before they leave this machine, so the PC, server or cloud company holding them can't read them.</p>
      <div className="backup-code words" onClick={() => copy(pw)}>
        {w.slice(0, 3).join("-")}-<wbr />
        {w.slice(3).join("-")}
      </div>
      <div className="row gap">
        <button className="btn" onClick={() => copy(pw)}>
          Copy
        </button>
        <button className="btn" onClick={file}>
          Save as a file
        </button>
      </div>
      <div className="backup-warn">
        <b>You need it to restore.</b> Without it nobody can open these backups, us included. Keep it somewhere that isn't this machine.
      </div>
      {err && <div className="form-error">{err}</div>}
      <div className="modal-foot">
        <button className="btn primary" onClick={saved}>
          {first ? "I saved it" : "Done"}
        </button>
      </div>
    </div>
  );
}

// ---- a place's form, also used when restoring on a new install

export interface PlaceForm {
  id: string;
  kind: string;
  name: string;
  host: string;
  port: string;
  user: string;
  secret: string;
  key: string;
  path: string;
  bucket: string;
  endpoint: string;
  region: string;
}
export const emptyPlace: PlaceForm = { id: "", kind: "smb", name: "", host: "", port: "", user: "", secret: "", key: "", path: "", bucket: "", endpoint: "", region: "" };
export const placeBody = (f: PlaceForm) => ({ ...f, port: Number(f.port) || 0 });

function formOf(p?: Place): PlaceForm {
  if (!p?.edit) return emptyPlace;
  const e = p.edit;
  const [bucket, ...rest] = e.path.split("/");
  return {
    ...emptyPlace,
    id: p.id,
    kind: p.kind,
    name: p.name,
    host: p.kind === "smb" ? p.where : e.host,
    port: e.port && e.port !== 22 ? String(e.port) : "",
    user: e.user,
    path: p.kind === "s3" ? rest.join("/") : e.path,
    bucket: p.kind === "s3" ? bucket : "",
    endpoint: e.endpoint,
    region: e.region,
  };
}

const KINDS = [
  { id: "smb", name: "A PC or NAS", about: "A shared folder on your home network. If the PC is off, it catches up later." },
  { id: "sftp", name: "Another server", about: "Any server you can sign in to with SFTP, at home or rented" },
  { id: "s3", name: "Cloud storage", about: "Backblaze B2, Cloudflare R2, Wasabi, Amazon S3 and others that work the same way" },
  { id: "local", name: "Another folder on this machine", about: "Such as a USB drive that's always plugged in" },
];

export function PlaceFields({ f, set, editing, kinds = ["smb", "sftp", "s3", "local"] }: { f: PlaceForm; set: (f: PlaceForm) => void; editing?: Place; kinds?: string[] }) {
  const [useKey, setUseKey] = useState(!!editing?.edit?.has_key);
  const field = (k: keyof PlaceForm, label: string, more: React.InputHTMLAttributes<HTMLInputElement> = {}) => (
    <label className="grow">
      {label}
      <input value={f[k]} onChange={(e) => set({ ...f, [k]: e.target.value })} autoComplete="off" autoCapitalize="off" spellCheck={false} {...more} />
    </label>
  );
  const secret = (label: string) => field("secret", label, { type: "password", autoComplete: "new-password", placeholder: editing && !editing.edit?.has_key ? "The same as before" : "" });
  return (
    <>
      {!editing &&
        KINDS.filter((k) => kinds.includes(k.id)).map((k) => (
          <button type="button" key={k.id} className={"first-opt" + (f.kind === k.id ? " on" : "")} aria-pressed={f.kind === k.id} onClick={() => set({ ...f, kind: k.id })}>
            <b>{k.name}</b>
            <span className="muted small">{k.about}</span>
          </button>
        ))}
      {f.kind === "smb" && (
        <>
          {field("host", "Shared folder", { placeholder: "\\\\LIVING-ROOM-PC\\Llamble backups" })}
          <div className="backup-two">
            {field("user", "Username")}
            {secret("Password")}
          </div>
        </>
      )}
      {f.kind === "sftp" && (
        <>
          <div className="backup-two">
            {field("host", "Server address", { placeholder: "backup.example.com" })}
            {field("port", "Port", { placeholder: "22", inputMode: "numeric" })}
          </div>
          <div className="backup-two">
            {field("user", "Username")}
            {!useKey && secret("Password")}
          </div>
          {useKey && (
            <label>
              Private key
              <textarea rows={4} value={f.key} onChange={(e) => set({ ...f, key: e.target.value, secret: "" })} placeholder={editing ? "The same as before" : "-----BEGIN OPENSSH PRIVATE KEY-----"} spellCheck={false} />
            </label>
          )}
          <button type="button" className="btn link" onClick={() => (setUseKey(!useKey), set({ ...f, key: "", secret: "" }))}>
            {useKey ? "Use a password" : "Use a private key instead"}
          </button>
          {field("path", "Folder", { placeholder: "llamble-backups" })}
        </>
      )}
      {f.kind === "s3" && (
        <>
          {field("endpoint", "Endpoint", { placeholder: "https://s3.us-west-004.backblazeb2.com" })}
          <div className="backup-two">
            {field("bucket", "Bucket")}
            {field("region", "Region (if it has one)", { placeholder: "us-west-004" })}
          </div>
          <div className="backup-two">
            {field("user", "Access key ID")}
            {secret("Secret key")}
          </div>
          {field("path", "Folder in the bucket", { placeholder: "llamble" })}
        </>
      )}
      {f.kind === "local" && field("path", "Folder, as Llamble sees it", { placeholder: "/mnt/usb/llamble" })}
    </>
  );
}

function PlaceModal({ place, done }: { place?: Place; done: () => void }) {
  const master = useStore((s) => s.me?.instance_role === "master");
  const [f, setF] = useState(() => formOf(place));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr("");
    try {
      const r = await api("/api/admin/backups/places", { body: placeBody(f) });
      toast(`Connected. A test file was written, read back and removed.${r.free ? ` ${formatBytes(r.free)} free.` : ""}`);
      done();
      closeModal();
    } catch (x: any) {
      setErr(x.message);
      setBusy(false);
    }
  };
  const act = async (method: string, body?: any) => {
    try {
      await api(`/api/admin/backups/places/${place!.id}`, { method, body });
      done();
      closeModal();
    } catch (x: any) {
      setErr(x.message);
    }
  };
  return (
    <form className="modal backup-place" onSubmit={save}>
      <h2>{place ? place.name : "Add a place for backups"}</h2>
      <PlaceFields f={f} set={setF} editing={place} kinds={master ? undefined : ["smb", "sftp", "s3"]} />
      <label>
        Name <span className="muted">(optional)</span>
        <input value={f.name} maxLength={40} onChange={(e) => setF({ ...f, name: e.target.value })} />
      </label>
      {place && (
        <div className="row gap" style={{ marginTop: 14 }}>
          <button type="button" className="btn small" onClick={() => act("PUT", { on: !place.on })}>
            {place.on ? "Turn off" : "Turn on"}
          </button>
          <button
            type="button"
            className="btn small"
            onClick={() => openModal({ kind: "confirm", title: `Stop using ${place.name}?`, body: "New backups won't go there any more. The ones already there stay where they are.", confirmLabel: "Stop using it", onConfirm: () => act("DELETE") })}
          >
            Remove
          </button>
        </div>
      )}
      {err && <div className="form-error">{err}</div>}
      {busy && <p className="muted small">Trying it: writing a small file, reading it back and removing it…</p>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy}>
          {place ? "Save" : "Add this place"}
        </button>
      </div>
    </form>
  );
}

/** Send a backup file with its passwords in headers (the file itself can be many gigabytes). */
export function sendBackup(url: string, file: File, headers: Record<string, string>, progress: (done: number, total: number) => void): Promise<any> {
  return new Promise((ok, no) => {
    const x = new XMLHttpRequest();
    x.open("PUT", url);
    for (const [k, v] of Object.entries(headers)) x.setRequestHeader(k, v);
    x.upload.onprogress = (e) => progress(e.loaded, e.total);
    x.onload = () => {
      let d: any = null;
      try {
        d = JSON.parse(x.responseText);
      } catch {}
      if (x.status < 300) ok(d);
      else no(new Error(d?.error || `It didn't work (${x.status})`));
    };
    // a wrong password is answered at once, which some browsers show as a broken connection
    x.onerror = () => no(new Error("The connection broke off. If you just typed the backup password, check it and try again."));
    x.send(file);
  });
}

function RestoreModal({ backup, done }: { backup?: Backup; done: () => void }) {
  const [mine, setMine] = useState("");
  const [pw, setPw] = useState("");
  const [file, setFile] = useState<File | null>(null);
  const [sure, setSure] = useState(false);
  const [err, setErr] = useState("");
  const [sent, setSent] = useState<[number, number] | null>(null);
  const go = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr("");
    setSent([0, 0]);
    try {
      if (backup) await api("/api/admin/backups/restore", { body: { id: backup.id, password: mine } });
      else await sendBackup(`${session.server}/api/admin/backups/restore-file`, file!, { Authorization: `Bearer ${session.token}`, "x-account-password": encodeURIComponent(mine), "x-backup-password": encodeURIComponent(pw) }, (a, b) => setSent([a, b]));
      done();
      closeModal();
    } catch (x: any) {
      setErr(x.message);
      setSent(null);
    }
  };
  return (
    <form className="modal" onSubmit={go}>
      <h2>{backup ? `Go back to ${low(when(backup.at))}?` : "Restore from a file"}</h2>
      {!backup && (
        <>
          <label>
            Backup file
            <input type="file" accept=".llamble-backup" onChange={(e) => setFile(e.target.files?.[0] || null)} />
          </label>
          <label>
            Backup password
            <input value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="off" autoCapitalize="off" spellCheck={false} />
          </label>
        </>
      )}
      <ul className="backup-points">
        <li>Everything on this instance goes back to how it was then. Messages, files and accounts since then go away.</li>
        <li>Posts and accounts deleted since then come back.</li>
        <li>How things are now is backed up first, so you can undo this for two weeks.</li>
        <li>Everyone is disconnected for a minute while Llamble starts again.</li>
      </ul>
      <label className="check-row">
        <input type="checkbox" checked={sure} onChange={(e) => setSure(e.target.checked)} />
        <span>Yes, replace what's here now</span>
      </label>
      <label>
        Your account password
        <input type="password" value={mine} onChange={(e) => setMine(e.target.value)} autoComplete="current-password" />
      </label>
      {sent && sent[1] > 0 && <Bar done={sent[0]} total={sent[1]} />}
      {err && <div className="form-error">{err}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn red" disabled={!sure || !mine || !!sent || (!backup && (!file || !pw))}>
          {sent ? "One moment…" : "Restore"}
        </button>
      </div>
    </form>
  );
}

function MoveModal() {
  const [mine, setMine] = useState("");
  const [err, setErr] = useState("");
  const [m, setM] = useState<any>(null);
  const [ended, setEnded] = useState("");
  const address = useRef("");
  const start = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr("");
    try {
      const r = await api("/api/admin/backups/move", { body: { password: mine } });
      address.current = r.address;
      setM(r);
    } catch (x: any) {
      setErr(x.message);
    }
  };
  const live = !!m && !ended;
  useEffect(() => {
    if (!live) return;
    const t = setInterval(async () => {
      try {
        const r = await api("/api/admin/backups/move");
        if (r.on) setM(r);
        else setEnded("This code has run out, or was typed wrong too many times. Close this and make a new one.");
      } catch {
        // paused for the last changes, or gone: the app shows where it went
      }
    }, 1500);
    return () => clearInterval(t);
  }, [live]);
  const stop = () => {
    if (m) api("/api/admin/backups/move", { method: "DELETE" }).catch(() => {});
    closeModal();
  };
  if (!m)
    return (
      <form className="modal" onSubmit={start}>
        <h2>Move this instance</h2>
        <p className="muted">
          You need a new, empty Llamble in the other place. Accounts, messages, files, games and settings are copied over, and everyone stays signed in. This one keeps working until the new one has checked that it has everything.
        </p>
        <label>
          Your account password
          <input type="password" value={mine} onChange={(e) => setMine(e.target.value)} autoFocus autoComplete="current-password" />
        </label>
        {err && <div className="form-error">{err}</div>}
        <div className="modal-foot">
          <button type="button" className="btn link" onClick={closeModal}>
            Cancel
          </button>
          <button className="btn primary" disabled={!mine}>
            Make a move code
          </button>
        </div>
      </form>
    );
  return (
    <div className="modal">
      <h2>Move this instance</h2>
      {ended ? (
        <p>{ended}</p>
      ) : m.stage === "waiting" ? (
        <>
          <p className="muted">
            Install Llamble in the new place and open it. Choose <b>Move an instance here</b> and type these in:
          </p>
          <div className="profile-section">This instance's address</div>
          <div className="backup-code words" onClick={() => copy(address.current)}>
            {address.current}
          </div>
          <div className="profile-section">Move code</div>
          <div className="backup-code" onClick={() => copy(m.code)}>
            {m.code}
          </div>
          <p className="muted small">
            Works once, for the next {Math.max(1, Math.ceil(m.left_s / 60))} minutes. Anyone with this code can copy your whole instance, so don't share it.
          </p>
        </>
      ) : (
        <>
          <p>{m.stage === "pause" ? "Sending the last changes. This instance is closed for a moment." : "The new instance is copying everything. This one still works for everyone."}</p>
          <Bar done={m.sent} total={m.total} />
          <p className="muted small">
            {formatBytes(m.sent)} of {formatBytes(m.total)}
          </p>
        </>
      )}
      <div className="modal-foot">
        {!ended && m.stage === "waiting" && <span className="muted small grow">Waiting for the new instance…</span>}
        <button className="btn" onClick={ended ? closeModal : stop}>
          {ended ? "Close" : "Cancel"}
        </button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- after a move, on the old one

const host = (u: string) => u.replace(/^https?:\/\//, "");

/** What the old instance shows once it has moved. `go` takes this device there. */
export function Moved({ server, to, go }: { server: string; to: string[]; go: (url: string) => void }) {
  const [open, setOpen] = useState(false);
  const [pw, setPw] = useState("");
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const reopen = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr("");
    setBusy(true);
    try {
      await api("/api/moved/reopen", { server, token: null, body: { password: pw } });
      for (let i = 0; i < 60; i++) {
        await new Promise((r) => setTimeout(r, 1000));
        const v = await api("/api/info", { server, token: null }).catch(() => null);
        if (v && !v.moved) return location.reload();
      }
      setErr("It hasn't come back yet. Reload this page in a moment.");
    } catch (x: any) {
      setErr(x.message);
    }
    setBusy(false);
  };
  return (
    <div className="login-bg">
      <div className="titlebar-drag" />
      <div className="login-card moved-card">
        <img className="login-logo" src="./logo-banner.jpg" alt="Llamble" />
        <h1>This instance has moved</h1>
        <p className="muted">
          {to.length ? (
            <>
              It's now at{" "}
              {to.map((u, i) => (
                <span key={u}>
                  {i > 0 && " or "}
                  <b>{host(u)}</b>
                </span>
              ))}
              .
            </>
          ) : (
            "Ask the person who runs it for the new address."
          )}
        </p>
        {to.map((u, i) => (
          <button key={u} className={"btn wide" + (i ? "" : " primary")} onClick={() => go(u)}>
            {to.length > 1 ? `Go to ${host(u)}` : "Go there"}
          </button>
        ))}
        <div className="moved-back">
          <div className="bold">Something wrong with the new one?</div>
          <div className="muted small">The Master Admin can open this copy again. It has everything up to the move, and nothing posted since.</div>
          {open ? (
            <form onSubmit={reopen}>
              <label>
                Master Admin's password
                <input type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoFocus />
              </label>
              <p className="muted small">Switch the new one off first. Two copies running at once would fight over your web address and your store games.</p>
              {err && <div className="form-error">{err}</div>}
              <button className="btn" disabled={!pw || busy}>
                {busy ? "Opening…" : "Open this one again"}
              </button>
            </form>
          ) : (
            <button className="btn small" onClick={() => setOpen(true)}>
              Open this one again
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
