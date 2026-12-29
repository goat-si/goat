// The daily time at which this machine's updates stop waiting for running threads (#7237), read from the host's own
// settings file: it works with every window closed. The host reads the same setting (auto_update.rs window_end).
import { readFileSync } from "node:fs";
import { join } from "node:path";

const DAY_MINUTES = 24 * 60;
const MIN_MINUTES = 30;
const LOOK_EVERY_MS = 60_000;

interface UpdateWindow {
  readonly startMinute: number;
  readonly endMinute: number;
}

const length = (window: UpdateWindow): number => (window.endMinute + DAY_MINUTES - window.startMinute) % DAY_MINUTES;
const onClock = (minute: unknown): minute is number => Number.isInteger(minute) && (minute as number) >= 0 && (minute as number) < DAY_MINUTES;

/** Null without a window, with automatic app updates off, and for a file this build cannot read. */
export function readUpdateWindow(dataDir: string): UpdateWindow | null {
  let settings: unknown;
  try {
    settings = JSON.parse(readFileSync(join(dataDir, "settings.json"), "utf8"));
  } catch {
    return null;
  }
  if (typeof settings !== "object" || settings === null) return null;
  const { automaticServerUpdates = true, automaticUpdateWindow } = settings as Record<string, unknown>;
  if (automaticServerUpdates !== true || typeof automaticUpdateWindow !== "object" || automaticUpdateWindow === null) return null;
  const { startMinute, endMinute } = automaticUpdateWindow as Record<string, unknown>;
  if (!onClock(startMinute) || !onClock(endMinute)) return null;
  const window = { startMinute, endMinute };
  return length(window) >= MIN_MINUTES ? window : null;
}

/** The local date on which the window that is open now began, or null while it is closed. */
export function openWindowDate(window: UpdateWindow | null, now: Date): string | null {
  if (window === null) return null;
  const minute = now.getHours() * 60 + now.getMinutes();
  if ((minute + DAY_MINUTES - window.startMinute) % DAY_MINUTES >= length(window)) return null;
  const began = new Date(now.getFullYear(), now.getMonth(), now.getDate() - (minute < window.startMinute ? 1 : 0));
  return `${began.getFullYear()}-${began.getMonth() + 1}-${began.getDate()}`;
}

export interface UpdateWindowTarget {
  getState(): { readonly downloadedVersion: string | null };
  /** True once an install was tried, also when it failed. */
  installInWindow(): Promise<boolean>;
}

/** Looks every minute. A version is tried once per window, so a failing update does not stop the work again and again. */
export function watchUpdateWindow(openDate: () => string | null, updates: UpdateWindowTarget, everyMs = LOOK_EVERY_MS): () => void {
  let tried: string | null = null;
  let looking = false;
  const look = async (): Promise<void> => {
    if (looking) return;
    const version = updates.getState().downloadedVersion;
    if (version === null) return;
    const date = openDate();
    if (date === null) return;
    const attempt = `${version} ${date}`;
    if (attempt === tried) return;
    looking = true;
    try {
      if (await updates.installInWindow()) tried = attempt;
    } finally {
      looking = false;
    }
  };
  const timer = setInterval(() => void look(), everyMs);
  timer.unref?.();
  return () => clearInterval(timer);
}

