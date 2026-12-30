/** Restricted members: what an instance admin lets an account do (server: restrict.rs, which
 *  enforces every one of these). The app reads its own limits to leave out what's off. */
import { useStore } from "./store";
import { featureOn, type Features } from "./features";

export interface Limits {
  set: string;
  text: "off" | "read" | "write";
  links: boolean;
  react: boolean;
  voice_messages: boolean;
  walkie: "off" | "listen" | "talk";
  voice: "off" | "listen" | "talk";
  camera: boolean;
  screen: boolean;
  soundboard: boolean;
  upload: boolean;
  storage_mb: number;
  picture: boolean;
  record: boolean;
  open_files: boolean;
  /** server id: the spaces they can see in it (null = all) */
  servers: Record<string, string[] | null>;
  create_servers: boolean;
  find_servers: boolean;
  history: boolean;
  dms: "none" | "these" | "servers";
  dm_people: string[];
  parties: "none" | "these" | "any";
  party_ids: string[];
  see_people: "places" | "everyone";
  friends: boolean;
  make_parties: boolean;
  invite: boolean;
  games: boolean;
  host_lobbies: boolean;
  watch: "off" | "watch" | "add";
  apps: boolean;
  ai: boolean;
  only_here: boolean;
}

/** The switches that are simply on or off. */
export type LimitSwitch = { [K in keyof Limits]: Limits[K] extends boolean ? K : never }[keyof Limits];

/** The switches the whole instance has too (features.ts): off there is off for everyone. */
const WHOLE: Partial<Record<LimitSwitch, keyof Features>> = { camera: "cameras", screen: "screens", apps: "apps", make_parties: "parties" };

/** Is this open to me? Full members: always, unless it's turned off for the whole instance. */
export function useAllowed(k: LimitSwitch): boolean {
  return useStore((s) => (!s.limits || !!s.limits[k]) && (!WHOLE[k] || featureOn(WHOLE[k]!, s)));
}

const LINK =
  /[a-z][a-z0-9+.-]*:\/\/|\bwww\.[a-z0-9]|\b(mailto|magnet|tel|data|javascript):\S|\b[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,24}(:\d+)?\/\S*|\b[a-z0-9-]+\.(com|net|org|edu|gov|io|co|gg|tv|me|ly|app|dev|xyz|info|biz|link|site|online|shop|store|live|club|top|ru|uk|de|fr|cn|jp|ca|au|eu|us|in|it|nl|to|cc|ws|be|ai|gle|page|tk|ml|cf|ga)\b/i;

/** Looks like it holds a web link (a hint while typing; the server has the last word). */
export const looksLikeLink = (text: string) => LINK.test(text);

const WORDS: [string, (l: Limits) => boolean][] = [
  ["text chat", (l) => l.text !== "off"],
  ["voice", (l) => l.voice !== "off"],
  ["uploads", (l) => l.upload],
  ["links", (l) => l.links],
  ["creating servers", (l) => l.create_servers],
  ["inviting people", (l) => l.invite],
  ["screen sharing", (l) => l.screen],
  ["friend requests", (l) => l.friends],
  ["games", (l) => l.games],
  ["Watch Parties", (l) => l.watch !== "off"],
  ["apps", (l) => l.apps],
  ["AI", (l) => l.ai],
];

/** "Off: voice, uploads, links and more" */
export function offLine(l: Limits): string {
  const off = WORDS.filter(([, on]) => !on(l)).map(([w]) => w);
  if (!off.length) return "Everything on this list is on";
  return "Off: " + (off.length > 5 ? off.slice(0, 5).join(", ") + " and more" : off.join(", "));
}
