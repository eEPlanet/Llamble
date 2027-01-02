// How your lists are arranged (server: talk.rs): Friends → People and Parties, and quick dial.
// Each has its own pins, its own order and a sort for each of its two parts.
import { create } from "zustand";
import { api } from "./api";
import { toast } from "./ui";

export type ListName = "friends" | "parties" | "dial";
export type Sort = "custom" | "name" | "used" | "online";
export interface Prefs {
  /** the pinned ones in your order (for parties, also which ones) */
  pins: string[];
  /** the rest in your order */
  order: string[];
  sort_pins: Sort | null;
  sort_rest: Sort | null;
}
type All = Record<ListName, Prefs>;

const none = (): Prefs => ({ pins: [], order: [], sort_pins: null, sort_rest: null });
export const useLists = create<All>(() => ({ friends: none(), parties: none(), dial: none() }));
export const absorbLists = (v: All) => useLists.setState(v);
export const loadLists = () => api("/api/lists").then(absorbLists).catch(() => {});

export function arrange(list: ListName, change: Partial<Prefs>) {
  useLists.setState({ [list]: { ...useLists.getState()[list], ...change } } as Partial<All>); // stays where you put it
  api(`/api/lists/${list}`, { method: "PUT", body: change })
    .then(absorbLists)
    .catch((e) => (toast(e.message, "error"), loadLists()));
}

export interface Sortable {
  id: string;
  name: string;
  uses: number;
  online: boolean;
}

export function sorted<T extends Sortable>(items: T[], sort: Sort, order: string[]): T[] {
  const byName = (a: T, b: T) => a.name.localeCompare(b.name);
  const at = (x: T) => {
    const i = order.indexOf(x.id);
    return i < 0 ? order.length : i;
  };
  return [...items].sort(
    sort === "name" ? byName : sort === "used" ? (a, b) => b.uses - a.uses || byName(a, b) : sort === "online" ? (a, b) => Number(b.online) - Number(a.online) || byName(a, b) : (a, b) => at(a) - at(b) || byName(a, b),
  );
}

/** `ids` with `id` moved to where `to` is. */
export function moved(ids: string[], id: string, to: string): string[] {
  const next = ids.filter((i) => i !== id);
  next.splice(ids.indexOf(to), 0, id);
  return next;
}
