// Apps that run on the person's device: their tiles, their page (the sandboxed frame and its
// bridge), and the backup, restore and erase buttons every save on this device has.
import { useEffect, useRef, useState } from "react";
import { isAndroidApp } from "../android";
import { deviceAppLink, loadDeviceApps, openDeviceApp, useDeviceApps, type DeviceAppLink } from "../deviceapps";
import { sizeText } from "../gamehub";
import { answerSave, backupSaves, eraseSaves, isSaveOp, listSaves, readBackup, restoreSaves, savesOf, type SaveInfo } from "../saves";
import { openHome, useStore } from "../store";
import { openModal, toast } from "../ui";
import { AppIcon } from "./Apps";
import { Icon } from "./common";

const inBrowser = () => !isAndroidApp && !window.llambleNative;

/** Backup, Restore and Erase for one game's or app's saves. `onChange`: they were replaced. */
export function SaveButtons({ of, has, onChange }: { of: { package: string; name: string; version?: string }; has: boolean; onChange: () => void }) {
  const file = useRef<HTMLInputElement>(null);
  const backup = () =>
    backupSaves(of)
      .then((f) => toast(isAndroidApp ? `Saved to Downloads: ${f}` : `Backup saved: ${f}`))
      .catch((e) => toast(e.message || "Couldn't save the backup", "error"));
  const restore = async (f?: File) => {
    if (!f) return;
    try {
      const b = await readBackup(f, of.package);
      const day = b.saved_at && !isNaN(Date.parse(b.saved_at)) ? ` from ${new Date(b.saved_at).toLocaleString()}` : "";
      const go = async () => {
        await restoreSaves(of, b);
        toast("Backup restored");
        onChange();
      };
      if (!(await savesOf(of.package))) return await go();
      openModal({ kind: "confirm", title: `Restore ${of.name}?`, body: `The backup${day} replaces what ${of.name} has saved on this device now.`, confirmLabel: "Restore", danger: true, onConfirm: go });
    } catch (e: any) {
      toast(e.message || "Couldn't read that file", "error");
    }
  };
  const erase = () =>
    openModal({
      kind: "confirm",
      title: `Erase ${of.name}'s saves?`,
      body: `Everything ${of.name} saved on this device is deleted for good. Save a backup first if you might want it again.`,
      confirmLabel: "Erase",
      danger: true,
      onConfirm: async () => {
        await eraseSaves(of.package);
        toast("Erased");
        onChange();
      },
    });
  return (
    <span className="row gap wrap save-buttons">
      <button className="btn small secondary" onClick={backup} disabled={!has} title={has ? "One file with everything it saved here" : "Nothing is saved yet"}>
        Save a backup
      </button>
      <button className="btn small secondary" onClick={() => file.current?.click()} title="Put back what a backup file holds">
        Restore
      </button>
      <button className="btn small secondary" onClick={erase} disabled={!has}>
        Erase
      </button>
      <input
        ref={file}
        type="file"
        accept=".json,application/json"
        hidden
        onChange={(e) => {
          restore(e.target.files?.[0]);
          e.target.value = "";
        }}
      />
    </span>
  );
}

/** Settings → Games: what games and apps keep on this device. */
export function DeviceSaves() {
  const [list, setList] = useState<SaveInfo[] | null>(null);
  const load = () => listSaves().then(setList, () => setList([]));
  useEffect(() => {
    load();
  }, []);
  if (!list) return null;
  return (
    <>
      <div className="profile-section">Saved on this device</div>
      <p className="muted small">
        {list.length ? "" : "Nothing yet. "}
        Games and apps that run on your device keep their saves here, not on your instance. {inBrowser() ? "Clearing this browser's site data deletes them, so save a backup of anything you'd miss." : "Save a backup to move them to another device."}
      </p>
      {list.map((s) => (
        <div key={s.package} className="perm-row device-save">
          <div>
            <div className="bold">{s.name}</div>
            <div className="muted small">
              {sizeText(s.bytes)} · last saved {new Date(s.updated).toLocaleString()}
            </div>
          </div>
          <SaveButtons of={s} has onChange={load} />
        </div>
      ))}
    </>
  );
}

