// Space types: store add-ons that show a server in their own way (Llamble Town Square is the
// first). The server's side is server/src/spaces.rs. Here: what's on this Llamble and where
// each stands on a server, kept fresh when anything changes.
import { useEffect, useState } from "react";
import { api } from "./api";
import { onEvent } from "./store";

export interface SpaceType {
  id: string;
  version: string;
  name: string;
  publisher: string;
  kind: string;
  /** what a space of this type is called ("Town Square") */
  space_name: string;
  blurb?: string | null;
  one_per_server: boolean;
  admin_only_install: boolean;
  free: boolean;
  web: boolean;
  seats: { lent: number | null; used: number };
  /** with a server: where it stands there */
  server?: { state: "pending" | "approved" | "declined" | null; can_ask: boolean; spaces: number };
}

export interface SpaceTypes {
  types: SpaceType[];
  manager: boolean;
  approver: boolean;
}

/** The space types here (and on one server), reloaded when they change. */
export function useSpaceTypes(guildId?: string): [SpaceTypes | null, () => void] {
  const [d, setD] = useState<SpaceTypes | null>(null);
  const load = () => {
    api(`/api/space-types${guildId ? `?guild=${encodeURIComponent(guildId)}` : ""}`)
      .then(setD)
      .catch(() => setD({ types: [], manager: false, approver: false }));
  };
  useEffect(() => {
    load();
    return onEvent((t) => (t === "SPACE_TYPES_UPDATE" || t === "GAMES_UPDATE") && load());
  }, [guildId]);
  return [d, load];
}

/** "2 of 5 server seats used", or nothing for a free one. */
export function seatsText(t: SpaceType): string {
  if (t.free) return "Free";
  if (t.seats.lent === null) return `${t.seats.used} servers · any number`;
  return `${t.seats.used} of ${t.seats.lent} server seats used`;
}
