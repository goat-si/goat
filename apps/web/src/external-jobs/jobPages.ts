// Reads the pages of a job into jobsStore.ts. Part of the chunk that jobsCode.ts loads.
import { readCompleted, readJob } from "./jobRequests.ts";
import { cardKeysOf, keepCards, keyOf, noAnswer, put, threadsOf, type JobsHost } from "./jobsStore.ts";

export async function readFirstPage(client: JobsHost, jobId: string): Promise<void> {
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

/** The completed threads after the loaded ones. */
export async function readNextPage(client: JobsHost, jobId: string, next: string): Promise<void> {
  const answer = await readCompleted(client, jobId, next);
  if (!answer.ok) return put(client, jobId, { error: answer.message });
  const kept = await keepCards(client, answer.value.threads.map(keyOf));
  const { completed } = threadsOf(client, jobId);
  const known = new Set(completed.map(keyOf));
  put(client, jobId, { completed: [...completed, ...answer.value.threads.filter((card) => !known.has(keyOf(card)))], next: answer.value.next, error: kept ? null : noAnswer(), again: !kept });
}