/** Your apps that run on this device, as a group of tiles (nothing when you have none). */
export function DeviceAppTiles({ find = "" }: { find?: string }) {
  const apps = useDeviceApps((s) => s.apps);
  useEffect(() => {
    loadDeviceApps();
  }, []);
  const f = find.trim().toLowerCase();
  const shown = apps.filter((a) => !f || a.title.toLowerCase().includes(f) || a.tagline?.toLowerCase().includes(f));
  if (!shown.length) return null;
  return (
    <section className="play-group" data-group="apps">
      <h2 className="play-h">Your apps</h2>
      <div className="apps-grid">
        {shown.map((a) => (
          <div key={a.slug} className="app-tile game-tile device-app">
            <button className="tile-art" onClick={() => openDeviceApp(a.slug)} aria-label={`Open ${a.title}`}>
              {a.cover ? <img className="tile-cover" src={a.cover} alt="" /> : <AppIcon app={{ name: a.title }} size={72} />}
            </button>
            <div>
              <div className="bold">{a.title}</div>
              <div className="muted small">Runs on your device</div>
            </div>
            {a.tagline && <p className="small">{a.tagline}</p>}
            <div className="row gap wrap tile-actions">
              <button className="btn primary small" onClick={() => openDeviceApp(a.slug)}>
                Open
              </button>
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}

/** An app's page: a bar with its backup buttons, and its screens. */
export function DeviceAppView({ slug }: { slug: string }) {
  const info = useDeviceApps((s) => s.apps.find((a) => a.slug === slug));
  const [link, setLink] = useState<DeviceAppLink | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [has, setHas] = useState(false);
  const [menu, setMenu] = useState(false);
  /** goes up when the saves were replaced: the app starts again and reads them */
  const [n, setN] = useState(0);
  useEffect(() => {
    let gone = false;
    setErr(null);
    setLink(null);
    deviceAppLink(slug).then(
      (l) => !gone && setLink(l),
      (e) => !gone && setErr(e.message || "Couldn't open the app"),
    );
    return () => {
      gone = true;
    };
  }, [slug, n]);
  const look = () => link && savesOf(link.package).then((s) => setHas(!!s), () => {});
  useEffect(() => {
    look();
  }, [link]);
  const name = link?.name ?? info?.title ?? "App";
  return (
    <div className="app-view device-app-view">
      <div className="app-bar">
        <span className="grow bold">{name}</span>
        {link && (
          <button className={"btn small secondary" + (menu ? " on" : "")} aria-expanded={menu} onClick={() => setMenu(!menu)}>
            Saves
          </button>
        )}
        <button className="icon-btn" title="Close" aria-label="Close" onClick={() => openHome()}>
          <Icon name="x" size={18} />
        </button>
      </div>
      {link && menu && (
        <div className="app-run-bar device-saves-bar">
          <span className="small muted grow">
            {inBrowser() ? "Your data stays in this browser. Clearing its site data deletes it, so save a backup now and then." : "Your data stays on this device. A backup file moves it to another one."}
          </span>
          <SaveButtons of={{ package: link.package, name, version: link.version }} has={has} onChange={() => setN((x) => x + 1)} />
        </div>
      )}
      {err ? (
        <div className="app-frame-msg">
          <p className="muted">{err}</p>
          <button className="btn secondary" onClick={() => setN((x) => x + 1)}>
            Try again
          </button>
        </div>
      ) : !link ? (
        <div className="app-frame-msg muted">Opening…</div>
      ) : (
        <DeviceFrame key={link.url} link={link} name={name} onSaved={look} />
      )}
    </div>
  );
}

/** The app's screens, sandboxed. There's no server behind it: calls are refused, saves are kept
 *  here, and nothing else is offered. */
function DeviceFrame({ link, name, onSaved }: { link: DeviceAppLink; name: string; onSaved: () => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  useEffect(() => {
    let hello = false;
    const win = () => ref.current?.contentWindow;
    const post = (m: any) => win()?.postMessage(JSON.stringify(m), "*");
    const none = { code: "no_server", message: "This app runs on your device. There's no server to ask." };
    const onMessage = async (ev: MessageEvent) => {
      if (!win() || ev.source !== win()) return;
      let m = ev.data;
      if (typeof m === "string") {
        try {
          m = JSON.parse(m);
        } catch {
          return;
        }
      }
      if (!m || typeof m !== "object" || !m.op) return;
      if (m.op === "hello") {
        const me = useStore.getState().me;
        hello = true;
        post({
          op: "context",
          device: true,
          me: { id: me?.id, name: me?.display_name || me?.username, kid: !!me?.is_kid },
          door: { kind: "home" },
          places: [],
          theme: { mode: document.documentElement.dataset.theme === "light" ? "light" : "dark" },
          permissions: link.permissions,
        });
        return;
      }
      if (!hello) return;
      if (isSaveOp(m.op)) {
        post(await answerSave({ package: link.package, name, version: link.version }, m));
        if (m.op !== "save_get" && m.op !== "save_list") onSaved();
      } else if (m.op === "call") post({ op: "result", id: m.id, ok: false, error: none });
      else if (m.op === "upload") post({ op: "uploaded", id: m.id, ok: false, error: none });
      else if (m.op === "pick_place") post({ op: "picked", id: m.id, place: null });
      else if (m.op === "close") openHome();
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);
  return <iframe ref={ref} className="app-frame" src={link.url} sandbox="allow-scripts" allow={link.permissions.includes("camera") ? "camera; clipboard-write; fullscreen" : "clipboard-write; fullscreen"} title={name} />;
}
