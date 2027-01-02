import { DutyHistory, GiveDuty, MarkDuty } from "./StaffDuties";
import { StaffPerson } from "./StaffLog";
import { useSpaceTypes } from "../spacetypes";
import { useCanCall, useCanMessage, useFeature } from "../features";
import { AddAppSpace, useSpaceApps } from "./Apps";
import { bannerCss, useProfile } from "./Profile";
import { useShallow } from "zustand/react/shallow";
import { KidChats } from "./Family";
import { RecoveryCodeNotice } from "./Recovery";
import { PartyModal, NewDmModal, FriendsAddModal, PARTY_MAX } from "./Friends";
import { PartyPage } from "./PartyPage";
import { TalkAddModal } from "./Talk";
import { openTalk } from "../walkie";
import { useReach } from "./Walkie";
import { dmWith, openDm } from "../talk";
import { ShareModal } from "./Share";
import { useEffect, useState, useMemo } from "react";
import { api, media, session } from "../api";
import { can, canMakeServers, memberName, roleColor, selectChannel, useStore } from "../store";
import { P } from "../types";
import { useGames } from "../gamehub";
import { closeModal, copy, toast, useUI, type ModalSpec } from "../ui";
import { Avatar, BotTag, Icon, Toggle } from "./common";
import { ScreenPicker } from "./VoiceView";
import { DiscoverModal } from "./Discover";
import { ServerSettings, UserSettings } from "./Settings";
import { useBlocked, REASONS } from "../safety";
import { SafetyLinks } from "./Safety";
import { BugReportModal } from "./BugReport";
import { SupportModal } from "./Help";
import { BackupModal } from "./Backups";
import { InviteKind, RestrictedInvite, RestrictModal, START } from "./Restricted";

export function Modals() {
  const modals = useUI((s) => s.modals);
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.key === "Escape" && useUI.getState().modals.length && !useUI.getState().menu) closeModal();
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, []);
  return (
    <>
      {modals.map((m, i) => (
        <div key={i} className={"modal-backdrop" + (m.kind === "screenPicker" ? " over-call" : "")} onMouseDown={(e) => e.target === e.currentTarget && closeModal()}>
          <ModalBody m={m} />
        </div>
      ))}
    </>
  );
}

function ModalBody({ m }: { m: ModalSpec }) {
  switch (m.kind) {
    case "createGuild":
      return <CreateGuild />;
    case "joinInvite":
      return <JoinInvite code={m.code} />;
    case "createChannel":
      return <CreateChannel guildId={m.guildId} parentId={m.parentId ?? null} kind={m.channelKind} />;
    case "editChannel":
      return <EditChannel channelId={m.channelId} />;
    case "invite":
      return <InviteModal guildId={m.guildId} />;
    case "confirm":
      return <Confirm {...m} />;
    case "profile":
      return <Profile userId={m.userId} guildId={m.guildId} />;
    case "screenPicker":
      return (
        <div className="modal wide">
          <h2>{m.mode === "record" ? "Record your screen or a game" : "Share your screen"}</h2>
          {m.mode === "record" && <p className="muted small">Recorded on your graphics card to an MP4 on this PC (Videos\Llamble). Nothing is sent anywhere; it shows up in My Media → Recordings.</p>}
          <ScreenPicker onClose={closeModal} mode={m.mode} />
        </div>
      );
    case "saveGif":
      return <SaveGif fileId={m.fileId} url={m.url} preview={m.preview} />;
    case "serverSettings":
      return <ServerSettings key={m.guildId + m.tab + JSON.stringify(m.log)} guildId={m.guildId} tab={m.tab} log={m.log} />;
    case "userSettings":
      return <UserSettings key={(m.n ?? "") + (m.tab ?? "") + JSON.stringify(m.log)} tab={m.tab} log={m.log} />;
    case "giveDuty":
      return <GiveDuty guildId={m.guildId} dutyId={m.dutyId} what={m.what} who={m.who} />;
    case "markDuty":
      return <MarkDuty duty={m.duty} />;
    case "dutyHistory":
      return <DutyHistory id={m.id} />;
    case "staffPerson":
      return <StaffPerson guildId={m.guildId} userId={m.userId} />;
    case "prompt":
      return <Prompt {...m} />;
    case "kidChats":
      return <KidChats kidId={m.kidId} name={m.name} />;
    case "recoveryCode":
      return <RecoveryCodeNotice code={m.code} />;
    case "share":
      return <ShareModal msg={m.msg} />;
    case "party":
      return <PartyModal partyId={m.partyId} with={m.with} />;
    case "partyPage":
      return <PartyPage partyId={m.partyId} />;
    case "friendsAdd":
      return <FriendsAddModal />;
    case "talkAdd":
      return <TalkAddModal />;
    case "newDm":
      return <NewDmModal />;
    case "addAppSpace":
      return <AddAppSpace app={m.app} />;
    case "llambleInvite":
      return <LlambleInvite />;
    case "restrict":
      return <RestrictModal user={m.user} info={m.info} done={m.done} />;
    case "discover":
      return <DiscoverModal guildId={m.guildId} />;
    case "report":
      return <ReportModal userId={m.userId} messageId={m.messageId} />;
    case "support":
      return <SupportModal ticket={m.ticket} />;
    case "backup":
      return <BackupModal v={m.v} />;
    case "bugReport":
      return <BugReportModal kind={m.report} />;
  }
}

function useSubmit<T>(fn: () => Promise<T>) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const run = async (e?: React.FormEvent) => {
    e?.preventDefault();
    setBusy(true);
    setError("");
    try {
      await fn();
      closeModal();
    } catch (err: any) {
      setError(err.message);
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run };
}

/** "Start with": what a new server can have from its first minute, each one tap. The first two
 *  are ticked. Games, apps and store add-ons join the list when this Llamble has some. */
const START_KINDS = [
  { kind: "text", emoji: "💬", label: "Chat", name: "general", about: "Messages and files" },
  { kind: "voice", emoji: "🔊", label: "Voice & Video", name: "General", about: "Talk, share screens" },
  { kind: "watch", emoji: "🍿", label: "Watch Party", name: "Watch Party", about: "Watch together" },
  { kind: "stage", emoji: "🎙️", label: "Show", name: "Show", about: "A live audience" },
  { kind: "forum", emoji: "🗂️", label: "Forum", name: "Forum", about: "Posts and replies" },
] as const;

