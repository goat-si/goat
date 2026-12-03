import type { TurnMemoryReceipt } from "@goat2/contracts-rs";
import type { HostClient, HostSnapshot } from "../../../../host/client.ts";
import { memoryTurnReceipt } from "../../../../host/memoryReview.ts";

type Listener = (receipt: TurnMemoryReceipt | null) => void;
type Job = { key: string; turnId: string; listeners: Set<Listener>; started: boolean; done: boolean; receipt: TurnMemoryReceipt | null };
type ThreadQueue = { jobs: Map<string, Job>; active: Job | null; scheduled: boolean };
const clients = new WeakMap<HostClient, Map<string, ThreadQueue>>();

export function isTurnMemorySendPending(snapshot: HostSnapshot, threadId: string): boolean {
  const botId = snapshot.state.cards[threadId]?.botId;
  return snapshot.outbox?.some((entry) =>
    (entry.status === "queued" || entry.status === "sending") &&
    (entry.target.threadId === threadId ||
      (!entry.target.threadId && !!botId && entry.target.botId === botId)),
  ) ?? false;
}

function pump(client: HostClient, threadId: string, queue: ThreadQueue) {
  if (queue.active || queue.scheduled) return;
  queue.scheduled = true;
  queueMicrotask(() => {
    queue.scheduled = false;
    const snapshot = client.getSnapshot();
    if (queue.active || snapshot.connection !== "open" || isTurnMemorySendPending(snapshot, threadId)) return;
    const job = [...queue.jobs.values()].find((item) => !item.started && item.listeners.size > 0);
    if (!job) return;
    job.started = true;
    queue.active = job;
    void memoryTurnReceipt(client, { threadId, turnId: job.turnId }).then((outcome) => {
      if (outcome.ok) {
        job.done = true;
        job.receipt = outcome.value;
        for (const listener of job.listeners) listener(outcome.value);
      }
    }).catch(() => {
      // The local log remains available if the receipt cannot be read.
    }).finally(() => {
      queue.active = null;
      if (!job.done || job.listeners.size === 0) queue.jobs.delete(job.key);
      pump(client, threadId, queue);
    });
  });
}

/** Shares one receipt request per turn and serializes requests within a thread. */
export function requestTurnMemoryReceipt(client: HostClient, threadId: string, turnId: string, version: string, listener: Listener): () => void {
  let threads = clients.get(client);
  if (!threads) { threads = new Map(); clients.set(client, threads); }
  let queue = threads.get(threadId);
  if (!queue) { queue = { jobs: new Map(), active: null, scheduled: false }; threads.set(threadId, queue); }
  const key = JSON.stringify([turnId, version]);
  let job = queue.jobs.get(key);
  if (!job) {
    job = { key, turnId, listeners: new Set(), started: false, done: false, receipt: null };
    queue.jobs.set(key, job);
  }
  job.listeners.add(listener);
  if (job.done) listener(job.receipt);
  else pump(client, threadId, queue);
  const currentQueue = queue;
  const currentJob = job;
  return () => {
    currentJob.listeners.delete(listener);
    if (currentJob.listeners.size === 0 && currentQueue.active !== currentJob) currentQueue.jobs.delete(key);
  };
}
