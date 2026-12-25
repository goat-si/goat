// The lists of finished jobs, for PastExternalJobs.tsx. Part of the chunk that jobsCode.ts loads.
import { useSyncExternalStore } from "react";
import { clientStore } from "../cloud-agents/clientStore.ts";
import { readJobList } from "./jobRequests.ts";
import { answers, notConnected, onJobsChange, type JobsChange, type JobsHost } from "./jobsStore.ts";
import type { ExternalJob } from "./model.ts";

/** Finished jobs as far as they are loaded. */
export interface JobList { readonly jobs: ReadonlyArray<ExternalJob>; readonly next: string | null; readonly loading: boolean; readonly error: string | null;
  /** What failed was the page after the loaded ones, so trying again asks for that one. */
  readonly failedMore: boolean }
export type JobListKind = "past" | "archived";
const NO_LIST: JobList = { jobs: [], next: null, loading: false, error: null, failedMore: false };
const jobList = () => ({
  store: clientStore<JobList>(NO_LIST),
  /** How many open lists show it, and what ends hearing of changes when none does. */
  views: new WeakMap<object, { count: number; readonly stop: () => void }>(),
  /** Counts first-page reads, so an answer that a newer one replaced is dropped. */
  reads: new WeakMap<object, number>(),
  /** One subscribe function per client, so a render does not subscribe again. */
  subscriptions: new WeakMap<object, (listener: () => void) => () => void>(),
});
const lists = { past: jobList(), archived: jobList() };

/** more: the page after the loaded ones; else the list from its start, as far as it was open. What is shown stays until it is here. */
export async function loadJobList(client: JobsHost, kind: JobListKind, more: boolean): Promise<void> {
  const { store, reads } = lists[kind];
  const before = store.read(client);
  if (!answers(client)) return store.write(client, { ...before, loading: false, error: notConnected(), failedMore: more });
  if (more && before.loading) return;
  const read = (reads.get(client) ?? 0) + 1;
  reads.set(client, read);
  store.write(client, { ...before, loading: true, error: null });
  let found: ReadonlyArray<ExternalJob> = more ? before.jobs : [];
  let next = more ? before.next : null;
  do {
    const answer = await readJobList(client, kind, next);
    if (reads.get(client) !== read) return;
    if (!answer.ok) return store.write(client, { ...store.read(client), loading: false, error: answer.message, failedMore: more });
    const ids = new Set(found.map((job) => job.id));
    found = [...found, ...answer.value.jobs.filter((job) => !ids.has(job.id))];
    next = answer.value.next;
  } while (!more && next !== null && found.length < before.jobs.length);
  store.write(client, { jobs: found, next, loading: false, error: null, failedMore: false });
}

/** A change that names only jobs at work leaves the lists of finished ones as they are. */
function concerns(kind: JobListKind, { before, now, changed }: JobsChange): boolean {
  if (changed === null || (kind === "past" ? now.pastCount !== before.pastCount : now.archivedCount !== before.archivedCount)) return true;
  const working = new Set(now.active.map((job) => job.id));
  return changed.some((id) => !working.has(id));
}

function watchList(client: JobsHost, kind: JobListKind, listener: () => void) {
  const { store, views } = lists[kind];
  const stop = store.subscribe(client, listener);
  const view = views.get(client) ?? { count: 0, stop: onJobsChange(client, (change) => { if (concerns(kind, change)) void loadJobList(client, kind, false); }) };
  views.set(client, view);
  view.count += 1;
  void loadJobList(client, kind, false);
  return () => {
    stop();
    view.count -= 1;
    if (view.count > 0) return;
    view.stop();
    views.delete(client);
  };
}

/** One list of finished jobs while it is open: read on opening, and again when it changes. Closed, nothing is read. */
export function useJobList(client: JobsHost | null, kind: JobListKind, open: boolean): JobList {
  return useSyncExternalStore(openList(client, kind, open), () => lists[kind].store.read(client), () => NO_LIST);
}
const never = () => () => {};
function openList(client: JobsHost | null, kind: JobListKind, open: boolean) {
  if (!client || !open) return never;
  const { subscriptions } = lists[kind];
  const known = subscriptions.get(client) ?? ((listener: () => void) => watchList(client, kind, listener));
  subscriptions.set(client, known);
  return known;
}
