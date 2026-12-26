// Saves kept on this device, for games and for apps that run on the device ("Where your game or
// app runs" in the SDK). A game's or app's frame has no storage of its own (it's sandboxed), so
// it asks Llamble: save_get, save_set, save_delete, save_list -> saved. Everything stays in this
// browser's (or the app's) own storage for this address: nothing is sent to an instance or to
// Llamble Play. A backup file moves it to another device.
import { api, session } from "./api";
import { androidSave, isAndroidApp } from "./android";
import { useStore } from "./store";

/** the most one value, and one game or app, may keep (characters of JSON) */
export const MAX_VALUE = 2 * 1024 * 1024;
export const MAX_TOTAL = 50 * 1024 * 1024;
export const MAX_KEYS = 1000;
export const MAX_KEY = 128;
const FORMAT = "llamble-saves/1";

export type SaveInfo = { package: string; name: string; version?: string; bytes: number; count: number; updated: number };
type Meta = SaveInfo & { owner: string };
type Item = { owner: string; package: string; key: string; json: string };

class SaveError extends Error {
  constructor(public code: string, message: string) {
    super(message);
  }
}

let dbp: Promise<IDBDatabase> | null = null;
function db(): Promise<IDBDatabase> {
  if (!dbp) {
    dbp = new Promise<IDBDatabase>((res, rej) => {
      const r = indexedDB.open("llamble-saves", 1);
      r.onupgradeneeded = () => {
        r.result.createObjectStore("items", { keyPath: ["owner", "package", "key"] });
        r.result.createObjectStore("meta", { keyPath: ["owner", "package"] });
      };
      r.onsuccess = () => res(r.result);
      r.onerror = () => rej(r.error);
    });
    dbp.catch(() => (dbp = null));
  }
  return dbp;
}

function req<T>(r: IDBRequest<T>): Promise<T> {
  return new Promise((res, rej) => {
    r.onsuccess = () => res(r.result);
    r.onerror = () => rej(r.error);
  });
}

/** One transaction over both stores: all of `f` is kept, or none of it. */
async function tx<T>(mode: IDBTransactionMode, f: (items: IDBObjectStore, meta: IDBObjectStore) => Promise<T>): Promise<T> {
  const t = (await db()).transaction(["items", "meta"], mode);
  const done = new Promise<void>((res, rej) => {
    t.oncomplete = () => res();
    t.onerror = t.onabort = () => rej(t.error?.name === "QuotaExceededError" ? new SaveError("full", "This device is out of space") : t.error ?? new Error("The save didn't finish"));
  });
  done.catch(() => {});
  try {
    const out = await f(t.objectStore("items"), t.objectStore("meta"));
    await done;
    return out;
  } catch (e) {
    try {
      t.abort();
    } catch {}
    throw e;
  }
}

const all = (owner: string, pkg: string) => IDBKeyRange.bound([owner, pkg, ""], [owner, pkg, "\uffff"]);

// ---------------------------------------------------------------- whose saves

const localOwner = () => `${session.server}|${useStore.getState().me?.id ?? ""}`;
const tagKey = () => "llamble.savesOwner." + localOwner();

/** The store's tag for this person's Llamble account, once it's known (kept, so saves are found
 *  while the store can't be reached). */
export function rememberAccount(account?: string | null) {
  if (typeof account !== "string" || !account) return;
  try {
    localStorage.setItem(tagKey(), account);
  } catch {}
  owners.set(localOwner(), Promise.resolve(account));
}

const owners = new Map<string, Promise<string>>();
/** Saves belong to the Llamble account when there is one, else to this person on this server. */
function owner(): Promise<string> {
  const local = localOwner();
  let p = owners.get(local);
  if (!p) {
    const known = localStorage.getItem(tagKey());
    p = known
      ? Promise.resolve(known)
      : api<{ account?: string | null }>("/api/own/apps").then(
          (r) => {
            if (r.account) localStorage.setItem(tagKey(), r.account);
            return r.account || local;
          },
          () => {
            owners.delete(local); // asked again next time
            return local;
          },
        );
    owners.set(local, p);
  }
  return p;
}