function StartTile({ emoji, label, about, on, set, disabled }: { emoji: string; label: string; about: string; on: boolean; set: (on: boolean) => void; disabled?: boolean }) {
  return (
    <label className={"kind-opt start-tile" + (on ? " on" : "") + (disabled ? " off" : "")}>
      <span className="kind-emoji">{emoji}</span>
      <div>
        <b>{label}</b>
        <div className="muted small">{about}</div>
      </div>
      <input type="checkbox" checked={on} disabled={disabled} onChange={(e) => set(e.target.checked)} />
    </label>
  );
}

/** Which games (or apps), when there's more than one: tap as many as you like. */
function StartChips({ title, items, picked, set }: { title: string; items: { id: string; name: string }[]; picked: string[]; set: (ids: string[]) => void }) {
  return (
    <div className="start-chips" role="group" aria-label={title}>
      <div className="muted small">{title}</div>
      {items.map((i) => {
        const on = picked.includes(i.id);
        return (
          <button type="button" key={i.id} className={"start-chip" + (on ? " on" : "")} aria-pressed={on} onClick={() => set(on ? picked.filter((x) => x !== i.id) : [...picked, i.id])}>
            {i.name}
          </button>
        );
      })}
    </div>
  );
}

function CreateGuild() {
  const me = useStore((s) => s.me);
  const [name, setName] = useState(`${me?.display_name}'s server`);
  const watchOn = useStore((s) => s.config.watch?.on ?? false);
  const voiceOn = useFeature("voice_rooms");
  const showsOn = useFeature("shows");
  const kinds = START_KINDS.filter((k) => (k.kind !== "watch" || watchOn) && (k.kind !== "voice" || voiceOn) && (k.kind !== "stage" || showsOn));
  const [on, setOn] = useState<string[]>(["text", "voice"]);
  const packages = useGames((s) => s.packages);
  const gamesOn = useGames((s) => s.enabled);
  // (someone's own copy of a game isn't on this Llamble, so a server can't have a space of it)
  const games = gamesOn ? packages.filter((p) => !p.own).flatMap((p) => p.games.map((g) => ({ id: `${p.id}/${g.id}`, name: p.games.length > 1 ? `${p.name}: ${g.name}` : p.name }))) : [];
  const [gameIds, setGameIds] = useState<string[]>([]);
  const spaceApps = useSpaceApps();
  const [appIds, setAppIds] = useState<string[]>([]);
  // store add-ons are added to a server one by one, so theirs come right after the server is made
  const [stypes] = useSpaceTypes();
  const addOns = stypes?.types ?? [];
  const [addOnIds, setAddOnIds] = useState<string[]>([]);
  const flip = (list: string[], id: string, v: boolean) => (v ? [...list, id] : list.filter((x) => x !== id));
  const { busy, error, run } = useSubmit(async () => {
    const spaces = [
      ...kinds.filter((k) => on.includes(k.kind)).map((k) => ({ kind: k.kind, name: k.name })),
      ...games.filter((g) => gameIds.includes(g.id)).map((g) => ({ kind: "game", name: g.name, app_id: g.id.split("/")[0], game: g.id.split("/")[1] })),
      ...spaceApps.filter((a) => appIds.includes(a.id)).map((a) => ({ kind: "app", name: a.name, app_id: a.id })),
    ];
    const g = await api("/api/guilds", { body: { name, spaces } });
    const gid: string = g.guild.id;
    const made: { id: string; kind: string }[] = [...g.channels];
    // the server exists now: an add-on that can't come along says why, and the rest goes on
    for (const t of addOns.filter((x) => addOnIds.includes(x.id))) {
      try {
        const r = await api(`/api/space-types/${encodeURIComponent(t.id)}/servers/${gid}`, { method: "POST" });
        if (r.state === "approved") made.push(await api(`/api/guilds/${gid}/channels`, { body: { name: t.space_name, kind: "space_type", app_id: t.id } }));
        else toast(`Asked for ${t.space_name}. Once it's approved, add it with Add a Space.`);
      } catch (e: any) {
        toast(`${t.space_name} wasn't added: ${e.message}`);
      }
    }
    // a server opens on its first chat by itself; without one, on the first space there is to look at
    selectChannel(gid, made.some((c) => c.kind === "text") ? null : made.find((c) => c.kind !== "voice" && c.kind !== "watch")?.id ?? null);
  });
  return (
    <form className="modal" onSubmit={run}>
      <h2>Create a server</h2>
      <p className="muted">A server is where your people, chats and voice rooms live.</p>
      <label>
        Server name
        <input value={name} onChange={(e) => setName(e.target.value)} autoFocus maxLength={100} />
      </label>
      <div className="start-with" role="group" aria-label="Start with">
        <div className="start-title">Start with</div>
        <div className="muted small">Pick as many as you like. You can add, rename or remove them later.</div>
        <div className="start-tiles">
          {kinds.map((k) => (
            <StartTile key={k.kind} emoji={k.emoji} label={k.label} about={k.about} on={on.includes(k.kind)} set={(v) => setOn(flip(on, k.kind, v))} />
          ))}
          {games.length > 0 && <StartTile emoji="🎮" label="Game lobby" about={games.length === 1 ? games[0].name : "A lobby that stays"} on={gameIds.length > 0} set={(v) => setGameIds(v ? [games[0].id] : [])} />}
          {spaceApps.length > 0 && <StartTile emoji="🧩" label="App" about={spaceApps.length === 1 ? spaceApps[0].name : "Shared by everyone"} on={appIds.length > 0} set={(v) => setAppIds(v ? [spaceApps[0].id] : [])} />}
          {addOns.map((t) => {
            const full = t.seats.lent !== null && !t.free && t.seats.used >= t.seats.lent;
            return (
              <StartTile
                key={t.id}
                emoji="🏘️"
                label={t.space_name}
                about={full ? "No server seats left" : stypes?.approver ? t.blurb || "An add-on from the store" : "Needs an admin's OK"}
                disabled={full}
                on={!full && addOnIds.includes(t.id)}
                set={(v) => setAddOnIds(flip(addOnIds, t.id, v))}
              />
            );
          })}
        </div>
        {gameIds.length > 0 && games.length > 1 && <StartChips title="Which games?" items={games} picked={gameIds} set={setGameIds} />}
        {appIds.length > 0 && spaceApps.length > 1 && <StartChips title="Which apps?" items={spaceApps} picked={appIds} set={setAppIds} />}
      </div>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !name.trim()}>
          Create
        </button>
      </div>
    </form>
  );
}

