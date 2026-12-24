// The jobs of the connected host and the threads loaded for each. One subscription per window connection, started only when
// host_status.externalJobs says the host serves it: an older host is never asked anything.
import { useState, useSyncExternalStore } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { clientStore } from "../cloud-agents/clientStore.ts";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { JobFeed, readCompleted, readJob, type JobDetail } from "./jobContract.ts";
import { NO_JOBS, type ExternalJob, type JobsState } from "./model.ts";

export type JobsHost = Pick<HostClient, "command" | "joinFeed" | "watchHostStatus" | "lookupProjectCards">;

/** A job's completed threads as far as they are loaded. next: the cursor of the page after them, null at the end. */
export interface JobThreads {
  readonly detail: JobDetail | null;
  readonly completed: ReadonlyArray<ThreadCard>;
  readonly next: string | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly missing: boolean;
}
const NOT_LOADED: JobThreads = { detail: null, completed: [], next: null, loading: false, error: null, missing: false };
const NO_THREADS: ReadonlyMap<string, JobThreads> = new Map();

const jobs = clientStore<JobsState>(NO_JOBS);
/** null until this connection's host has said it: false is an older host. */
const served = clientStore<boolean | null>(null);
const threads = clientStore<ReadonlyMap<string, JobThreads>>(NO_THREADS);
/** Jobs a mounted view shows the threads of: they are read again when the host says that they changed. */
const watched = new WeakMap<object, Map<string, number>>();
const feeds = new WeakMap<object, JobFeed>();

const watchedOf = (client: object) => {
  const known = watched.get(client) ?? new Map<string, number>();
  watched.set(client, known);
  return known;
};
const threadsOf = (client: object, jobId: string) => threads.read(client).get(jobId) ?? NOT_LOADED;
const put = (client: object, jobId: string, change: Partial<JobThreads>) =>
  threads.write(client, new Map(threads.read(client)).set(jobId, { ...threadsOf(client, jobId), ...change }));
const keyOf = (card: ThreadCard) => threadKey(card.id, card.machine);

/** Everything that opens, lists or marks a thread reads its card from the client, and the host leaves these out of its pages. */
async function keepCards(client: JobsHost, keys: ReadonlyArray<string>): Promise<string | null> {
  const kept = await client.lookupProjectCards(keys).catch(() => false);
  return kept ? null : localizeHostError("The host did not answer.");
}

/** First page and everything the job view shows. Pages a person already opened stay open. */
export async function loadJob(client: JobsHost, jobId: string): Promise<void> {
  if (threadsOf(client, jobId).loading) return;
  put(client, jobId, { loading: true, error: null });
  const answer = await readJob(client, jobId);
  if (!answer.ok) return put(client, jobId, { loading: false, error: answer.message, missing: answer.missing });
  const detail = answer.value;
  const error = await keepCards(client, [
    ...[...detail.active, ...detail.threads].map(keyOf),
    // A pull request opens in its thread's folder, also when that thread is on a later page.
    ...detail.pullRequests.map(({ threadId, machine }) => threadKey(threadId, machine)),
  ]);
  const before = threadsOf(client, jobId);
  const fresh = new Set([...detail.active, ...detail.threads].map(keyOf));
  const older = before.completed.filter((card) => !fresh.has(keyOf(card)));
  const paged = before.completed.length > detail.threads.length;
  put(client, jobId, { detail, completed: [...detail.threads, ...(paged ? older : [])], next: paged ? before.next : detail.next, loading: false, error, missing: false });
}

export async function loadMoreThreads(client: JobsHost, jobId: string): Promise<void> {
  const { next, loading, detail, error: before } = threadsOf(client, jobId);
  if (!detail || (next === null && before !== null)) return loadJob(client, jobId);
  if (next === null || loading) return;
  put(client, jobId, { loading: true, error: null });
  const answer = await readCompleted(client, jobId, next);
  if (!answer.ok) return put(client, jobId, { loading: false, error: answer.message });
  const error = await keepCards(client, answer.value.threads.map(keyOf));
  const { completed } = threadsOf(client, jobId);
  const known = new Set(completed.map(keyOf));
  put(client, jobId, { completed: [...completed, ...answer.value.threads.filter((card) => !known.has(keyOf(card)))], next: answer.value.next, loading: false, error });
}

