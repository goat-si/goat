import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { asLaunchingThread } from "@goat2/client/runtime/state/threadInbox";

/** A runtime on the arranged copy but not the run-less live shell is the list's launch overlay. */
export function rowThreadWithLaunch<T extends EnvironmentThreadShell>(
  arranged: T,
  live: T | null,
): T {
  if (live === null) return arranged;
  return arranged.runtime !== null ? asLaunchingThread(live) : live;
}