function JoinInvite({ code: initial }: { code?: string }) {
  const [code, setCode] = useState((initial || "").split("@")[0]);
  const [preview, setPreview] = useState<any>(null);
  useEffect(() => {
    const c = /invite\/([^@/?#\s]+)/.exec(code)?.[1] || code.trim();
    if (c.length < 6) return setPreview(null);
    const t = setTimeout(() => api(`/api/invites/${encodeURIComponent(c)}`).then(setPreview).catch(() => setPreview(false)), 300);
    return () => clearTimeout(t);
  }, [code]);
  const { busy, error, run } = useSubmit(async () => {
    const c = /invite\/([^@/?#\s]+)/.exec(code)?.[1] || code.trim();
    const r = await api(`/api/invites/${encodeURIComponent(c)}`, { method: "POST" });
    if (r.pending) {
      toast("A parent needs to OK this server first. They've been asked.");
      closeModal();
      return;
    }
    if (r.guild_id) selectChannel(r.guild_id, null);
  });
  return (
    <form className="modal" onSubmit={run}>
      <h2>Join a server</h2>
      <label>
        Invite code or link
        <input value={code} onChange={(e) => setCode(e.target.value)} autoFocus placeholder="Xk3pQ9aB2z" />
      </label>
      {preview?.guild && (
        <div className="invite-preview">
          <b>{preview.guild.name}</b> · {preview.guild.member_count} member{preview.guild.member_count === 1 ? "" : "s"}
        </div>
      )}
      {preview === false && <div className="form-error">Invalid or expired invite.</div>}
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !preview}>
          Join Server
        </button>
      </div>
    </form>
  );
}

/** Who may come into a space: everyone in the server (public), or chosen people and roles
 *  (private: nobody else sees it in the list). */
type SpaceAccess = { access: "public" | "private"; members: string[]; roles: string[] };
function SpaceAccessPick({ guildId, v, set }: { guildId: string; v: SpaceAccess; set: (v: SpaceAccess) => void }) {
  const roles = useStore((s) => s.roles[guildId]);
  const members = useStore((s) => s.members[guildId]);
  const [q, setQ] = useState("");
  const toggle = (list: string[], id: string, on: boolean) => (on ? [...new Set([...list, id])] : list.filter((x) => x !== id));
  const shown = Object.values(members || {}).filter((m) => !q || memberName(guildId, m.user).toLowerCase().includes(q.toLowerCase())).slice(0, 50);
  return (
    <div className="space-access">
      <label className="check-row">
        <input type="radio" name="space-access" checked={v.access === "public"} onChange={() => set({ ...v, access: "public" })} />
        <span>
          <b>Public</b>
          <div className="muted small">Everyone in this server</div>
        </span>
      </label>
      <label className="check-row">
        <input type="radio" name="space-access" checked={v.access === "private"} onChange={() => set({ ...v, access: "private" })} />
        <span>
          <b>Private</b>
          <div className="muted small">Only the people and roles you pick (and staff who manage spaces). Nobody else sees it.</div>
        </span>
      </label>
      {v.access === "private" && (
        <div className="space-access-pick">
          {(roles || []).filter((r) => r.id !== guildId).length > 0 && (
            <>
              <div className="muted small">Roles</div>
              {(roles || [])
                .filter((r) => r.id !== guildId)
                .map((r) => (
                  <label key={r.id} className="check-row">
                    <input type="checkbox" checked={v.roles.includes(r.id)} onChange={(e) => set({ ...v, roles: toggle(v.roles, r.id, e.target.checked) })} /> {r.name}
                  </label>
                ))}
            </>
          )}
          <div className="muted small">People</div>
          <input value={q} onChange={(e) => setQ(e.target.value)} placeholder="Find someone" />
          {shown.map((m) => (
            <label key={m.user.id} className="check-row">
              <input type="checkbox" checked={v.members.includes(m.user.id)} onChange={(e) => set({ ...v, members: toggle(v.members, m.user.id, e.target.checked) })} /> {memberName(guildId, m.user)}
            </label>
          ))}
        </div>
      )}
    </div>
  );
}

function CreateChannel({ guildId, parentId, kind: initialKind }: { guildId: string; parentId: string | null; kind?: "text" | "voice" | "category" }) {
  const [kind, setKind] = useState<"text" | "voice" | "watch" | "forum" | "stage" | "app" | "game" | "space_type" | "category">(initialKind || "text");
  // space types added to this server (spacetypes.ts); one that's one per server leaves when it's used
  const [stypes] = useSpaceTypes(guildId);
  const spaceTypes = (stypes?.types ?? []).filter((t) => t.server?.state === "approved" && !(t.one_per_server && t.server.spaces > 0));
  const [stId, setStId] = useState("");
  const pickedSt = spaceTypes.find((t) => t.id === stId) ?? spaceTypes[0];
  const spaceApps = useSpaceApps();
  const [appId, setAppId] = useState("");
  // game spaces: a game installed here (the same place every time)
  const games = useGames((s) => s.packages);
  const gamesOn = useGames((s) => s.enabled);
  const gamePkgs = gamesOn ? games.filter((p) => p.games.length) : [];
  const [gameRef, setGameRef] = useState("");
  const pickedGame = gameRef || (gamePkgs[0] ? `${gamePkgs[0].id}/${gamePkgs[0].games[0].id}` : "");
  const [acc, setAcc] = useState<SpaceAccess>({ access: "public", members: [], roles: [] });
  const watchOn = useStore((s) => s.config.watch?.on ?? false);
  const voiceOn = useFeature("voice_rooms");
  const showsOn = useFeature("shows");
  const [name, setName] = useState("");
  // it lands under its type (Chat, Voice & Video, Watch), or in the group it was added from
  const group = useStore((s) => (parentId ? s.channels[parentId] : undefined));
  const pickKind = (k: typeof kind) => setKind(k);
  const { busy, error, run } = useSubmit(async () => {
    const [gpkg, ggame] = pickedGame.split("/");
    const ch = await api(`/api/guilds/${guildId}/channels`, {
      body: {
        name, kind, parent_id: kind === "category" ? null : parentId,
        app_id: kind === "app" ? appId || spaceApps[0]?.id : kind === "game" ? gpkg : kind === "space_type" ? pickedSt?.id : undefined,
        ...(kind === "game" ? { game: ggame } : {}),
        ...(kind !== "category" ? { access: acc.access, members: acc.members, roles: acc.roles } : {}),
      },
    });
    if (ch.kind === "text" || ch.kind === "forum" || ch.kind === "stage" || ch.kind === "app" || ch.kind === "game" || ch.kind === "space_type") selectChannel(guildId, ch.id);
  });
  return (
    <form className="modal" onSubmit={run}>
      <h2>{kind === "category" ? "Make a Group" : group ? `Add a Space to ${group.name}` : "Add a Space"}</h2>
      {kind === "category" && <p className="muted small">A group holds any spaces you move into it (drag them, or right-click → Move to…). Spaces outside groups stay under their type.</p>}
      {kind !== "category" && (
        <div className="kind-pick">
          {(["text", "voice", "watch", "stage", "forum"] as const).filter((k) => (k !== "watch" || watchOn) && (k !== "voice" || voiceOn) && (k !== "stage" || showsOn)).map((k) => (
            <label key={k} className={"kind-opt" + (kind === k ? " on" : "")}>
              <input type="radio" checked={kind === k} onChange={() => pickKind(k)} />
              <span className="kind-emoji">{k === "watch" ? "🍿" : k === "voice" ? "🔊" : k === "forum" ? "🗂️" : k === "stage" ? "🎙️" : "💬"}</span>
              <div>
                <b>{k === "text" ? "Chat" : k === "voice" ? "Voice & Video" : k === "forum" ? "Forum" : k === "stage" ? "Show" : "Watch Party"}</b>
                <div className="muted small">{k === "text" ? "Messages, images, GIFs, files" : k === "voice" ? "Talk, video, and screen share" : k === "forum" ? "Posts with titles and tags; replies that branch; best answers" : k === "stage" ? "A live show: hosts and guests on stage, an audience that raises hands, scheduled shows" : "Watch together: a shared player and queue, with voice and chat"}</div>
              </div>
            </label>
          ))}
          {gamePkgs.length > 0 && (
            <label className={"kind-opt" + (kind === "game" ? " on" : "")}>
              <input type="radio" checked={kind === "game"} onChange={() => pickKind("game")} />
              <span className="kind-emoji">🎮</span>
              <div>
                <b>Game</b>
                <div className="muted small">A game's lobby that stays: the same place every time. The game only runs while people play.</div>
              </div>
            </label>
          )}
          {spaceTypes.length > 0 && (
            <label className={"kind-opt" + (kind === "space_type" ? " on" : "")}>
              <input
                type="radio"
                checked={kind === "space_type"}
                onChange={() => {
                  pickKind("space_type");
                  if (!name) setName(pickedSt?.space_name || "");
                }}
              />
              <span className="kind-emoji">🏘️</span>
              <div>
                <b>{spaceTypes.length === 1 ? spaceTypes[0].space_name : "Add-on space"}</b>
                <div className="muted small">{spaceTypes.length === 1 ? spaceTypes[0].blurb || "An add-on from the store" : "A space type added to this server from the store"}</div>
              </div>
            </label>
          )}
          {spaceApps.length > 0 && (
            <label className={"kind-opt" + (kind === "app" ? " on" : "")}>
              <input type="radio" checked={kind === "app"} onChange={() => pickKind("app")} />
              <span className="kind-emoji">🧩</span>
              <div>
                <b>App</b>
                <div className="muted small">An app everyone in this space shares</div>
              </div>
            </label>
          )}
        </div>
      )}
      {kind === "app" && (
        <label>
          App
          <select value={appId || spaceApps[0]?.id || ""} onChange={(e) => setAppId(e.target.value)}>
            {spaceApps.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {kind === "space_type" && spaceTypes.length > 1 && (
        <label>
          Space type
          <select value={pickedSt?.id || ""} onChange={(e) => setStId(e.target.value)}>
            {spaceTypes.map((t) => (
              <option key={t.id} value={t.id}>
                {t.space_name}
              </option>
            ))}
          </select>
        </label>
      )}
      {kind === "game" && (
        <label>
          Game
          <select value={pickedGame} onChange={(e) => setGameRef(e.target.value)}>
            {gamePkgs.flatMap((p) =>
              p.games.map((g) => (
                <option key={p.id + "/" + g.id} value={p.id + "/" + g.id}>
                  {p.games.length > 1 ? `${p.name}: ${g.name}` : p.name}
                </option>
              )),
            )}
          </select>
        </label>
      )}
      <label>
        Name
        <input value={name} onChange={(e) => setName(kind === "text" ? e.target.value.toLowerCase().replace(/\s+/g, "-") : e.target.value)} autoFocus maxLength={100} placeholder={kind === "text" ? "new-chat" : kind === "voice" ? "Lounge" : kind === "watch" ? "Movie Night" : kind === "forum" ? "Help and questions" : kind === "stage" ? "Friday Night Live" : "Gaming"} />
      </label>
      {kind !== "category" && <SpaceAccessPick guildId={guildId} v={acc} set={setAcc} />}
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !name.trim()}>
          Create
        </button>
      </div>
    </form>
  );
}

function EditChannel({ channelId }: { channelId: string }) {
  const ch = useStore((s) => s.channels[channelId]);
  const [name, setName] = useState(ch?.name || "");
  const [topic, setTopic] = useState(ch?.topic || "");
  const [position, setPosition] = useState(ch?.position ?? 0);
  const [retention, setRetention] = useState<number>(ch?.retention_days ?? 0);
  const manage = !!ch?.guild_id && ch.kind !== "category" && can(ch.guild_id, P.MANAGE_CHANNELS);
  const [acc, setAcc] = useState<SpaceAccess | null>(null);
  useEffect(() => {
    if (manage) api(`/api/channels/${channelId}/access`).then((a) => setAcc({ access: a.access === "private" ? "private" : "public", members: a.members || [], roles: a.roles || [] })).catch(() => {});
  }, [channelId, manage]);
  const { busy, error, run } = useSubmit(async () => {
    await api(`/api/channels/${channelId}`, { method: "PATCH", body: { name, topic, position, retention_days: retention } });
    if (manage && acc) await api(`/api/channels/${channelId}/access`, { method: "PUT", body: acc });
  });
  if (!ch) return null;
  return (
    <form className="modal" onSubmit={run}>
      <h2>{ch.kind === "category" ? "Rename Group" : "Edit Space"}</h2>
      <label>
        Name
        <input value={name} onChange={(e) => setName(e.target.value)} autoFocus />
      </label>
      {ch.kind === "text" && (
        <label>
          Topic
          <textarea value={topic} onChange={(e) => setTopic(e.target.value)} rows={3} maxLength={1024} />
        </label>
      )}
      {ch.kind === "text" && (
        <label>
          Auto-delete messages
          <select value={retention} onChange={(e) => setRetention(Number(e.target.value))}>
            <option value={0}>Never (keep everything)</option>
            <option value={1}>After 1 day</option>
            <option value={7}>After 7 days</option>
            <option value={30}>After 30 days</option>
            <option value={90}>After 90 days</option>
            <option value={365}>After 1 year</option>
          </select>
        </label>
      )}
      <label>
        Position <span className="muted small">(lower shows first)</span>
        <input type="number" value={position} onChange={(e) => setPosition(Number(e.target.value))} />
      </label>
      {manage && acc && ch.guild_id && <SpaceAccessPick guildId={ch.guild_id} v={acc} set={setAcc} />}
      {ch.kind !== "category" && ch.guild_id && (can(ch.guild_id, P.LOCK_SPACES) || can(ch.guild_id, P.MANAGE_CHANNELS)) && (
        <label className="perm-row">
          <span className="grow">
            <b>Locked</b>
            <div className="muted small">Only staff can go in (to clean up, say). People already in a voice or Watch Party room stay. Takes effect right away.</div>
          </span>
          <input
            type="checkbox"
            checked={!!ch.locked}
            onChange={(e) => api(`/api/channels/${ch.id}/lock`, { body: { locked: e.target.checked } }).catch((err) => toast(err.message, "error"))}
          />
        </label>
      )}
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy}>
          Save
        </button>
      </div>
    </form>
  );
}

export function serverAddress() {
  const d = useStore.getState().config.public_domain;
  return d ? `https://${d}` : session.server;
}

/** A normal web link: opens the sign-up page in any browser; also pasteable into the desktop app. */
export function inviteLink(code: string) {
  return `${serverAddress().replace(/\/+$/, "")}/invite/${code}`;
}

function InviteModal({ guildId }: { guildId: string }) {
  const guild = useStore((s) => s.guilds[guildId]);
  const [expires, setExpires] = useState(7 * 86400);
  const [maxUses, setMaxUses] = useState(0);
  const [friend, setFriend] = useState(true);
  const [inv, setInv] = useState<any>(null);
  const [error, setError] = useState("");
  const make = async () => {
    try {
      setInv(await api(`/api/guilds/${guildId}/invites`, { body: { expires_in: expires, max_uses: maxUses, add_friend: friend } }));
    } catch (e: any) {
      setError(e.message);
    }
  };
  useEffect(() => {
    make();
  }, [expires, maxUses, friend]);
  return (
    <div className="modal">
      <h2>Invite people to {guild?.name}</h2>
      <AddAsFriends on={friend} set={setFriend} />
      <InviteSearch guildId={guildId} addFriend={friend} />
      <SendToParty guildId={guildId} />
      <div className="sidebar-sep" />
      <p className="muted small">Not on Llamble yet? Send this link. It opens a sign-up page in any browser (phone, Chromebook, laptop). People with the desktop app can paste it into Register instead.</p>
      {inv && (
        <>
          <label>Invite link</label>
          <div className="copy-row">
            <input readOnly value={inviteLink(inv.code)} onFocus={(e) => e.target.select()} />
            <button className="btn primary" onClick={() => copy(inviteLink(inv.code), "Invite link copied")}>
              Copy
            </button>
          </div>
          <div className="muted small">
            Code <b>{inv.code}</b> · server <b>{serverAddress()}</b>
            {!useStore.getState().config.public_domain && " · this home address only works on your network until Remote Access is on"}
          </div>
        </>
      )}
      <div className="row gap">
        <label className="grow">
          Expire after
          <select value={expires} onChange={(e) => setExpires(Number(e.target.value))}>
            <option value={1800}>30 minutes</option>
            <option value={86400}>1 day</option>
            <option value={7 * 86400}>7 days</option>
            <option value={30 * 86400}>30 days</option>
            <option value={0}>Never</option>
          </select>
        </label>
        <label className="grow">
          Max uses
          <select value={maxUses} onChange={(e) => setMaxUses(Number(e.target.value))}>
            <option value={0}>No limit</option>
            <option value={1}>1 use</option>
            <option value={5}>5 uses</option>
            <option value={10}>10 uses</option>
            <option value={50}>50 uses</option>
          </select>
        </label>
      </div>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button className="btn primary" onClick={closeModal}>
          Done
        </button>
      </div>
    </div>
  );
}

function Prompt(m: Extract<ModalSpec, { kind: "prompt" }>) {
  const [v, setV] = useState(m.initial || "");
  const { busy, error, run } = useSubmit(async () => {
    await m.onSubmit(v);
    closeModal();
  });
  return (
    <form className="modal" onSubmit={run}>
      <h2>{m.title}</h2>
      <label>
        {m.label}
        <input type={m.password ? "password" : "text"} value={v} onChange={(e) => setV(e.target.value)} placeholder={m.placeholder} autoFocus />
      </label>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || !v.trim()}>
          {m.confirmLabel || "OK"}
        </button>
      </div>
    </form>
  );
}

function Confirm(m: Extract<ModalSpec, { kind: "confirm" }>) {
  const [reason, setReason] = useState("");
  const { busy, error, run } = useSubmit(async () => {
    await m.onConfirm(reason.trim());
  });
  return (
    <div className="modal">
      <h2>{m.title}</h2>
      {m.body && <p>{m.body}</p>}
      {m.points && (
        <ul className="confirm-points">
          {m.points.map((x) => (
            <li key={x}>{x}</li>
          ))}
        </ul>
      )}
      {m.reason && (
        <label>
          Reason (if you want)
          <input maxLength={200} value={reason} placeholder="Shown in the staff log" onChange={(e) => setReason(e.target.value)} onKeyDown={(e) => e.key === "Enter" && !busy && run()} autoFocus />
        </label>
      )}
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className={"btn " + (m.danger ? "red" : "primary")} disabled={busy} onClick={() => run()} autoFocus={!m.reason}>
          {m.confirmLabel || "Confirm"}
        </button>
      </div>
    </div>
  );
}

function Profile({ userId, guildId }: { userId: string; guildId: string | null }) {
  const user = useStore((s) => s.users[userId]);
  const member = useStore((s) => (guildId ? s.members[guildId]?.[userId] : undefined));
  const roles = useStore((s) => (guildId ? s.roles[guildId] : undefined)) || [];
  const me = useStore((s) => s.me)!;
  const presence = useStore((s) => s.presences[userId]);
  const game = useStore((s) => s.games[userId]);
  const manageRoles = guildId ? can(guildId, P.MANAGE_ROLES) : false;
  const prof = useProfile(user && !user.is_bot ? userId : null);
  const mayMessage = useCanMessage(userId);
  const mayCall = useCanCall();
  const dmId = useStore((s) => dmWith(userId, s.channels)?.id);
  const reach = useReach(dmId ?? "");
  const walkieOn = useStore((s) => !!s.config.walkie?.on);
  if (!user) return null;
  const toggleRole = (rid: string, has: boolean) =>
    api(`/api/guilds/${guildId}/members/${userId}/roles/${rid}`, { method: has ? "DELETE" : "PUT" }).catch((e) => toast(e.message, "error"));
  const call = async () => {
    try {
      const dm = await api("/api/users/@me/channels", { body: { recipient_id: userId } });
      closeModal();
      selectChannel("@me", dm.id);
      const { startCall } = await import("../calls");
      startCall(dm.id);
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  const message = async () => {
    try {
      const dm = user.is_bot ? await api("/api/bot/dm", { method: "POST" }) : await api("/api/users/@me/channels", { body: { recipient_id: userId } });
      closeModal();
      selectChannel("@me", dm.id);
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  return (
    <div className="modal profile">
      <div className="profile-banner" style={{ background: prof?.banner ? bannerCss(prof.banner) : roleColor(guildId, userId) || bannerCss("") }} />
      <div className="profile-avatar">
        <Avatar user={user} size={88} status />
      </div>
      <div className="profile-body">
        <h2>
          {memberName(guildId, user)} {user.is_bot && <BotTag />}
        </h2>
        <div className="muted">@{user.username}{user.is_admin ? " · server admin" : ""}</div>
        <div className="muted small">{user.is_bot ? "AI assistant (llama.cpp)" : presence && presence !== "offline" ? presence : "offline"}</div>
        {prof?.bio && <div className="profile-bio">{prof.bio}</div>}
        {game && presence && presence !== "offline" && (
          <div className="playing" style={{ marginTop: 6 }}>
            🎮 Playing <b>{game}</b>
          </div>
        )}
        {member && (
          <>
            <div className="profile-section">Member since</div>
            <div>{new Date(member.joined_at).toLocaleDateString()}</div>
            <div className="profile-section">Roles</div>
            <div className="role-chips">
              {roles
                .filter((r) => r.id !== guildId && (member.roles.includes(r.id) || manageRoles))
                .map((r) => {
                  const has = member.roles.includes(r.id);
                  return (
                    <button key={r.id} className={"role-chip" + (has ? " has" : "")} disabled={!manageRoles} onClick={() => toggleRole(r.id, has)}>
                      <span className="role-dot" style={{ background: r.color ? "#" + r.color.toString(16).padStart(6, "0") : "#99aab5" }} />
                      {r.name}
                      {manageRoles && <span className="muted">{has ? " ✕" : " +"}</span>}
                    </button>
                  );
                })}
              {!member.roles.length && !manageRoles && <span className="muted small">No roles</span>}
            </div>
          </>
        )}
        {userId !== me.id && (
          <div className="profile-actions">
            {mayMessage && (
            <button className="btn primary wide" onClick={message}>
              <Icon name="chat" size={18} /> Message
            </button>
            )}
            {!user.is_bot && walkieOn && mayMessage && (!dmId || reach) && (
              <button
                className="btn wide"
                onClick={async () => {
                  const id = await openDm(userId);
                  if (id) (closeModal(), openTalk(id));
                }}
              >
                <Icon name="walkie" size={18} /> Walkie
              </button>
            )}
            {!user.is_bot && mayCall && (
              <button className="btn green wide" onClick={call}>
                <Icon name="phone" size={18} /> Call
              </button>
            )}
          </div>
        )}
        {userId !== me.id && !user.is_bot && <SafetyLinks userId={userId} name={user.display_name} before={closeModal} />}
      </div>
    </div>
  );
}

/** Report a message or a person to the people who run this Llamble. */
function ReportModal({ userId, messageId }: { userId: string; messageId?: string }) {
  const user = useStore((s) => s.users[userId]);
  const blocked = useBlocked(userId);
  const [reason, setReason] = useState("");
  const [note, setNote] = useState("");
  const [alsoBlock, setAlsoBlock] = useState(false);
  const [done, setDone] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const name = user?.display_name || "this person";
  const send = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      await api("/api/reports", { body: messageId ? { message_id: messageId, reason, note } : { user_id: userId, reason, note } });
      if (alsoBlock && !blocked) {
        await api(`/api/blocks/${userId}`, { method: "PUT" });
        useStore.setState((s) => ({ blocked: s.blocked.includes(userId) ? s.blocked : [...s.blocked, userId] }));
      }
      setDone(true);
    } catch (err: any) {
      setError(err.message);
    } finally {
      setBusy(false);
    }
  };
  if (done)
    return (
      <div className="modal">
        <h2>Thanks for telling us</h2>
        <p className="muted">
          Your report went to the people who run this Llamble{messageId ? ", and the server's owner" : ""}, with a copy of {messageId ? "the message" : "who it's about"}. They can remove the message or the person. {name} isn't told who reported them.
        </p>
        <div className="modal-foot">
          <button className="btn primary" onClick={closeModal}>
            Done
          </button>
        </div>
      </div>
    );
  return (
    <form className="modal" onSubmit={send}>
      <h2>{messageId ? "Report message" : `Report ${name}`}</h2>
      <p className="muted small">Goes to the people who run this Llamble{messageId ? " and this server's owner" : ""}. {name} isn't told who reported them.</p>
      <div className="report-reasons">
        {REASONS.map(([k, label]) => (
          <label key={k} className="radio-row">
            <input type="radio" name="reason" checked={reason === k} onChange={() => setReason(k)} /> {label}
          </label>
        ))}
      </div>
      <label>
        Anything else? <span className="muted small">(optional)</span>
        <textarea value={note} onChange={(e) => setNote(e.target.value)} maxLength={1000} rows={3} />
      </label>
      {!blocked && (
        <label className="radio-row">
          <input type="checkbox" checked={alsoBlock} onChange={(e) => setAlsoBlock(e.target.checked)} /> Also block {name}
        </label>
      )}
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn danger" disabled={busy || !reason}>
          {busy ? "Sending…" : "Report"}
        </button>
      </div>
    </form>
  );
}

function SaveGif({ fileId, url: initialUrl, preview }: { fileId?: string; url?: string; preview?: string }) {
  const [url, setUrl] = useState(initialUrl || "");
  const [title, setTitle] = useState("");
  const [tags, setTags] = useState("");
  const { busy, error, run } = useSubmit(async () => {
    const r = await api("/api/gifs", { body: fileId ? { file_id: fileId, title, tags } : { url, title, tags } });
    toast(r.existing ? "Already in the library — added to your favorites" : "Saved to the GIF library");
  });
  return (
    <form className="modal" onSubmit={run}>
      <h2>Save GIF to library</h2>
      <p className="muted small">The GIF is stored on your server so everyone can search it. Nothing is fetched from GIF sites when people use it.</p>
      {preview && (preview.includes(".mp4") || preview.includes("video") ? <video className="gif-preview" src={media(preview)} autoPlay loop muted /> : <img className="gif-preview" src={media(preview)} alt="" />)}
      {!fileId && (
        <label>
          GIF link (Tenor/Giphy page or direct .gif/.mp4)
          <input value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://…" autoFocus />
        </label>
      )}
      <label>
        Title
        <input value={title} onChange={(e) => setTitle(e.target.value)} autoFocus={!!fileId} placeholder="victory dance" />
      </label>
      <label>
        Tags <span className="muted small">(comma or space separated)</span>
        <input value={tags} onChange={(e) => setTags(e.target.value)} placeholder="happy, dance, win" />
      </label>
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button className="btn primary" disabled={busy || (!fileId && !url)}>
          {busy ? "Saving…" : "Save"}
        </button>
      </div>
    </form>
  );
}

/** Invite a whole party: posts the invite in the party's chat. */
/** Search people on this instance and send each an invite card in your DM with them. */
/** The "Add as friends" box on invites (checked by default). */
function AddAsFriends({ on, set }: { on: boolean; set: (v: boolean) => void }) {
  if (useStore.getState().me?.is_kid) return null;
  return (
    <label className="check-row">
      <input type="checkbox" checked={on} onChange={(e) => set(e.target.checked)} />
      <span>
        Add as friends <span className="muted small">· whoever joins from this invite becomes your friend</span>
      </span>
    </label>
  );
}

/** A one-time link to join this Llamble (no server). */
function LlambleInvite() {
  const admin = useStore((s) => !!s.me?.is_admin);
  const [restricted, setRestricted] = useState(false);
  const kind = admin && <InviteKind restricted={restricted} set={setRestricted} />;
  return restricted ? <RestrictedInvite kind={kind} link={inviteLink} /> : <FullInvite kind={kind} />;
}

/** A link someone's waiting on: what it makes them part of, and cancelling it. */
export function InviteLinkRow({ link, cancelled }: { link: OpenLink; cancelled: () => void }) {
  const left = link.max_uses - link.uses;
  const what = [link.party && `the party ${link.party}`, link.server && `the server ${link.server}`].filter(Boolean).join(" and ");
  return (
    <div className="link-card">
      <div>
        <b>{left === 1 ? "Works for 1 more person" : `Works for ${left} more people`}</b>
        {link.restricted && <span className="muted small"> · restricted</span>}
      </div>
      <div className="muted small">
        {what ? `Comes with ${what}. ` : ""}
        {link.uses} joined.{link.expires_at ? ` Runs out ${new Date(link.expires_at).toLocaleDateString(undefined, { month: "short", day: "numeric" })}.` : ""}
      </div>
      <div className="row gap-s">
        <button type="button" className="btn small" onClick={() => copy(inviteLink(link.code), "Invite link copied")}>
          Copy link
        </button>
        <button
          type="button"
          className="btn small red"
          onClick={() =>
            api(`/api/invites/${link.code}`, { method: "DELETE" })
              .then(() => (toast("Link cancelled"), cancelled()))
              .catch((e) => toast(e.message, "error"))
          }
        >
          Cancel link
        </button>
      </div>
    </div>
  );
}

export interface OpenLink {
  code: string;
  uses: number;
  max_uses: number;
  expires_at: number | null;
  restricted: boolean;
  party_id: string | null;
  party: string | null;
  server: string | null;
}

function FullInvite({ kind }: { kind: React.ReactNode }) {
  const me = useStore((s) => s.me)!;
  const limited = useStore((s) => !!s.limits);
  const partiesOn = useFeature("parties");
  const watchOn = useStore((s) => s.config.watch?.on ?? false);
  const serversOk = useStore((s) => canMakeServers(s));
  // an admin's link can fill a party; others have 10 people waiting at most
  const most = me.is_admin ? PARTY_MAX - 1 : 10;
  const [people, setPeople] = useState(1);
  const [friend, setFriend] = useState(true);
  const [party, setParty] = useState<string | null>(null);
  const [server, setServer] = useState<{ name: string; on: string[] } | null>(null);
  const [made, setMade] = useState<any>(null);
  const [links, setLinks] = useState<OpenLink[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const load = () => api("/api/invites/llamble").then(setLinks).catch(() => {});
  useEffect(() => {
    load();
  }, [made]);
  const make = async () => {
    setBusy(true);
    setError("");
    try {
      const spaces = START.filter((s) => server?.on.includes(s.kind)).map(({ kind, name }) => ({ kind, name }));
      setMade(await api("/api/invites/llamble", { body: { add_friend: friend, people, party: party ?? undefined, server: server ? { name: server.name, spaces } : undefined } }));
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  if (made)
    return (
      <div className="modal limits">
        <h2>Your invite link is ready</h2>
        <p className="muted small">{made.max_uses > 1 ? `It works for ${made.max_uses} people` : "It works once"}, and runs out in 7 days. It's for people who don't have an account here yet.</p>
        <label>Invite link</label>
        <div className="copy-row">
          <input readOnly aria-label="Invite link" value={inviteLink(made.code)} onFocus={(e) => e.target.select()} />
          <button className="btn primary" onClick={() => copy(inviteLink(made.code), "Invite link copied")}>
            Copy
          </button>
        </div>
        <div className="muted small">
          Code <b>{made.code}</b>
          {!useStore.getState().config.public_domain && " · this home address only works on your network until Remote Access is on"}
        </div>
        {(made.made.server || made.made.party) && <p className="small">Made for them: {[made.made.server && `the server ${made.made.server.name}`, made.made.party && `the party ${made.made.party.name}`].filter(Boolean).join(" and ")}.</p>}
        <div className="modal-foot">
          <button className="btn primary" onClick={closeModal}>
            Done
          </button>
        </div>
      </div>
    );
  return (
    <div className="modal limits">
      <h2>Invite someone to Llamble</h2>
      {kind}
      <div className="rs-head">How many people</div>
      <div className="rs-sum">
        <span>{people > 1 ? `One link that works for ${people} people` : "One link that works once"}</span>
        <span className="rs-count">
          <button type="button" className="btn small" aria-label="Fewer people" disabled={people <= 1} onClick={() => setPeople(people - 1)}>
            −
          </button>
          <b>{people}</b>
          <button type="button" className="btn small" aria-label="More people" disabled={people >= most} onClick={() => setPeople(people + 1)}>
            +
          </button>
        </span>
      </div>
      <div className="rs-head">For them</div>
      <div className="rs-group">
        {partiesOn && !limited && (
          <div className="for-them">
            <div className="row gap-s">
              <div className="grow">
                <b>Make a party for them</b>
                <div className="muted small">You and everyone who uses this link</div>
              </div>
              <Toggle on={party !== null} onChange={(v) => setParty(v ? "" : null)} />
            </div>
            {party !== null && <input autoFocus value={party} maxLength={60} placeholder="Name of the party" aria-label="Name of the party" onChange={(e) => setParty(e.target.value)} />}
          </div>
        )}
        {serversOk && !limited && (
          <div className="for-them">
            <div className="row gap-s">
              <div className="grow">
                <b>Make a new server for them</b>
                <div className="muted small">You own it. They join it with this link</div>
              </div>
              <Toggle on={!!server} onChange={(v) => setServer(v ? { name: "", on: ["text", "voice"] } : null)} />
            </div>
            {server && (
              <>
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
              </>
            )}
          </div>
        )}
        <AddAsFriends on={friend} set={setFriend} />
      </div>
      {links.length > 0 && (
        <details className="open-links">
          <summary>Your links still out ({links.length})</summary>
          {links.map((l) => (
            <InviteLinkRow key={l.code} link={l} cancelled={load} />
          ))}
        </details>
      )}
      {error && <div className="form-error">{error}</div>}
      <div className="modal-foot">
        <button type="button" className="btn link" onClick={closeModal}>
          Cancel
        </button>
        <button type="button" className="btn primary" disabled={busy || (party !== null && !party.trim()) || (!!server && !server.name.trim())} onClick={make}>
          {busy ? "Making…" : "Make invite link"}
        </button>
      </div>
    </div>
  );
}

function InviteSearch({ guildId, addFriend }: { guildId: string; addFriend?: boolean }) {
  const [q, setQ] = useState("");
  const [found, setFound] = useState<any[]>([]);
  const [scope, setScope] = useState("connections");
  const [sent, setSent] = useState<string[]>([]);
  const [busy, setBusy] = useState("");
  useEffect(() => {
    const t = setTimeout(() => {
      api(`/api/guilds/${guildId}/invite-search?q=${encodeURIComponent(q.trim())}`)
        .then((r) => {
          setFound(r.people);
          setScope(r.scope);
        })
        .catch(() => setFound([]));
    }, 200);
    return () => clearTimeout(t);
  }, [q, guildId]);
  const invite = async (uid: string) => {
    setBusy(uid);
    try {
      const r = await api(`/api/guilds/${guildId}/invite-people`, { body: { user_ids: [uid], add_friend: !!addFriend } });
      if (r.sent.length) setSent((x) => [...x, uid]);
      else toast(r.skipped[0]?.why || "They can't be invited", "error");
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy("");
    }
  };
  return (
    <div className="invite-search">
      <label>
        Find people on this Llamble
        <input value={q} onChange={(e) => setQ(e.target.value)} placeholder="Name or username" autoFocus />
      </label>
      <div className="muted small">{scope === "everyone" ? "Everyone on this Llamble." : "Your friends and people who share a server with you."} The invite goes to your chat with them.</div>
      <div className="invite-results">
        {found.map((u) => (
          <div key={u.id} className="invite-result">
            <Avatar user={u} size={32} />
            <span className="grow ellipsis">
              <b>{u.display_name}</b> <span className="muted small">@{u.username}</span>
              {u.your_kid && <span className="muted small"> · your kid</span>}
            </span>
            {u.member ? (
              <span className="muted small">Already in</span>
            ) : sent.includes(u.id) ? (
              <span className="muted small">Invited ✓</span>
            ) : (
              <button className="btn small primary" disabled={busy === u.id} onClick={() => invite(u.id)}>
                Invite
              </button>
            )}
          </div>
        ))}
        {!found.length && q.trim() && <div className="muted small">Nobody found.</div>}
      </div>
    </div>
  );
}

/** Invite a whole party: one card in the party's chat that shows who has joined. */
function SendToParty({ guildId }: { guildId: string }) {
  const channels = useStore((s) => s.channels);
  const parties = useMemo(() => Object.values(channels).filter((c) => c.kind === "party" && !(c as any).unsaved), [channels]);
  const [sent, setSent] = useState<string[]>([]);
  if (!parties.length) return null;
  return (
    <div className="row gap" style={{ flexWrap: "wrap", marginTop: 8 }}>
      <span className="muted small">Invite a party:</span>
      {parties.map((p) => (
        <button
          key={p.id}
          className="btn small"
          disabled={sent.includes(p.id)}
          onClick={() =>
            api(`/api/guilds/${guildId}/invite-party`, { body: { party_id: p.id } })
              .then(() => setSent((x) => [...x, p.id]))
              .catch((e) => toast(e.message, "error"))
          }
        >
          {sent.includes(p.id) ? `Sent to ${p.name}` : p.name}
        </button>
      ))}
    </div>
  );
}
