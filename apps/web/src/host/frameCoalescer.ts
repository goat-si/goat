// Coalesces rapid WS catch-up / replay bursts (`thread_event`) and streaming delta frames (`text_append`)
// into a single animation-frame flush (or barrier flush on `thread_caught_up` / `cards_caught_up` / `page` / `getSnapshot`).
// Falls back cleanly to synchronous single-frame application when `requestAnimationFrame` is unavailable (Node unit tests).
import type { HostFrame } from "./wire.ts";
import { isToolOutputFrame, type HostState } from "./store.ts";

/** True when a frame can be queued for coalesced batch folding on the next animation frame or barrier. */
export function isCoalescableStreamFrame(state: HostState, frame: HostFrame): boolean {
  if (frame.type === "thread_event") return true;
  if (frame.type === "text_append") return !isToolOutputFrame(state, frame);
  return false;
}

export class HostFrameCoalescer {
  private queue: HostFrame[] = [];
  private frameId: number | null = null;
  private readonly onScheduledFlush: () => void;

  constructor(onScheduledFlush: () => void) {
    this.onScheduledFlush = onScheduledFlush;
  }

  get hasPending(): boolean {
    return this.queue.length > 0;
  }

  get pendingCount(): number {
    return this.queue.length;
  }

  /** True when the runtime supports animation-frame scheduling (browser / Electron / jsdom). */
  canCoalesce(): boolean {
    return typeof requestAnimationFrame === "function";
  }

  enqueue(frame: HostFrame): void {
    this.queue.push(frame);
    if (this.frameId === null && typeof requestAnimationFrame === "function") {
      this.frameId = requestAnimationFrame(() => {
        this.frameId = null;
        this.onScheduledFlush();
      });
    }
  }

  /** Cancels any pending animation frame and returns all queued frames in arrival order. */
  drain(): HostFrame[] {
    if (this.frameId !== null) {
      if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.frameId);
      this.frameId = null;
    }
    if (this.queue.length === 0) return [];
    const batch = this.queue;
    this.queue = [];
    return batch;
  }

  cancel(): void {
    if (this.frameId !== null) {
      if (typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.frameId);
      this.frameId = null;
    }
    this.queue = [];
  }
}
