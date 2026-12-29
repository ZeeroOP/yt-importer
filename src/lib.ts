import { invoke } from "@tauri-apps/api/core";

export type Quality = "1080p60" | "720p60" | "480p";
export type Status = "waiting" | "downloading" | "ready" | "uploading" | "done" | "failed";

export interface Item {
  id: string;
  title: string;
  duration: number | null;
  quality: Quality;
  status: Status;
  label: string;
  size: number;
  error: { kind: string; message: string; detail: string } | null;
}

export type Hold =
  | { kind: "slow_down"; until: number }
  | { kind: "disk_full"; need: number }
  | { kind: "storage_full" | "plan_needed" | "signed_out" | "offline" };

export interface Account {
  username: string;
  tier: string;
  storage_used_bytes: number;
  storage_limit_bytes: number;
}

export interface Snapshot {
  items: Item[];
  paused: boolean;
  hold: Hold | null;
  account: Account | null;
  signed_in: boolean;
}

export type UpdateStatus = { kind: "none" } | { kind: "installing"; percent: number } | { kind: "ready"; version: string };

export interface Start {
  state: Snapshot;
  site: string;
  app_version: string;
  downloader_version: string;
  update: UpdateStatus;
}

export interface Video {
  id: string;
  title: string;
  channel: string;
  duration: number | null;
  blocked: string | null;
}

export interface Found {
  title: string | null;
  videos: Video[];
  problems: { link: string; message: string }[];
  playlists: string[];
  imported: string[];
  /** A channel only shows its public videos. */
  channel: boolean;
}

export interface Progress {
  id: string;
  done: number;
  total: number;
  speed: number | null;
}

export const api = {
  start: () => invoke<Start>("start"),
  state: () => invoke<Snapshot>("state"),
  connect: () => invoke<boolean>("connect"),
  cancelConnect: () => invoke("cancel_connect"),
  connectWithKey: (key: string) => invoke("connect_with_key", { key }),
  disconnect: () => invoke("disconnect"),
  lookUp: (text: string, playlists: string[] = []) => invoke<Found>("look_up", { text, playlists }),
  add: (videos: Video[], quality: Quality) => invoke("add", { videos, quality }),
  countLinks: (text: string) => invoke<{ videos: number; lists: number }>("count_links", { text }),
  openStudio: () => invoke("open_studio"),
  pause: () => invoke("pause"),
  resume: () => invoke("resume"),
  retry: (id?: string) => invoke("retry", { id }),
  remove: (id: string) => invoke("remove", { id }),
  clearFinished: () => invoke("clear_finished"),
  openSite: (path: string) => invoke("open_site", { path }),
  installUpdate: () => invoke("install_update"),
  hide: () => invoke("hide"),
  quit: () => invoke("quit"),
};

export const QUALITIES: { value: Quality; name: string; mbit: number }[] = [
  { value: "1080p60", name: "Best for streaming (1080p, 60 fps)", mbit: 4 },
  { value: "720p60", name: "Smaller files (720p, 60 fps)", mbit: 2.2 },
  { value: "480p", name: "Smallest files (480p)", mbit: 1 },
];

/** Decimal units, like the website: 1 GB = 10^9 bytes. */
export function bytes(n: number): string {
  const units = ["KB", "MB", "GB", "TB"];
  let value = n / 1000;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit++;
  }
  return `${value >= 100 || unit === 0 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

export function time(seconds: number): string {
  const s = Math.round(seconds);
  const two = (n: number) => String(n).padStart(2, "0");
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

export const videos = (n: number) => `${n} video${n === 1 ? "" : "s"}`;
export const message = (e: unknown) => (typeof e === "string" ? e : e instanceof Error ? e.message : "Something went wrong. Please try again.");
