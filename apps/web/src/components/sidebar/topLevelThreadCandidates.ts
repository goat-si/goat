import { paletteListedThreads } from "@goat2/client/runtime/state/launchFold";
import { effectiveSnoozed } from "@goat2/client/runtime/state/threadSettled";
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import type { Thread } from "../../types";

export function topLevelThreadCandidates<T extends Thread>(
  threads: readonly T[],
  now = new Date().toISOString(),
  hiddenParentKeys: ReadonlySet<string> = new Set(),
): readonly T[] {
  return paletteListedThreads(threads, now, hiddenParentKeys).filter(
    (thread) =>
      !hiddenParentKeys.has(scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id))) &&
      thread.settledOverride !== "settled" &&
      !effectiveSnoozed(thread, { now }),
  );
}
