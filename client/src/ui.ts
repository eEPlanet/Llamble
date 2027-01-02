import type React from "react";
import { create } from "zustand";
import type { FileObj, Message } from "./types";

export type ModalSpec =
  | { kind: "createGuild" }
  | { kind: "joinInvite"; code?: string }
  | { kind: "createChannel"; guildId: string; parentId?: string | null; channelKind?: "text" | "voice" | "category" }
  | { kind: "editChannel"; channelId: string }
  | { kind: "invite"; guildId: string }
  /** `log` picks a person or an area on the Staff log tab ("stafflog") */
  | { kind: "serverSettings"; guildId: string; tab?: string; log?: import("./components/StaffLog").LogFilter }
  | { kind: "userSettings"; tab?: string; n?: number; log?: import("./components/StaffLog").LogFilter }
  /** no guildId: on the instance. dutyId: change that one. what/who: picked beforehand */
  | { kind: "giveDuty"; guildId?: string; dutyId?: string; what?: string; who?: string }
  | { kind: "markDuty"; duty: import("./duties").Duty }
  | { kind: "dutyHistory"; id: string }
  | { kind: "staffPerson"; guildId?: string; userId: string }
  | { kind: "confirm"; title: string; body: string; /** a list under the words */ points?: string[]; danger?: boolean; confirmLabel?: string; /** asks for a reason (not needed to go on) */ reason?: boolean; onConfirm: (reason: string) => void | Promise<void> }
  | { kind: "profile"; userId: string; guildId: string | null }
  | { kind: "screenPicker"; mode?: "share" | "record" }
  | { kind: "saveGif"; fileId?: string; url?: string; preview?: string }
  | { kind: "prompt"; title: string; label: string; placeholder?: string; initial?: string; password?: boolean; confirmLabel?: string; onSubmit: (v: string) => void | Promise<void> }
  | { kind: "kidChats"; kidId: string; name: string }
  | { kind: "recoveryCode"; code: string }
  | { kind: "share"; msg: import("./types").Message }
  | { kind: "party"; partyId?: string; with?: string[] }
  | { kind: "newDm" }
  | { kind: "talkAdd" }
  | { kind: "llambleInvite" }
  | { kind: "partyPage"; partyId: string }
  | { kind: "friendsAdd" }
  | { kind: "restrict"; user: import("./types").User; info: import("./components/Restricted").RestrictedInfo | null; done: () => void }
  | { kind: "discover"; guildId?: string }
  | { kind: "report"; userId: string; messageId?: string }
  | { kind: "addAppSpace"; app: string }
  | { kind: "bugReport"; report?: "bug" | "idea" }
  | { kind: "support"; ticket?: number }
  | { kind: "backup"; v: import("./components/Backups").BackupView };

export interface MenuItem {
  label: string;
  onClick?: () => void;
  danger?: boolean;
  disabled?: boolean;
  separator?: boolean;
  render?: () => React.ReactNode;
}

interface Toast {
  id: number;
  text: string;
  kind: "info" | "error";
}

interface UI {
  modals: ModalSpec[];
  menu: { x: number; y: number; items: MenuItem[] } | null;
  /** "Select messages" mode: the channel and the picked message ids */
  selecting: { channelId: string; ids: string[] } | null;
  lightbox: { items: FileObj[]; index: number } | null;
  replyTo: Record<string, Message | undefined>;
  editing: string | null;
  toasts: Toast[];
  collapsed: Record<string, boolean>;
  jumpTo: string | null;
}

export const useUI = create<UI>(() => ({
  modals: [],
  menu: null,
  selecting: null,
  lightbox: null,
  replyTo: {},
  editing: null,
  toasts: [],
  collapsed: JSON.parse(localStorage.getItem("llamble.collapsed") || "{}"),
  jumpTo: null,
}));

export function openModal(m: ModalSpec) {
  useUI.setState((s) => ({ modals: [...s.modals, m] }));
}
export function closeModal() {
  useUI.setState((s) => ({ modals: s.modals.slice(0, -1) }));
}
export function openMenu(e: { clientX: number; clientY: number; preventDefault?: () => void; stopPropagation?: () => void }, items: MenuItem[]) {
  e.preventDefault?.();
  e.stopPropagation?.();
  useUI.setState({ menu: { x: e.clientX, y: e.clientY, items } });
}
export function closeMenu() {
  useUI.setState({ menu: null });
}
let toastId = 0;
export function toast(text: string, kind: "info" | "error" = "info") {
  const id = ++toastId;
  useUI.setState((s) => ({ toasts: [...s.toasts, { id, text, kind }] }));
  setTimeout(() => useUI.setState((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), 4000);
}
export function setReply(channelId: string, m: Message | undefined) {
  useUI.setState((s) => ({ replyTo: { ...s.replyTo, [channelId]: m } }));
}
export function toggleCollapsed(id: string) {
  useUI.setState((s) => {
    const collapsed = { ...s.collapsed, [id]: !s.collapsed[id] };
    localStorage.setItem("llamble.collapsed", JSON.stringify(collapsed));
    return { collapsed };
  });
}
export function copy(text: string, what = "Copied") {
  navigator.clipboard.writeText(text).then(() => toast(`${what} to clipboard`));
}
