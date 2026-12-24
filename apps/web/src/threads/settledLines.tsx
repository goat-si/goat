import "../motion/microMotion.css";
import { useState } from "react";
import type { LogLine } from "../host/wire.ts";
import type { ThreadView } from "../host/store.ts";
import { useWebT } from "../i18n/index.ts";
import { CHAT_LANE_PADDING } from "../surfaces.ts";

const NO_LINES: readonly LogLine[] = [];

export interface SettledLines {
  /** What the timeline shows. */
  readonly lines: readonly LogLine[];
  /** The view's subscription is replaying (thread_caught_up has not come yet). */
  readonly replaying: boolean;
}

/**
 * The lines a thread's timeline shows. A subscription's replay arrives in many frames: a thread on another machine
 * replays 400-650 frames over the Pen relay in 0.4-0.9 s (docs/lanes/remote-open-latency.md). Showing each one made rows
 * appear, re-measure and jump while the list kept re-pinning to its end (owner P0, 2026-12-04). Until thread_caught_up
 * the timeline keeps the lines it had when the subscription began (lines kept from an earlier view, or none), then
 * shows the caught-up lines in one paint, so the list opens once at its end and later lines append there.
 * A view whose subscription failed is not replaying: it shows every line it holds (an unreachable machine's error
 * turns caughtUp off on the same subscription, and holding its opening lines blanked the thread, owner bug 2026-12-11).
 */
export function useSettledLines(view: ThreadView | undefined): SettledLines {
  const [held, setHeld] = useState<{ threadId: string; subId: string | null; lines: readonly LogLine[] } | null>(null);
  if (!view) return { lines: NO_LINES, replaying: false };
  if (view.caughtUp || view.subscriptionError) return { lines: view.lines, replaying: false };
  if (held?.threadId === view.threadId && held.subId === view.subId) return { lines: held.lines, replaying: true };
  setHeld({ threadId: view.threadId, subId: view.subId, lines: view.lines });
  return { lines: view.lines, replaying: true };
}

function SkeletonAnswer() {
  return (
    <div aria-hidden="true" className="space-y-2.5">
      <span className="goat2-skeleton-bar h-3.5 w-full" />
      <span className="goat2-skeleton-bar h-3.5 w-11/12" />
      <span className="goat2-skeleton-bar h-3.5 w-3/5" />
    </div>
  );
}

/**
 * Stands in for a timeline whose history is still on its way (nothing kept to show yet). Its bars stand in the chat
 * column the rows will fill (CHAT_LANE_PADDING, then v1's `.chat-content-lane`), so the skeleton, the composer and the
 * loaded rows share both edges with the details card open or closed. An answer, the person's bubble and an answer, as a
 * conversation ends. The bars rest still and wait a beat, so a fast open never flashes them.
 */
export function TimelineReplaySkeleton() {
  const t = useWebT();
  return (
    <div role="status" aria-busy="true" aria-label={t("thread.loadingAria")} data-timeline-replay-skeleton="" className="flex w-full min-w-0 flex-1 flex-col justify-end pb-6" style={CHAT_LANE_PADDING}>
      <span className="sr-only">{t("thread.loading")}</span>
      <div className="chat-content-lane flex flex-col gap-6" data-goat-skeleton-delay="">
        <SkeletonAnswer />
        <div aria-hidden="true" className="ml-auto w-2/5">
          <span className="goat2-skeleton-bar h-10" style={{ borderRadius: "var(--radius-bubble)" }} />
        </div>
        <SkeletonAnswer />
      </div>
    </div>
  );
}
