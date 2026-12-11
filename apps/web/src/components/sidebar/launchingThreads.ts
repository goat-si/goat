// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/sidebar/launchingThreads.ts @916b5cc. rowThreadWithLaunch is copied verbatim (launchingThreads.ts:35-41); useLaunchingSidebarThreads reads v1's composer drafts (a draft being promoted into a thread), which GOAT 2 does not have: a new thread exists only once start_thread answers, so the list is returned as is.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentThreadShell } from "~/runtime-overrides/client-runtime/state/shell.ts";
import { asLaunchingThread } from "@goat2/client-runtime/state/thread-inbox";

export function useLaunchingSidebarThreads<T extends EnvironmentThreadShell>(
  threads: ReadonlyArray<T>,
): ReadonlyArray<T> {
  return threads;
}

/** A runtime on the arranged copy but not the run-less live shell is the list's launch overlay. */
export function rowThreadWithLaunch<T extends EnvironmentThreadShell>(
  arranged: T,
  live: T | null,
): T {
  if (live === null) return arranged;
  return arranged.runtime !== null ? asLaunchingThread(live) : live;
}
