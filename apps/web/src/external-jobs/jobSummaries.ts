// The fold bar of a job row: the host's counts, so the bar is right before any thread is loaded.
import type { LaunchChildState } from "@goat2/client/runtime/shared/threadLaunchState";
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import type { SidebarPartitionResult } from "../sidebar/sidebarPartitionCache.ts";
import { jobCardId, workingThreads, type ExternalJob, type JobsState } from "./model.ts";

type Summaries = SidebarPartitionResult["launchSummaryByParentKey"];
type Summary = Summaries extends ReadonlyMap<string, infer S> ? S : never;

/** Threads one press adds to an open job, and how many it lists first (owner 2026-12-24). */
export const JOB_PAGE = 25;

const summaries = new WeakMap<ExternalJob, Map<number, Summary>>();
function summaryOf(job: ExternalJob, loaded: number): Summary {
  const byLoaded = summaries.get(job) ?? new Map<number, Summary>();
  summaries.set(job, byLoaded);
  const known = byLoaded.get(loaded);
  if (known) return known;
  const { total, needsYou, unavailable } = job.counts;
  const attention = Math.min(needsYou, total);
  const working = Math.min(workingThreads(job.counts), total - attention);
  const dots = (count: number, state: LaunchChildState) => Array.from({ length: Math.max(0, count) }, () => state);
  const states = [...dots(attention, "attention"), ...dots(working, "working"), ...dots(total - attention - working - unavailable, "finished")];
  const summary: Summary = { count: total, running: working, attention, states, dotStates: states, loaded, page: JOB_PAGE };
  byLoaded.set(loaded, summary);
  return summary;
}

let last: { readonly base: Summaries; readonly children: unknown; readonly jobs: JobsState; readonly rows: Summaries } | null = null;

/** base with each active job's own summary. The same inputs, and counts that did not change, keep the map. */
export function withJobSummaries(
  base: Summaries, children: ReadonlyMap<string, readonly EnvironmentThreadShell[]>, jobs: JobsState, keyOfCard: (cardId: string) => string,
): Summaries {
  if (jobs.active.length === 0) return base;
  if (last?.base === base && last.children === children && last.jobs === jobs) return last.rows;
  const rows = new Map(base);
  for (const job of jobs.active) {
    const key = keyOfCard(jobCardId(job.id));
    rows.set(key, summaryOf(job, children.get(key)?.length ?? 0));
  }
  last = { base, children, jobs, rows };
  return rows;
}
