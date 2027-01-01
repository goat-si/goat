// How long the pages of apps live in a window that does not show them. The tabs of the browser have the same rules with
// shorter times (browserWarmSet.ts): a sleeping browser tab gets its place on the page back, and an app does not.
import { BROWSER_REQUEST_GRACE_MS, selectWarmBrowserTabIds, type BrowserMemoryTone } from "../browser/browserWarmSet.ts";
import type { Unsaved } from "./unsavedInput.ts";

export const MAX_APP_PAGES = 12;
/** An older host answers a window one page at a time, and a browser keeps six connections to one address. */
export const MAX_APP_PAGES_OF_OLDER_HOST = 3;

export interface AppPageLimits {
  /** Pages that nobody uses and that stay for a while. */
  readonly idle: number;
  readonly idleMs: number;
  /** Pages in all. One with changes that are not saved ends only when there are more than [MAX_APP_PAGES]. */
  readonly total: number;
}

export function appPageLimits(memory: BrowserMemoryTone): AppPageLimits {
  if (memory === "critical") return { idle: 0, idleMs: 60_000, total: 4 };
  if (memory === "elevated") return { idle: 2, idleMs: 5 * 60_000, total: 8 };
  return { idle: 6, idleMs: 30 * 60_000, total: MAX_APP_PAGES };
}

export interface AppPageUse {
  readonly id: string;
  /** When somebody last asked for the page, and when a person or an agent last used it. */
  readonly askedAt: number;
  readonly usedAt: number;
  /** On screen, loading or answering a call. */
  readonly isBusy: boolean;
  readonly unsaved: Unsaved;
  /** Its thread has a turn that runs, and an agent used the page in this turn. */
  readonly isThreadRunning: boolean;
  readonly isUsedInTurn: boolean;
}

/** The pages that end now. */
export function appPagesToEnd(uses: readonly AppPageUse[], now: number, limits: AppPageLimits, most = MAX_APP_PAGES): ReadonlySet<string> {
  const isKept = (use: AppPageUse) => use.isBusy || use.unsaved !== "no" || use.isThreadRunning;
  const kept = selectWarmBrowserTabIds({
    now,
    softCap: limits.idle + uses.filter(isKept).length,
    idleTtlMs: limits.idleMs,
    candidates: uses.map((use) => ({
      runtimeTabId: use.id, requestVersion: 0, requestedAt: use.askedAt, lastActivityAt: use.usedAt,
      readiness: use.isThreadRunning ? "unknown" : "knownIdle", protected: use.isBusy || use.unsaved !== "no",
    })),
  });
  const ended = new Set(uses.filter((use) => !kept.has(use.id)).map((use) => use.id));
  const worth = (use: AppPageUse) => (use.unsaved === "yes" ? 3 : use.unsaved === "maybe" ? 2 : use.isThreadRunning && use.isUsedInTurn ? 1 : 0);
  // A page that was asked for just now is about to get its call. It never ends for the pages of other threads, which would
  // refuse that call, and no other page ends for it. So for a minute there can be more pages than [total].
  // With an older host only the newest one counts: each of its pages holds a connection, and the browser has only six.
  const newest = Math.max(...uses.map((use) => use.askedAt));
  const isAwaited = (use: AppPageUse) => now - use.askedAt < BROWSER_REQUEST_GRACE_MS && (most === MAX_APP_PAGES || use.askedAt === newest);
  const rest = uses.filter((use) => kept.has(use.id) && !use.isBusy && !isAwaited(use)).toSorted((a, b) => worth(a) - worth(b) || a.usedAt - b.usedAt);
  let left = uses.filter((use) => kept.has(use.id) && !isAwaited(use)).length;
  for (const use of rest) {
    if (left <= (use.unsaved === "yes" ? most : Math.min(most, limits.total))) break;
    ended.add(use.id);
    left -= 1;
  }
  return ended;
}
