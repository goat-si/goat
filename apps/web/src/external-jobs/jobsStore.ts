// The jobs of the connected host and the threads loaded for each. One subscription per window connection, started only when
// host_status.externalJobs says the host serves it: an older host is never asked anything.
import { useState, useSyncExternalStore } from "react";
import type { ThreadCard } from "@goat2/contracts-rs";
import { cardsSettled } from "@goat2/client";
import { clientStore } from "../cloud-agents/clientStore.ts";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { JobFeed, readCompleted, readJob, readJobList, type JobDetail } from "./jobContract.ts";
import { NO_JOBS, type ExternalJob, type JobsState } from "./model.ts";

export type JobsHost = Pick<HostClient, "command" | "answerPort" | "commandTimeoutMs" | "joinFeed" | "watchHostStatus" | "lookupProjectCards" | "getSnapshot" | "subscribe">;

/** A job's completed threads as far as they are loaded. next: the cursor of the page after them, null at the end. */
export interface JobThreads {
  readonly detail: JobDetail | null;
  readonly completed: ReadonlyArray<ThreadCard>;
  readonly next: string | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly missing: boolean;
  /** The first page, or the cards of what is listed, did not come: trying again starts there. */
  readonly again: boolean;
}
const NOT_LOADED: JobThreads = { detail: null, completed: [], next: null, loading: false, error: null, missing: false, again: false };
const NO_THREADS: ReadonlyMap<string, JobThreads> = new Map();

const jobs = clientStore<JobsState>(NO_JOBS);
/** null until this connection's host has said it: false is an older host. */
const served = clientStore<boolean | null>(null);
const threads = clientStore<ReadonlyMap<string, JobThreads>>(NO_THREADS);
/** Jobs a mounted view shows the threads of: they are read again when the host says that they changed. */
const watched = new WeakMap<object, Map<string, number>>();
/** Jobs that changed since their threads were read. */
const dues = new WeakMap<object, Set<string>>();
const feeds = new WeakMap<object, JobFeed>();
/** Clients whose present connection has said that its host serves jobs. A new connection can reach an older host. */
const ready = new WeakSet<object>();
const answers = (client: object) => ready.has(client);

const dueOf = (client: object) => {
  const known = dues.get(client) ?? new Set<string>();
  dues.set(client, known);
  return known;
};
/** Finished jobs as far as they are loaded. */
export interface JobList { readonly jobs: ReadonlyArray<ExternalJob>; readonly next: string | null; readonly loading: boolean; readonly error: string | null;
  /** What failed was the page after the loaded ones, so trying again asks for that one. */
  readonly failedMore: boolean }
export type JobListKind = "past" | "archived";
const NO_LIST: JobList = { jobs: [], next: null, loading: false, error: null, failedMore: false };
const jobList = () => ({
  store: clientStore<JobList>(NO_LIST),
  /** How many open lists show it. */
  views: new WeakMap<object, number>(),
  /** Counts first-page reads, so an answer that a newer one replaced is dropped. */
  reads: new WeakMap<object, number>(),
  /** One subscribe function per client, so a render does not subscribe again. */
  subscriptions: new WeakMap<object, (listener: () => void) => () => void>(),
});
const lists = { past: jobList(), archived: jobList() };

const watchedOf = (client: object) => {
  const known = watched.get(client) ?? new Map<string, number>();
  watched.set(client, known);
  return known;
};
const threadsOf = (client: object, jobId: string) => threads.read(client).get(jobId) ?? NOT_LOADED;
const put = (client: object, jobId: string, change: Partial<JobThreads>) =>
  threads.write(client, new Map(threads.read(client)).set(jobId, { ...threadsOf(client, jobId), ...change }));
const keyOf = (card: ThreadCard) => threadKey(card.id, card.machine);

/** The host leaves a job's quiet threads out of what it sends, and everything that opens, lists or marks a thread reads its card from
 * the client. While the client's own card read runs, cards may still drop: they are asked for when it ends (restoreCards). */
async function keepCards(client: JobsHost, keys: ReadonlyArray<string>): Promise<boolean> {
  return !cardsSettled(client.getSnapshot().state) || client.lookupProjectCards(keys).catch(() => false);
}
const notConnected = () => localizeHostError("Not connected to the host.");
const noAnswer = () => localizeHostError("The host did not answer.");
const cardKeysOf = ({ detail, completed }: Pick<JobThreads, "detail" | "completed">): string[] => [
  ...[...(detail?.active ?? []), ...completed].map(keyOf),
  // A pull request opens in its thread's folder, also when that thread is on a later page.
  ...(detail?.pullRequests ?? []).map(({ threadId, machine }) => threadKey(threadId, machine)),
];

