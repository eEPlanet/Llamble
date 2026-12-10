// Space types (spacetypes.ts): a space of one in a server (its web build in the space view),
// Server Settings → Space types (ask to add one, take it off), and Space types on this Llamble
// for the people who manage add-ons (add from the store, approve requests, remove).
import { useEffect, useRef, useState } from "react";
import { api, session } from "../api";
import { onEvent, useStore } from "../store";
import type { Channel } from "../types";
import { seatsText, useSpaceTypes, type SpaceType } from "../spacetypes";
import { openModal, toast } from "../ui";
import { openTown, TOWN_PROTOCOL } from "../town";
import { Toggle } from "./common";

function useBusy() {
  const [busy, setBusy] = useState(false);
  const run = async (f: () => Promise<any>) => {
    setBusy(true);
    try {
      return await f();
    } catch (e: any) {
      toast(e?.message || "That didn't work", "error");
    } finally {
      setBusy(false);
    }
  };
  return { busy, run };
}

const ask = (id: string, gid: string) => api(`/api/space-types/${encodeURIComponent(id)}/servers/${gid}`, { method: "POST" });

/** A space of a space type: its web build, sandboxed like a game (no access to Llamble or your
 *  sign-in). When it can't open, it says what's missing; nothing in the server is ever gone. */
export function SpaceTypeView({ channel }: { channel: Channel }) {
  const [d, setD] = useState<any>(null);
  const [err, setErr] = useState("");
  const { busy, run } = useBusy();
  const load = () =>
    api(`/api/channels/${channel.id}/space-type`)
      .then((r) => {
        setErr("");
        // an open space isn't reloaded under the people in it
        setD((was: any) => (was?.ok && r.ok && was.version === r.version ? was : r));
      })
      .catch((e: any) => setErr(e?.message || "This space couldn't open"));
  useEffect(() => {
    load();
    return onEvent((t) => (t === "SPACE_TYPES_UPDATE" || t === "GAMES_UPDATE") && load());
  }, [channel.id]);
  if (err) return <div className="app-frame-msg muted">{err}</div>;
  if (!d) return <div className="app-frame-msg muted">Opening…</div>;
  if (d.ok) {
    // the same context the space type's own test page gives it (kind_flag: "town_square": true)
    const ctx = { space: d.space, guild: d.guild, kind: d.kind, protocol: d.protocol, [d.kind]: true };
    const src = `${session.server}${d.url}?llamble=${encodeURIComponent(JSON.stringify(ctx))}&b=${encodeURIComponent(d.version)}`;
    return <SpaceFrame key={src} src={src} d={d} title={d.space_name || channel.name} />;
  }
  const guild = channel.guild_id!;
  return (
    <div className="app-frame-msg space-type-note">
      <h2>{channel.name}</h2>
      {d.missing === "llamble" ? (
        <p className="muted">This space needs an add-on that isn't on this Llamble anymore. Nothing in the server was deleted. When the add-on is added again, this space works again.</p>
      ) : d.missing === "web" ? (
        <p className="muted">{d.name} has no version for this device yet.</p>
      ) : (
        <>
          <p className="muted">
            {d.name} isn't added to this server{d.missing === "server" ? "" : " yet"}. Nothing in the server was deleted.
          </p>
          {d.can_ask ? (
            <button
              className="btn primary"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  const r = await ask(d.id, guild);
                  toast(r.state === "approved" ? `${d.name} added to this server` : "Asked. An admin of this Llamble approves it.");
                  load();
                })
              }
            >
              Ask to add it
            </button>
          ) : (
            <p className="muted small">Someone who runs this server can ask for it in Server Settings → Space types.</p>
          )}
        </>
      )}
    </div>
  );
}

/** The frame, and for a space type that shows the server live (a town), its link to Llamble
 *  (town.ts): only messages from this frame are taken, as JSON strings, like a game's. */
function SpaceFrame({ src, d, title }: { src: string; d: any; title: string }) {
  const ref = useRef<HTMLIFrameElement>(null);
  useEffect(() => {
    if (d.protocol !== TOWN_PROTOCOL) return;
    const link = openTown(
      { space: d.space, guild: d.guild, version: d.version, capacity: d.capacity, can_manage: d.can_manage, settings: d.settings },
      (m) => ref.current?.contentWindow?.postMessage(JSON.stringify(m), "*"),
      () => ref.current,
    );
    const onMsg = (e: MessageEvent) => {
      if (!ref.current || e.source !== ref.current.contentWindow || typeof e.data !== "string" || e.data.length > 20000) return;
      try {
        link.receive(JSON.parse(e.data));
      } catch {
        /* not ours */
      }
    };
    window.addEventListener("message", onMsg);
    return () => {
      window.removeEventListener("message", onMsg);
      link.close();
    };
  }, [src]);
  return <iframe ref={ref} className="app-frame space-type-frame" src={src} sandbox="allow-scripts" allow="autoplay; fullscreen; gamepad" title={title} />;
}

