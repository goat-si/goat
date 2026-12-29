// What a person did with the rows of their cloud sessions: seen, unread, pinned, done, snoozed, put away, renamed. A session is no thread of
// a host, so this is kept on the device. A session without marks here was there before this window first looked, and asks for nothing.
import { cloudThreadKeyParts } from "@goat2/client";

export interface CloudMarks {
  readonly visitedAt?: string | null;
  readonly unread?: boolean;
  readonly pinnedAt?: string | null;
  readonly pinOrderKey?: string | null;
  readonly settledOverride?: "settled" | "active" | null;
  readonly settledAt?: string | null;
  readonly snoozedUntil?: string | null;
  readonly snoozedAt?: string | null;
  readonly title?: string | null;
  /** Put away. A session that works or asks for the person shows again all the same. */
  readonly archivedAt?: string | null;
}
export type CloudMarksByKey = Readonly<Record<string, CloudMarks>>;

const STORAGE = "goat2:cloud:marks:v1";
const FIRST_LOOK = "goat2:cloud:since:v1";
const MAX_KEPT = 500;
const NONE: CloudMarksByKey = {};
const listeners = new Set<() => void>();
let current: CloudMarksByKey = NONE;
let lastRaw: string | null = null;

function decode(raw: string | null): CloudMarksByKey {
  try {
    const stored: unknown = JSON.parse(raw ?? "{}");
    if (typeof stored !== "object" || stored === null || Array.isArray(stored)) return NONE;
    return Object.fromEntries(Object.entries(stored).filter(([key, marks]) => cloudThreadKeyParts(key) !== null && typeof marks === "object" && marks !== null));
  } catch {
    return NONE;
  }
}

export function readCloudMarks(): CloudMarksByKey {
  try {
    const raw = globalThis.localStorage.getItem(STORAGE);
    if (raw !== lastRaw) { current = decode(raw); lastRaw = raw; }
  } catch {
    // Storage can be unavailable (private windows). This window keeps its own.
  }
  return current;
}

export function markCloudSession(key: string, patch: CloudMarks): void {
  const all = readCloudMarks();
  const { [key]: known, ...others } = all;
  // The one marked last is the last one, so the oldest marks go first.
  current = Object.fromEntries([...Object.entries(others).slice(1 - MAX_KEPT), [key, { ...known, ...patch }]]);
  try {
    lastRaw = JSON.stringify(current);
    globalThis.localStorage.setItem(STORAGE, lastRaw);
  } catch {
    lastRaw = null;
  }
  for (const listener of [...listeners]) listener();
}

let since: string | null = null;
/** When this device first listed cloud sessions. What ended before is not news here. */
export function cloudFirstLook(): string {
  if (since !== null) return since;
  since = new Date().toISOString();
  try {
    const kept = globalThis.localStorage.getItem(FIRST_LOOK);
    if (kept !== null && Number.isFinite(Date.parse(kept))) since = kept;
    else globalThis.localStorage.setItem(FIRST_LOOK, since);
  } catch {
    // Storage can be unavailable (private windows). This window keeps its own.
  }
  return since;
}

/** Seen up to now. */
export const visitCloudSession = (key: string, at: string = new Date().toISOString()): void => markCloudSession(key, { visitedAt: at, unread: false });

const onStorage = (event: StorageEvent) => { if (event.key === STORAGE || event.key === null) for (const listener of [...listeners]) listener(); };
export function subscribeCloudMarks(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1) window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) window.removeEventListener("storage", onStorage);
  };
}
