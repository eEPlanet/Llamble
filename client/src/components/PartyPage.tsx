// A party's page: its picture and name, who's in it, and what you can do with it. The leader
// (whoever made it) changes the picture and name and removes people.
import { useEffect, useRef, useState } from "react";
import { api, upload } from "../api";
import { startCall } from "../calls";
import { useFeature } from "../features";
import { useStore } from "../store";
import { openChat, setDial, useTalkLists } from "../talk";
import { closeModal, toast } from "../ui";
import { Avatar, Icon, PartyAvatar, Toggle } from "./common";
import { deleteParty, leaveParty, partyRemove } from "./Friends";
import { InviteLinkRow, type OpenLink } from "./Modals";
import { useCallsIn } from "./Sidebar";
import { peopleCount } from "./Talk";
import { WalkieButton } from "./Walkie";

export function PartyPage({ partyId, full }: { partyId: string; full?: boolean }) {
  const ch = useStore((s) => s.channels[partyId]);
  const me = useStore((s) => s.me)!;
  const users = useStore((s) => s.users);
  const presences = useStore((s) => s.presences);
  const dial = useTalkLists((t) => t.dial);
  const partiesOn = useFeature("parties");
  const mayCall = useCallsIn(partyId);
  const file = useRef<HTMLInputElement>(null);
  const [name, setName] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [links, setLinks] = useState<OpenLink[]>([]);
  const load = () => api(`/api/parties/${partyId}/invites`).then(setLinks).catch(() => setLinks([]));
  useEffect(() => {
    load();
  }, [partyId, ch?.recipients?.length]);
  // (deleted, or you're no longer in it)
  useEffect(() => {
    if (!ch) full ? useStore.setState({ page: null, mobileMain: false }) : closeModal();
  }, [!ch]);
  if (!ch || !partiesOn) return null;
  const lead = ch.owner_id === me.id;
  const change = async (body: object) => {
    await api(`/api/parties/${partyId}`, { method: "PATCH", body });
  };
  const picture = async (f: File) => {
    setBusy(true);
    try {
      const fo = await upload(f, f.name);
      await change({ icon_file_id: fo.id });
    } catch (e: any) {
      toast(e.message, "error");
    } finally {
      setBusy(false);
    }
  };
  const rename = () =>
    change({ name })
      .then(() => setName(null))
      .catch((e) => toast(e.message, "error"));
  const onDial = !dial?.[partyId]?.off;
  const body = (
    <div className={full ? "friend-card party-page full" : "modal party-page"}>
      {!full && (
        <button className="icon-btn party-close" title="Close" onClick={closeModal}>
          <Icon name="x" size={18} />
        </button>
      )}
      <div className="party-hero">
        <PartyAvatar iconId={ch.icon_file_id} size={112} />
        {lead && (
          <div className="row gap-s">
            <button className="btn small link" disabled={busy} onClick={() => file.current?.click()}>
              {busy ? "Saving…" : "Change picture"}
            </button>
            {ch.icon_file_id && (
              <button className="btn small link" onClick={() => change({ icon_file_id: null }).catch((e) => toast(e.message, "error"))}>
                Remove
              </button>
            )}
            <input ref={file} type="file" accept="image/*" hidden onChange={(e) => (e.target.files?.[0] && void picture(e.target.files[0]), (e.target.value = ""))} />
          </div>
        )}
        {name === null ? (
          <h2>
            {ch.name}
            {lead && (
              <button className="icon-btn" title="Rename party" onClick={() => setName(ch.name)}>
                ✎
              </button>
            )}
          </h2>
        ) : (
          <form className="row gap-s" onSubmit={(e) => (e.preventDefault(), void rename())}>
            <input autoFocus aria-label="Party name" value={name} maxLength={60} onChange={(e) => setName(e.target.value)} />
            <button className="btn primary" disabled={!name.trim()}>
              Save
            </button>
          </form>
        )}
        <div className="muted small">{peopleCount(ch)}</div>
        <div className="party-acts">
          <button className="btn" onClick={() => (closeModal(), openChat(partyId))}>
            <Icon name="chat" size={16} /> Message
          </button>
          <WalkieButton channelId={partyId} name={ch.name} />
          {mayCall && (
            <button className="btn green" onClick={() => (closeModal(), void startCall(partyId))}>
              <Icon name="phone" size={16} /> Call
            </button>
          )}
        </div>
      </div>
      {links.length > 0 && (
        <>
          <div className="dm-section">Invite link for this party</div>
          {links.map((l) => (
            <InviteLinkRow key={l.code} link={l} cancelled={load} />
          ))}
        </>
      )}
      <div className="dm-section">In this party</div>
      {[...(ch.recipients || [])].sort((a, b) => Number(b.id === ch.owner_id) - Number(a.id === ch.owner_id) || a.display_name.localeCompare(b.display_name)).map((r) => {
        const u = { ...r, ...users[r.id] };
        const p = presences[u.id];
        return (
          <div key={u.id} className="member party-member">
            <Avatar user={u} size={32} status />
            <div className="grow">
              <div className="ellipsis">{u.display_name}</div>
              <div className="muted small">{[u.id === ch.owner_id && "Leader", u.id === me.id ? "You" : !p || p === "offline" ? "Offline" : "Online"].filter(Boolean).join(" · ")}</div>
            </div>
            {lead && u.id !== me.id && (
              <button className="btn small link" onClick={() => partyRemove(ch, u.id, u.display_name)}>
                Remove
              </button>
            )}
          </div>
        );
      })}
      <label className="party-dial">
        <span className="grow">
          Show on quick dial
          <span className="muted small">Only changes your list</span>
        </span>
        <Toggle on={onDial} onChange={(on) => void setDial(partyId, { on })} />
      </label>
      <div className="party-end">
        <button className="btn red" onClick={() => leaveParty(ch)}>
          Leave party
        </button>
        {lead && (
          <button className="btn red" onClick={() => deleteParty(ch, links.length)}>
            Delete party
          </button>
        )}
      </div>
    </div>
  );
  return full ? <div className="friend-page">{body}</div> : body;
}
