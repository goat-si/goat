import type { HostClient } from "../../../../host/client.ts";

// Reserve capacity for interactive Changes requests on the same connection.
const LIMIT = 4;
const MAX_ATTEMPTS = 3;
type Queue = { active: number; priority: Array<() => void>; pending: Array<() => void> };
const queues = new WeakMap<HostClient, Queue>();

/** The host refused a diff read only because too many run at once (`busy`, retryable): asking again later succeeds. */
export function isBusyDiffError(error: unknown): boolean {
  return error instanceof Error && /too many diff reads in flight|\bbusy\b/i.test(error.message);
}

export async function backgroundDiff(
  client: HostClient,
  input: Parameters<HostClient["vcsDiff"]>[0],
  signal: AbortSignal,
): ReturnType<HostClient["vcsDiff"]> {
  let queue = queues.get(client);
  if (!queue) { queue = { active: 0, priority: [], pending: [] }; queues.set(client, queue); }
  const selected = queue;
  const pump = () => {
    if (selected.active < LIMIT && selected.priority.length) selected.priority.shift()?.();
    else if (selected.active < LIMIT - 1) selected.pending.shift()?.();
  };
  const run = () => new Promise<Awaited<ReturnType<HostClient["vcsDiff"]>>>((resolve, reject) => {
    const start = () => {
      if (signal.aborted) { reject(new DOMException("Cancelled", "AbortError")); pump(); return; }
      selected.active++;
      void client.vcsDiff(input).then(resolve, reject).finally(() => {
        selected.active--;
        pump();
      });
    };
    (input.runId === undefined ? selected.priority : selected.pending).push(start);
    pump();
  });
  for (let attempt = 0; ; attempt++) {
    try { return await run(); } catch (error) {
      if (signal.aborted || !isBusyDiffError(error) || attempt + 1 >= MAX_ATTEMPTS) throw error;
      await new Promise<void>((resolve) => setTimeout(resolve, 100 * (attempt + 1)));
    }
  }
}