/** Saves made before the Llamble account was linked move to it (only when it has none). */
async function adopt(o: string, pkg: string) {
  const local = localOwner();
  if (o === local) return;
  await tx("readwrite", async (items, meta) => {
    const old: Meta | undefined = await req(meta.get([local, pkg]));
    if (!old || (await req(meta.get([o, pkg])))) return;
    for (const it of (await req(items.getAll(all(local, pkg)))) as Item[]) items.put({ ...it, owner: o });
    items.delete(all(local, pkg));
    meta.put({ ...old, owner: o });
    meta.delete([local, pkg]);
  });
}

const adopted = new Set<string>();
async function whose(pkg: string): Promise<string> {
  const o = await owner();
  const k = `${o}|${pkg}`;
  if (!adopted.has(k)) {
    await adopt(o, pkg);
    adopted.add(k);
  }
  return o;
}

// ---------------------------------------------------------------- what a game or app asks

const goodKey = (k: unknown): k is string => typeof k === "string" && k.length > 0 && k.length <= MAX_KEY;

type Of = { package: string; name: string; version?: string };

async function put(of: Of, key: string, value: unknown) {
  const json = JSON.stringify(value ?? null);
  if (json.length > MAX_VALUE) throw new SaveError("too_big", "One save can be 2 MB at most");
  const o = await whose(of.package);
  await tx("readwrite", async (items, meta) => {
    const m: Meta | undefined = await req(meta.get([o, of.package]));
    const old: Item | undefined = await req(items.get([o, of.package, key]));
    const bytes = (m?.bytes ?? 0) - (old?.json.length ?? 0) + json.length;
    const count = (m?.count ?? 0) + (old ? 0 : 1);
    if (bytes > MAX_TOTAL) throw new SaveError("full", "Its saves can be 50 MB at most");
    if (count > MAX_KEYS) throw new SaveError("full", "It can keep 1,000 saves at most");
    items.put({ owner: o, package: of.package, key, json });
    meta.put({ owner: o, package: of.package, name: of.name, version: of.version, bytes, count, updated: Date.now() });
  });
  // ask the browser not to clear this site's storage when space runs low
  navigator.storage?.persist?.().catch(() => {});
}

async function remove(pkg: string, key: string) {
  const o = await whose(pkg);
  await tx("readwrite", async (items, meta) => {
    const old: Item | undefined = await req(items.get([o, pkg, key]));
    const m: Meta | undefined = await req(meta.get([o, pkg]));
    if (!old || !m) return;
    items.delete([o, pkg, key]);
    if (m.count <= 1) meta.delete([o, pkg]);
    else meta.put({ ...m, bytes: m.bytes - old.json.length, count: m.count - 1, updated: Date.now() });
  });
}

export const isSaveOp = (op: unknown) => op === "save_get" || op === "save_set" || op === "save_delete" || op === "save_list";

let line: Promise<unknown> = Promise.resolve();
/** Answer one of the save calls. In the order they were asked, so a read after a write sees it. */
export function answerSave(of: Of, msg: any): Promise<any> {
  const run = async () => {
    const base = { op: "saved", id: msg.id };
    try {
      if (msg.op !== "save_list" && !goodKey(msg.key)) throw new SaveError("bad_key", "A save's key is 1 to 128 characters");
      if (msg.op === "save_set") {
        await put(of, msg.key, msg.value);
        return { ...base, ok: true };
      }
      if (msg.op === "save_delete") {
        await remove(of.package, msg.key);
        return { ...base, ok: true };
      }
      const o = await whose(of.package);
      if (msg.op === "save_list") {
        const keys = await tx("readonly", (items) => req(items.getAllKeys(all(o, of.package))));
        return { ...base, ok: true, keys: (keys as string[][]).map((k) => k[2]) };
      }
      const it = await tx("readonly", (items) => req(items.get([o, of.package, msg.key])) as Promise<Item | undefined>);
      return { ...base, ok: true, found: !!it, value: it ? JSON.parse(it.json) : null };
    } catch (e: any) {
      return { ...base, ok: false, error: { code: e?.code && typeof e.code === "string" ? e.code : "not_saved", message: e?.message || "This device couldn't keep the save" } };
    }
  };
  const r = line.then(run);
  line = r;
  return r;
}

