import { useSyncExternalStoreWhileVisible } from "../../lib/useSyncExternalStoreWhileVisible";
import { defaultHotShellKvStore } from "../../persistence/hot-shell-store";

// The bots the person pinned on the Bots tab, per computer, on this device. Null for a computer means the person has
// not chosen yet (the tab shows its default pins); an empty list means they unpinned every member and stays empty.
// A change takes effect at once; if storing fails it lasts for this session only.
const storageKey = "goat.bots-pinned.v1";
const MAX_COMPUTERS = 64;

type PinnedByComputer = Readonly<Record<string, ReadonlyArray<string>>>;

let pinned: PinnedByComputer | null = null;
const listeners = new Set<() => void>();

function parse(raw: string | null): PinnedByComputer {
  if (raw === null) return {};
  const value: unknown = JSON.parse(raw);
  if (typeof value !== "object" || value === null || Array.isArray(value)) return {};
  const out: Record<string, ReadonlyArray<string>> = {};
  for (const [computer, ids] of Object.entries(value)) {
    if (Array.isArray(ids)) out[computer] = ids.filter((id): id is string => typeof id === "string");
  }
  return out;
}

function read(): PinnedByComputer {
  if (pinned !== null) return pinned;
  let stored: PinnedByComputer = {};
  try {
    stored = parse(defaultHotShellKvStore.getStringSync(storageKey));
  } catch {
    // Unreadable storage reads as no choice made yet.
  }
  pinned = stored;
  return pinned;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** The bot ids pinned on this computer, in pin order; null until the person pins or unpins one there. */
export function useMobileBotPinnedIds(computer: string): ReadonlyArray<string> | null {
  const all = useSyncExternalStoreWhileVisible(subscribe, read);
  return all[computer] ?? null;
}

/** Records the person's pins for this computer, an empty list included. */
export function setMobileBotPinnedIds(computer: string, ids: ReadonlyArray<string>): void {
  const { [computer]: _previous, ...others } = read();
  // Newest choice last; the oldest computers drop off past the cap.
  const entries = [...Object.entries(others), [computer, [...ids]] as const].slice(-MAX_COMPUTERS);
  pinned = Object.fromEntries(entries);
  for (const listener of listeners) listener();
  try {
    defaultHotShellKvStore.setStringSync(storageKey, JSON.stringify(pinned));
  } catch {
    // Pinned for this session only.
  }
}

/** Forgets what was read, so the next read comes from storage again, as after a restart. */
export function forgetMobileBotPinnedRead(): void {
  pinned = null;
}

export const MOBILE_BOT_PINNED_KEY = storageKey;
