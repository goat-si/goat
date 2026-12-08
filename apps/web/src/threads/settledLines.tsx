import { useState } from "react";
import type { LogLine } from "../host/wire.ts";
import type { ThreadView } from "../host/store.ts";
import { useWebT } from "../i18n/index.ts";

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
 */
export function useSettledLines(view: ThreadView | undefined): SettledLines {
  const [held, setHeld] = useState<{ threadId: string; subId: string | null; lines: readonly LogLine[] } | null>(null);
  if (!view) return { lines: NO_LINES, replaying: false };
  if (view.caughtUp) return { lines: view.lines, replaying: false };
  if (held?.threadId === view.threadId && held.subId === view.subId) return { lines: held.lines, replaying: true };
  setHeld({ threadId: view.threadId, subId: view.subId, lines: view.lines });
  return { lines: view.lines, replaying: true };
}

/**
 * Stands in for a timeline whose history is still on its way (nothing kept to show yet). Its bars stand in the chat
 * column the rows will fill: the timeline's gutter plus ChatCanvas's lane insets (v1-entry.css
 * `.messages-timeline-scroll` in a chat canvas; the composer area's padding in ThreadMode), then v1's
 * `.chat-content-lane` (index.css: centred, capped at --chat-content-max-width), so the skeleton, the composer and the
 * loaded rows share both edges with the details card open or closed.
 */
export function TimelineReplaySkeleton() {
  const t = useWebT();
  return (
    <div role="status" aria-label={t("thread.loadingAria")} data-timeline-replay-skeleton="" className="flex w-full min-w-0 flex-1 flex-col justify-end pb-6" style={SKELETON_LANE_PADDING}>
      <span className="sr-only">{t("thread.loading")}</span>
      <div className="chat-content-lane flex flex-col gap-4">
        {[0, 1, 2].map((index) => (
          <div key={index} aria-hidden="true" className={index % 2 === 0 ? "ml-auto w-2/5 space-y-2" : "w-4/5 space-y-2"}>
            <span className="block h-3.5 w-full animate-pulse rounded bg-muted" />
            <span className="block h-3.5 w-3/4 animate-pulse rounded bg-muted" />
          </div>
        ))}
      </div>
    </div>
  );
}

/** The thread timeline's inline padding (cqi of the thread pane) plus the lane insets ChatCanvas sets. */
const SKELETON_LANE_PADDING = {
  boxSizing: "border-box",
  paddingInlineStart: "calc(clamp(16px, 4.5cqi, 48px) + var(--chat-lane-inset-start, 0px))",
  paddingInlineEnd: "calc(clamp(16px, 4.5cqi, 48px) + var(--chat-lane-inset-end, 0px))",
} as const;
