import "../motion/microMotion.css";
import { useState } from "react";
import type { LogLine } from "../host/wire.ts";
import type { ThreadView } from "../host/store.ts";
import { useWebT } from "../i18n/index.ts";
import { CHAT_LANE_PADDING } from "../surfaces.ts";

const NO_LINES: readonly LogLine[] = [];

export interface SettledLines {
  readonly lines: readonly LogLine[];
  /** The view's subscription is replaying (thread_caught_up has not come yet). */
  readonly replaying: boolean;
}

/** Hold the opening lines until thread_caught_up to avoid scroll jumps across hundreds of Pen frames
 * (docs/lanes/remote-open-latency.md). Errors also clear caughtUp, so show all available lines on failure. */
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

/** Match the chat column with or without the details card, and delay the skeleton to avoid flashing on fast opens. */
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