async function readFirstPage(client: JobsHost, jobId: string): Promise<void> {
  const answer = await readJob(client, jobId);
  if (!answer.ok) return put(client, jobId, { error: answer.message, missing: answer.missing, again: true });
  const detail = answer.value;
  const before = threadsOf(client, jobId);
  const fresh = new Set([...detail.active, ...detail.threads].map(keyOf));
  // Pages a person already opened stay open, unless so many threads finished since that the new page no longer meets them.
  const paged = before.completed.length > detail.threads.length && before.completed.some((card) => fresh.has(keyOf(card)));
  const completed = paged ? [...detail.threads, ...before.completed.filter((card) => !fresh.has(keyOf(card)))] : detail.threads;
  const kept = await keepCards(client, cardKeysOf({ detail, completed }));
  put(client, jobId, { detail, completed, next: paged ? before.next : detail.next, error: kept ? null : noAnswer(), again: !kept, missing: false });
}

/** Reads the job again. What is shown stays until the answer is here, and a change during a read starts one more while a view shows
 * the job; without one it waits for the next view. */
export async function loadJob(client: JobsHost, jobId: string): Promise<void> {
  const due = dueOf(client);
  due.add(jobId);
  if (threadsOf(client, jobId).loading) return;
  if (!answers(client)) return put(client, jobId, { error: notConnected() });
  put(client, jobId, { loading: true, error: null });
  while (due.delete(jobId)) {
    await readFirstPage(client, jobId);
    if (!watchedOf(client).has(jobId)) break;
  }
  put(client, jobId, { loading: false });
}

export async function loadMoreThreads(client: JobsHost, jobId: string): Promise<void> {
  const { next, loading, detail, again } = threadsOf(client, jobId);
  if (!detail || again) return loadJob(client, jobId);
  if (next === null || loading) return;
  if (!answers(client)) return put(client, jobId, { error: notConnected() });
  put(client, jobId, { loading: true, error: null });
  const answer = await readCompleted(client, jobId, next);
  if (answer.ok) {
    const kept = await keepCards(client, answer.value.threads.map(keyOf));
    const { completed } = threadsOf(client, jobId);
    const known = new Set(completed.map(keyOf));
    put(client, jobId, { completed: [...completed, ...answer.value.threads.filter((card) => !known.has(keyOf(card)))], next: answer.value.next, error: kept ? null : noAnswer(), again: !kept });
  } else put(client, jobId, { error: answer.message });
  put(client, jobId, { loading: false });
  if (dueOf(client).has(jobId) && watchedOf(client).has(jobId)) await loadJob(client, jobId);
}

/** The client read all its cards again and dropped those that the host does not send by itself. */
function restoreCards(client: JobsHost) {
  for (const jobId of watchedOf(client).keys()) {
    const at = threadsOf(client, jobId);
    if (at.detail) void keepCards(client, cardKeysOf(at)).then((kept) => {
      if (!kept) put(client, jobId, { error: noAnswer(), again: true });
      else if (threadsOf(client, jobId).again) put(client, jobId, { error: null, again: false });
    });
  }
}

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

function watchList(client: JobsHost, kind: JobListKind, listener: () => void) {
  const { store, views } = lists[kind];
  const stop = store.subscribe(client, listener);
  views.set(client, (views.get(client) ?? 0) + 1);
  void loadJobList(client, kind, false);
  return () => { stop(); views.set(client, (views.get(client) ?? 1) - 1); };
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

/** changed: null after a new subscription, when anything may have changed. A job that no view shows is read when one does. */
function onJobs(client: JobsHost, state: JobsState, changed: ReadonlyArray<string> | null) {
  const before = jobs.read(client);
  const working = new Set(state.active.map((job) => job.id));
  jobs.write(client, state);
  for (const [kind, moved] of [["past", state.pastCount !== before.pastCount], ["archived", state.archivedCount !== before.archivedCount]] as const) {
    if ((lists[kind].views.get(client) ?? 0) > 0 && (changed === null || moved || changed.some((id) => !working.has(id)))) void loadJobList(client, kind, false);
  }
  for (const jobId of changed ?? threads.read(client).keys()) if (threads.read(client).has(jobId)) dueOf(client).add(jobId);
  for (const jobId of watchedOf(client).keys()) if (changed === null || changed.includes(jobId)) void loadJob(client, jobId);
}

function start(client: JobsHost) {
  if (feeds.has(client)) return;
  const feed = client.joinFeed((send, nextSubId) => new JobFeed(send, nextSubId, (state, changed) => onJobs(client, state, changed)));
  feeds.set(client, feed);
  client.watchHostStatus((status) => {
    // Between two connections there is no status: what was known stays, and nothing is asked until the host answers again.
    const serves = status?.externalJobs === true;
    if (serves) ready.add(client);
    else ready.delete(client);
    if (!status) return;
    served.write(client, serves);
    if (!serves) { jobs.write(client, NO_JOBS); threads.write(client, NO_THREADS); }
    feed.serve(serves);
  });
  let settled = cardsSettled(client.getSnapshot().state);
  client.subscribe(() => {
    const now = cardsSettled(client.getSnapshot().state);
    if (now === settled) return;
    settled = now;
    if (now) restoreCards(client);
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
  if (answers(client) && (dueOf(client).has(jobId) || (!at.loading && (!at.detail || at.again)))) void loadJob(client, jobId);
  else if (at.detail) void keepCards(client, cardKeysOf(at));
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
export const activeJob = (client: object | null, jobId: string): ExternalJob | undefined => jobs.read(client).active.find((job) => job.id === jobId);