// ---------------------------------------------------------------- what the person sees

/** Everything kept here for this person, biggest first. */
export async function listSaves(): Promise<SaveInfo[]> {
  const local = localOwner();
  const o = await owner();
  const metas = await tx("readonly", (_items, meta) => req(meta.getAll()) as Promise<Meta[]>);
  for (const m of metas) if (m.owner === local && o !== local) await whose(m.package);
  const now = await tx("readonly", (_items, meta) => req(meta.getAll()) as Promise<Meta[]>);
  return now.filter((m) => m.owner === o).map(({ owner: _o, ...m }) => m).sort((a, b) => b.bytes - a.bytes);
}

export async function savesOf(pkg: string): Promise<SaveInfo | null> {
  const o = await whose(pkg);
  return (await tx("readonly", (_items, meta) => req(meta.get([o, pkg])) as Promise<Meta | undefined>)) ?? null;
}

export async function eraseSaves(pkg: string) {
  const o = await whose(pkg);
  await tx("readwrite", async (items, meta) => {
    items.delete(all(o, pkg));
    meta.delete([o, pkg]);
  });
}

/** Save a backup file: everything one game or app keeps here. Returns the file's name. */
export async function backupSaves(of: Of): Promise<string> {
  const o = await whose(of.package);
  const items = (await tx("readonly", (s) => req(s.getAll(all(o, of.package))))) as Item[];
  if (!items.length) throw new Error("There's nothing saved yet");
  const body = { format: FORMAT, package: of.package, name: of.name, version: of.version, saved_at: new Date().toISOString(), items: Object.fromEntries(items.map((i) => [i.key, JSON.parse(i.json)])) };
  const blob = new Blob([JSON.stringify(body)], { type: "application/json" });
  const d = new Date();
  const day = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
  const file = `${of.name.replace(/[\\/:*?"<>|]/g, "")} backup ${day}.json`;
  if (isAndroidApp) {
    await androidSave(blob, file);
    return file;
  }
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = file;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
  return file;
}

export type Backup = { package: string; name: string; saved_at?: string; items: [string, string][] };

/** Read a backup file (nothing is changed yet). */
export async function readBackup(f: File, pkg: string): Promise<Backup> {
  let v: any = null;
  try {
    v = f.size <= MAX_TOTAL * 2 ? JSON.parse(await f.text()) : null;
  } catch {}
  if (!v || v.format !== FORMAT || typeof v.package !== "string" || !v.items || typeof v.items !== "object" || Array.isArray(v.items)) throw new Error("That isn't a Llamble backup file");
  if (v.package !== pkg) throw new Error(`That backup is from ${typeof v.name === "string" ? v.name.slice(0, 80) : "something else"}`);
  const items = Object.entries(v.items).map(([k, x]) => [k, JSON.stringify(x ?? null)] as [string, string]);
  if (items.length > MAX_KEYS || items.some(([k, j]) => !goodKey(k) || j.length > MAX_VALUE) || items.reduce((t, [, j]) => t + j.length, 0) > MAX_TOTAL) throw new Error("That backup is too big or damaged");
  return { package: v.package, name: String(v.name ?? ""), saved_at: typeof v.saved_at === "string" ? v.saved_at : undefined, items };
}

/** Put a backup back: it replaces what's here, all of it or nothing. */
export async function restoreSaves(of: Of, b: Backup) {
  const o = await whose(of.package);
  await tx("readwrite", async (items, meta) => {
    items.delete(all(o, of.package));
    for (const [key, json] of b.items) items.put({ owner: o, package: of.package, key, json });
    if (b.items.length) meta.put({ owner: o, package: of.package, name: of.name, version: of.version, bytes: b.items.reduce((t, [, j]) => t + j.length, 0), count: b.items.length, updated: Date.now() });
    else meta.delete([o, of.package]);
  });
}