/** Server Settings → Space types: what one space of a space type shows. Its buildings are the
 *  space type's own (each shows a kind of space); any of the server's spaces can be left out. */
function SpaceSwitches({ channel }: { channel: Channel }) {
  const [d, setD] = useState<any>(null);
  const { busy, run } = useBusy();
  const chans = useStore((s) => s.channels);
  useEffect(() => {
    const load = () => api(`/api/channels/${channel.id}/space-type`).then(setD).catch(() => setD(null));
    load();
    return onEvent((t, e) => (t === "SPACE_SETTINGS_UPDATE" && e.channel === channel.id ? setD((was: any) => (was ? { ...was, settings: { buildings: e.buildings, hidden: e.hidden } } : was)) : t === "SPACE_TYPES_UPDATE" && load()));
  }, [channel.id]);
  if (!d?.ok || !Array.isArray(d.buildings) || !d.buildings.length) return null;
  const st = d.settings || { buildings: {}, hidden: [] };
  const save = (body: any) => run(() => api(`/api/channels/${channel.id}/space-type/settings`, { method: "PUT", body }));
  const shown = new Set<string>(d.buildings.flatMap((b: any) => b.shows || []));
  const spaces = Object.values(chans)
    .filter((c) => c.guild_id === channel.guild_id && shown.has(c.kind))
    .sort((a, b) => a.position - b.position);
  return (
    <div className="space-switches">
      <h3>What {channel.name} shows</h3>
      <p className="muted small">Each building shows one kind of space. Switch a building off to leave that kind out, or hide single spaces below. Changes show right away for everyone in it. Nothing in the server is changed.</p>
      {d.buildings.map((b: any) => (
        <label key={b.id} className="member-trow">
          <span className="grow">
            <b>{b.name}</b>
          </span>
          <Toggle on={st.buildings[b.id] !== false} disabled={busy || !d.can_manage} onChange={(on) => save({ buildings: { [b.id]: on } })} />
        </label>
      ))}
      {!!spaces.length && <h4>Spaces in it</h4>}
      {spaces.map((c) => (
        <label key={c.id} className="member-trow">
          <span className="grow">{c.name}</span>
          <Toggle
            on={!st.hidden.includes(c.id)}
            disabled={busy || !d.can_manage}
            onChange={(on) => save({ hidden: on ? st.hidden.filter((h: string) => h !== c.id) : [...st.hidden, c.id] })}
          />
        </label>
      ))}
    </div>
  );
}

function stateChip(t: SpaceType) {
  const s = t.server?.state;
  if (s === "approved") return <span className="role-chip has">Added</span>;
  if (s === "pending") return <span className="role-chip">Waiting for an admin</span>;
  if (s === "declined") return <span className="role-chip">Declined</span>;
  return null;
}

/** Server Settings → Space types. */
export function ServerSpaceTypes({ guildId }: { guildId: string }) {
  const [d, load] = useSpaceTypes(guildId);
  const { busy, run } = useBusy();
  const chans = useStore((s) => s.channels);
  const mine = Object.values(chans).filter((c) => c.guild_id === guildId && c.kind === "space_type");
  if (!d) return <p className="muted">Loading…</p>;
  return (
    <div>
      <h2>Space types</h2>
      <p className="muted small">
        Add-ons that show this server in their own way, like a town you walk around. Ask for one here; an admin of this Llamble approves it. Then it's in "Add a Space". Taking one off never deletes anything in this server.
      </p>
      {!d.types.length && <p className="muted">No space types on this Llamble yet. The people who manage add-ons here add them from the store.</p>}
      {d.types.map((t) => (
        <div key={t.id} className="member-trow">
          <span className="grow">
            <b>{t.name}</b> <span className="muted small">{t.blurb}</span>
          </span>
          {stateChip(t)}
          {t.server?.can_ask && t.server.state !== "approved" && t.server.state !== "pending" && (
            <button
              className="btn small primary"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  const r = await ask(t.id, guildId);
                  toast(r.state === "approved" ? `${t.name} added to this server` : "Asked. An admin of this Llamble approves it.");
                  load();
                })
              }
            >
              {t.server.state === "declined" ? "Ask again" : "Ask to add"}
            </button>
          )}
          {t.server?.can_ask && (t.server.state === "approved" || t.server.state === "pending") && (
            <button
              className="btn small"
              disabled={busy}
              onClick={() =>
                openModal({
                  kind: "confirm",
                  title: t.server!.state === "pending" ? `Stop asking for ${t.name}?` : `Take ${t.name} off this server?`,
                  body: t.server!.state === "pending" ? "The request is withdrawn." : `Nothing in this server is deleted. ${t.server!.spaces ? "Its space stays, and says what it needs until it's added again." : "It leaves \"Add a Space\"."}`,
                  confirmLabel: t.server!.state === "pending" ? "Stop asking" : "Take off",
                  onConfirm: () =>
                    run(async () => {
                      await api(`/api/space-types/${encodeURIComponent(t.id)}/servers/${guildId}`, { method: "DELETE" });
                      load();
                    }),
                })
              }
            >
              {t.server.state === "pending" ? "Stop asking" : "Take off"}
            </button>
          )}
        </div>
      ))}
      {mine.map((c) => (
        <SpaceSwitches key={c.id} channel={c} />
      ))}
    </div>
  );
}