function onJobs(client: JobsHost, state: JobsState, changed: ReadonlyArray<string> | null) {
  jobs.write(client, state);
  // A new subscription: the client dropped the cards that the host does not send by itself, so nothing counts as loaded.
  if (changed === null) threads.write(client, NO_THREADS);
  for (const jobId of watchedOf(client).keys()) if (changed === null || changed.includes(jobId)) void loadJob(client, jobId);
}

function start(client: JobsHost) {
  if (feeds.has(client)) return;
  const feed = client.joinFeed((send, nextSubId) => new JobFeed(send, nextSubId, (state, changed) => onJobs(client, state, changed)));
  feeds.set(client, feed);
  client.watchHostStatus((status) => {
    // Between two connections there is no status: what was known stays until the host answers again.
    if (!status) return;
    const serves = (status as { readonly externalJobs?: unknown }).externalJobs === true;
    served.write(client, serves);
    if (!serves) { jobs.write(client, NO_JOBS); threads.write(client, NO_THREADS); }
    feed.serve(serves);
  });
}

const canStart = (client: Partial<JobsHost> | null | undefined): client is JobsHost => typeof client?.joinFeed === "function" && typeof client.watchHostStatus === "function";
const noStop = () => {};

function subscribeJobs(client: Partial<JobsHost> | null | undefined, listener: () => void): () => void {
  if (!canStart(client)) return noStop;
  start(client);
  const stops = [jobs.subscribe(client, listener), served.subscribe(client, listener), threads.subscribe(client, listener)];
  return () => { for (const stop of stops) stop(); };
}

export function useJobs(client: Partial<JobsHost> | null | undefined): JobsState {
  return useSyncExternalStore((listener) => subscribeJobs(client, listener), () => jobs.read(client ?? null), () => NO_JOBS);
}

/** Whether the host serves jobs; null while that is not known. */
export function useJobsServed(client: Partial<JobsHost> | null | undefined): boolean | null {
  return useSyncExternalStore((listener) => subscribeJobs(client, listener), () => served.read(client ?? null), () => null);
}

export function useAllJobThreads(client: Partial<JobsHost> | null | undefined): ReadonlyMap<string, JobThreads> {
  return useSyncExternalStore((listener) => subscribeJobs(client, listener), () => threads.read(client ?? null), () => NO_THREADS);
}

function watchJob(client: JobsHost, jobId: string, listener: () => void) {
  const stop = subscribeJobs(client, listener);
  const counts = watchedOf(client);
  counts.set(jobId, (counts.get(jobId) ?? 0) + 1);
  const at = threadsOf(client, jobId);
  if (served.read(client) === true && (!at.detail || at.error !== null) && !at.loading) void loadJob(client, jobId);
  return () => {
    stop();
    const left = (counts.get(jobId) ?? 1) - 1;
    if (left > 0) counts.set(jobId, left);
    else counts.delete(jobId);
  };
}

/** The threads of a job that is on screen, read on mount and again on every change; null reads nothing. */
export function useJobThreads(client: Partial<JobsHost> | null | undefined, jobId: string | null): JobThreads {
  const live = canStart(client) ? client : null;
  const [made, setMade] = useState(() => subscription(live, jobId));
  const current = made.client === live && made.jobId === jobId ? made : subscription(live, jobId);
  if (current !== made) setMade(current);
  return useSyncExternalStore(current.subscribe, current.read, () => NOT_LOADED);
}
const subscription = (client: JobsHost | null, jobId: string | null) => ({
  client, jobId,
  subscribe: (listener: () => void) => (client && jobId !== null ? watchJob(client, jobId, listener) : noStop),
  read: () => (client && jobId !== null ? threadsOf(client, jobId) : NOT_LOADED),
});

/** A job as it is known now, active or read from its own view; it reads nothing itself. */
export function useKnownJob(client: Partial<JobsHost> | null | undefined, jobId: string | null): ExternalJob | undefined {
  const read = () => (client && jobId !== null ? activeJob(client, jobId) ?? threadsOf(client, jobId).detail?.job : undefined);
  return useSyncExternalStore((listener) => subscribeJobs(client, listener), read, () => undefined);
}

export const readJobThreads = (client: object, jobId: string): JobThreads => threadsOf(client, jobId);
export const readJobs = (client: object | null): JobsState => jobs.read(client);
export const activeJob = (client: object | null, jobId: string): ExternalJob | undefined => jobs.read(client).active.find((job) => job.id === jobId);
