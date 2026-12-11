import { useWebT } from "../../i18n/index.ts";
import { Spinner } from "../ui/spinner";
import type { TimelineHistoryChrome } from "./useEarlierHistoryPrefetch";

/**
 * The top of a timeline with earlier turns. Scrolling up loads them by itself (useEarlierHistoryPrefetch), so a
 * scrollable list shows only a spinner while a page loads, and the error with Retry when one failed. Its Load
 * earlier button stays in the tab order for keyboard and screen reader users and appears when focused; a list too
 * short to scroll shows it, since no upward scroll can ask there. Idle, loading and done share one fixed-height
 * slot, so nothing above the row being read changes height when a page lands.
 */
export function TimelineHistoryControl(props: TimelineHistoryChrome) {
  const t = useWebT();
  const state = props.loading
    ? "loading"
    : props.error !== null
      ? "error"
      : props.hasMoreHistory
        ? "idle"
        : "done";
  if (state === "done" && !props.keepSlot) {
    return null;
  }
  return (
    <div className="messages-timeline-row-frame">
      <div
        className="chat-content-lane flex min-h-8 flex-col items-center justify-center pb-2"
        data-timeline-history={state}
      >
        {state === "loading" ? (
          <p role="status" className="flex h-6 items-center gap-2 text-muted-foreground text-xs">
            <span aria-hidden="true" className="inline-flex">
              <Spinner size="xs" tone="muted" />
            </span>
            <span>{t("timeline.history.loadingEarlier")}</span>
          </p>
        ) : null}
        {state === "error" ? (
          <p role="alert" className="flex min-h-6 flex-wrap items-center justify-center gap-x-2 text-center text-xs">
            <span className="text-muted-foreground">{props.error}</span>
            {props.hasMoreHistory ? (
              <button
                type="button"
                aria-label={t("timeline.history.retryLabel")}
                onClick={() => props.onLoadEarlier()}
                className="cursor-pointer rounded-sm px-1 text-foreground underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
              >
                {t("timeline.history.retry")}
              </button>
            ) : null}
          </p>
        ) : null}
        {state === "idle" ? (
          <button
            type="button"
            onClick={() => props.onLoadEarlier()}
            className={
              "flex h-6 w-full cursor-pointer items-center gap-3 text-muted-foreground text-xs hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring" +
              (props.scrollable ? " sr-only focus-visible:not-sr-only" : "")
            }
          >
            <span aria-hidden="true" className="h-px flex-1 bg-border/70" />
            <span className="shrink-0">{t("timeline.history.loadEarlier")}</span>
            <span aria-hidden="true" className="h-px flex-1 bg-border/70" />
          </button>
        ) : null}
      </div>
    </div>
  );
}
