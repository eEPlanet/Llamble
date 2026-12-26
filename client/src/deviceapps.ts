// Your own apps that run on your device (no server part): the store says which you own, their
// screens load from the store on a link for you only, and what they save stays here (saves.ts).
import { create } from "zustand";
import { api } from "./api";
import { rememberAccount } from "./saves";
import { useStore } from "./store";

export type DeviceApp = { slug: string; title: string; tagline?: string; package: string; version: string; cover?: string | null };

export const useDeviceApps = create<{ loaded: boolean; apps: DeviceApp[] }>(() => ({ loaded: false, apps: [] }));

export async function loadDeviceApps() {
  try {
    const r = await api<{ apps: DeviceApp[]; account?: string | null }>("/api/own/apps");
    rememberAccount(r.account);
    useDeviceApps.setState({ loaded: true, apps: r.apps });
  } catch {
    useDeviceApps.setState({ loaded: true });
  }
}

export type DeviceAppLink = { url: string; package: string; version: string; name: string; permissions: string[] };
export const deviceAppLink = (slug: string) => api<DeviceAppLink>("/api/own/apps/open", { body: { slug } });

const PRE = "@device:";
export const isDeviceAppView = (g: string) => g.startsWith(PRE);
export const deviceAppOf = (g: string) => g.slice(PRE.length);
export function openDeviceApp(slug: string) {
  useStore.setState({ selectedGuild: PRE + slug, mobileMain: true });
}
