import type { AutomationEvent } from "./AutomationPort.ts";

/** Subscriber queue bounds: a requested size outside 1..MAX_QUEUED uses DEFAULT_QUEUED (review P2 on c29c7e5). */
const DEFAULT_QUEUED = 256;
const MAX_QUEUED = 4096;

/** A subscriber's bounded queue: past maxQueued, one overflow notice is delivered and the subscription ends. */
export function createBoundedQueue(requested: number, deliver: (event: AutomationEvent) => void, end: () => void) {
  const maxQueued = Number.isInteger(requested) && requested > 0 ? Math.min(requested, MAX_QUEUED) : DEFAULT_QUEUED;
  const queue: AutomationEvent[] = [];
  let dropped = 0;
  let ended = false;
  return {
    push(event: AutomationEvent): void {
      if (ended) return;
      if (queue.length >= maxQueued) {
        // Everything not delivered: the queued events and this one.
        dropped += queue.length + 1;
        ended = true;
        queue.length = 0;
        deliver({ kind: "overflow", dropped });
        end();
        return;
      }
      queue.push(event);
    },
    drain(): void {
      while (!ended && queue.length > 0) deliver(queue.shift() as AutomationEvent);
    },
    get size(): number {
      return queue.length;
    },
    get ended(): boolean {
      return ended;
    },
  };
}