/** My Settings → Space types on this Llamble (the people who manage games and apps). */
export function SpaceTypesAdmin() {
  const [d, load] = useSpaceTypes();
  const [reqs, setReqs] = useState<any[]>([]);
  const [shop, setShop] = useState<any[] | null>(null);
  const [shopErr, setShopErr] = useState("");
  const { busy, run } = useBusy();
  const loadReqs = () =>
    api("/api/space-types/requests")
      .then((r) => setReqs(r.requests))
      .catch(() => setReqs([]));
  const loadShop = () =>
    api("/api/space-types/store")
      .then((r) => setShop(r.items))
      .catch((e: any) => {
        setShop([]);
        setShopErr(e?.message || "");
      });
  useEffect(() => {
    loadReqs();
    loadShop();
    return onEvent((t) => t === "SPACE_TYPES_UPDATE" && loadReqs());
  }, []);
  const guilds = useStore((s) => s.guilds);
  if (!d) return <p className="muted">Loading…</p>;
  const decide = (r: any, approve: boolean) =>
    run(async () => {
      await api(`/api/space-types/${encodeURIComponent(r.package)}/servers/${r.guild_id}/decide`, { body: { approve } });
      loadReqs();
      load();
    });
  return (
    <div>
      <h2>Space types on this Llamble</h2>
      <p className="muted small">Add-ons that show a server in their own way. A server asks for one, and you approve every install. Removing one never deletes anything in a server.</p>

      {d.approver && reqs.length > 0 && (
        <div style={{ marginBottom: 20 }}>
          <h3>Waiting for you</h3>
          {reqs.map((r) => (
            <div key={r.package + r.guild_id} className="member-trow">
              <span className="grow">
                <b>{r.name}</b> for <b>{guilds[r.guild_id]?.name || r.guild}</b> <span className="muted small">asked by {r.by_name || "someone"}</span>
              </span>
              <button className="btn small primary" disabled={busy} onClick={() => decide(r, true)}>
                Approve
              </button>
              <button className="btn small" disabled={busy} onClick={() => decide(r, false)}>
                Decline
              </button>
            </div>
          ))}
        </div>
      )}

      {!d.types.length && <p className="muted">No space types yet.</p>}
      {d.types.map((t) => (
        <div key={t.id} className="member-trow">
          <span className="grow">
            <b>{t.name}</b> <span className="muted small">{t.version} · {seatsText(t)}</span>
          </span>
          {d.manager && (
            <button
              className="btn small"
              disabled={busy}
              onClick={() =>
                openModal({
                  kind: "confirm",
                  title: `Remove ${t.name} from this Llamble?`,
                  body: `It comes off every server here (${t.seats.used} now). Nothing in those servers is deleted: their ${t.space_name} spaces stay and work again when it's added back.`,
                  danger: true,
                  confirmLabel: "Remove",
                  onConfirm: () =>
                    run(async () => {
                      await api(`/api/space-types/${encodeURIComponent(t.id)}`, { method: "DELETE" });
                      load();
                      loadShop();
                    }),
                })
              }
            >
              Remove
            </button>
          )}
        </div>
      ))}

      <div style={{ marginTop: 24 }}>
        <h2>Add space types</h2>
        {shop === null ? (
          <p className="muted">Loading…</p>
        ) : shopErr ? (
          <p className="muted small">{shopErr}</p>
        ) : !shop.length ? (
          <p className="muted small">No space types in the store yet.</p>
        ) : (
          shop.map((i) => (
            <div key={i.slug} className="member-trow">
              <span className="grow">
                <b>{i.title}</b> <span className="muted small">{i.tagline}</span>
              </span>
              {i.installed ? (
                <span className="role-chip has">Added</span>
              ) : d.manager ? (
                <button
                  className="btn small primary"
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      await api("/api/games/store/install", { body: { slug: i.slug } });
                      toast(`${i.title} added`);
                      load();
                      loadShop();
                    })
                  }
                >
                  Add
                </button>
              ) : null}
            </div>
          ))
        )}
      </div>
    </div>
  );
}
