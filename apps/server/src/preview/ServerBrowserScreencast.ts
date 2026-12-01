// @effect-diagnostics globalTimers:off - Playwright callbacks run outside the Effect runtime.
import { constVoid } from "effect/Function";
import type { Recording, ServerTab } from "./ServerBrowserTab.ts";

export const RECORDING_SCREENCAST = { format: "jpeg", quality: 90, everyNthFrame: 1 } as const;

/**
 * A screencast that never acknowledges a pause or resume holds the capture lock no
 * longer than this. Twice this plus the 10 second snapshot deadline fits the broker's
 * 15 second budget.
 */
export const SCREENCAST_SETTLE_TIMEOUT_MS = 2000;

/**
 * Like viewers, recordings queue a restart behind any unanswered stop even
 * after the snapshot stops waiting for that session.
 */
export function setRecordingScreencast(
  tab: ServerTab,
  recording: Recording,
  paused: boolean,
): Promise<void> {
  recording.screencastParams = recording.screencastParams.then(async () => {
    if (tab.recording !== recording || (!paused && tab.capturing > 0)) return;
    await recording.session
      .send(
        paused ? "Page.stopScreencast" : "Page.startScreencast",
        paused ? undefined : RECORDING_SCREENCAST,
      )
      .catch(constVoid);
  });
  return recording.screencastParams;
}

/** A stalled viewer or recording keeps its own late answer; the capture goes on without it. */
export async function settleScreencasts(
  pending: ReadonlyArray<Promise<unknown> | undefined>,
  timeoutMs = SCREENCAST_SETTLE_TIMEOUT_MS,
): Promise<boolean> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const settled = await Promise.race([
    Promise.all(pending).then(() => true),
    new Promise<false>((resolve) => {
      timer = setTimeout(() => resolve(false), timeoutMs);
    }),
  ]);
  clearTimeout(timer);
  return settled;
}

export async function runWithScreencastsPaused<A>(
  tab: ServerTab,
  capture: () => Promise<A>,
  timeoutMs = SCREENCAST_SETTLE_TIMEOUT_MS,
): Promise<A> {
  tab.capturing += 1;
  const recording = tab.recording;
  try {
    await settleScreencasts(
      [
        ...[...tab.viewers].map((viewer) => viewer.pause()),
        recording ? setRecordingScreencast(tab, recording, true) : undefined,
      ],
      timeoutMs,
    );
    return await capture();
  } finally {
    tab.capturing -= 1;
    await settleScreencasts(
      [
        ...[...tab.viewers].map((viewer) => viewer.resume()),
        recording && tab.recording === recording
          ? setRecordingScreencast(tab, recording, false)
          : undefined,
      ],
      timeoutMs,
    );
  }
}
