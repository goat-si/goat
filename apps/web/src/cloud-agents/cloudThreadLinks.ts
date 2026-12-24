// Which cloud session a thread's work went to. The contract has no field for it, so the link is kept on this device. It is small on
// purpose: every thread's timeline reads it.
import { useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";

export interface CloudThreadLink { readonly thread: string; readonly session: string; readonly machine: MachineRef | null; readonly provider: string; readonly at: string }

const STORAGE = "goat2:cloud:thread-links:v1";
const MAX_LINKS = 200;
let links: ReadonlyArray<CloudThreadLink> | null = null;
const listeners = new Set<() => void>();

const isLink = (value: unknown): value is CloudThreadLink => {
  const link = value as Partial<CloudThreadLink> | null;
  return typeof link === "object" && link !== null && typeof link.thread === "string" && typeof link.session === "string" && typeof link.provider === "string" && typeof link.at === "string";
};

function read(): ReadonlyArray<CloudThreadLink> {
  if (links) return links;
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(STORAGE) ?? "[]");
    links = Array.isArray(stored) ? stored.filter(isLink) : [];
  } catch {
    links = [];
  }
  return links;
}

export function linkCloudThread(link: CloudThreadLink): void {
  links = [...read().filter((known) => known.thread !== link.thread), link].slice(-MAX_LINKS);
  try {
    window.localStorage.setItem(STORAGE, JSON.stringify(links));
  } catch {
    // Storage can be unavailable (private windows). The link holds until the next reload.
  }
  for (const listener of [...listeners]) listener();
}

/** The thread's last handoff, or null. One object while it does not change. */
export function useCloudThreadLink(thread: string): CloudThreadLink | null {
  return useSyncExternalStore(
    (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    () => read().find((link) => link.thread === thread) ?? null,
    () => null,
  );
}
