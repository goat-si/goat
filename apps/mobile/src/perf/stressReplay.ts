import { afterNextPaint, perfNow } from "./perfClock";
import { noteStreamChunk, noteStreamFramePainted } from "./perfTrace";
import type { StressReplayEvent, StressWorkload } from "./stressWorkload";

export type StressReplaySink = (event: StressReplayEvent) => void;

export interface StressReplayScheduler {
  /** Resolves after about ms milliseconds. */
  readonly wait: (ms: number) => Promise<void>;
  /** Calls back once the changes applied so far have painted. */
  readonly afterPaint: (callback: () => void) => void;
}

export interface StressReplayOptions {
  /** 1 replays at the workload's own pace; 2 twice as fast. */
  readonly speed?: number;
  readonly scheduler?: StressReplayScheduler;
}

export interface StressReplayResult {
  readonly events: number;
  readonly streamChunks: number;
  readonly elapsedMs: number;
}

const realScheduler: StressReplayScheduler = {
  wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  afterPaint: afterNextPaint,
};

/**
 * Plays a workload's events into sink on its timeline. Events due at the same logical time are applied together;
 * every applied group that carried stream chunks asks for a paint, and perfTrace records the frame-batch latency
 * from the earliest unpainted chunk (STREAM-BATCH) while tracing is on.
 */
export async function replayStressWorkload(
  workload: StressWorkload,
  sink: StressReplaySink,
  options: StressReplayOptions = {},
): Promise<StressReplayResult> {
  const speed = options.speed !== undefined && options.speed > 0 ? options.speed : 1;
  const scheduler = options.scheduler ?? realScheduler;
  const startedAtMs = perfNow();
  let streamChunks = 0;
  let index = 0;
  while (index < workload.events.length) {
    const first = workload.events[index];
    if (first === undefined) break;
    const dueInMs = startedAtMs + first.atMs / speed - perfNow();
    if (dueInMs > 0) await scheduler.wait(dueInMs);
    let carriedChunks = false;
    for (; index < workload.events.length; index += 1) {
      const event = workload.events[index];
      if (event === undefined || event.atMs !== first.atMs) break;
      if (event.kind === "stream.chunk") {
        noteStreamChunk();
        streamChunks += 1;
        carriedChunks = true;
      }
      sink(event);
    }
    if (carriedChunks) scheduler.afterPaint(() => noteStreamFramePainted());
  }
  // The last batch's paint callback was requested before this one, so it has run when this resolves.
  await new Promise<void>((resolve) => scheduler.afterPaint(resolve));
  return { events: workload.events.length, streamChunks, elapsedMs: perfNow() - startedAtMs };
}
