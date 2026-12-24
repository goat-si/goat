import { Suspense, lazy, use } from "react";
import { localizeDurationText } from "../../durationText.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { screenOutcomeLabel } from "../../timeline/screenCellRow.ts";
import { Badge } from "../ui/badge";
import { ToolRowDecorationsContext } from "../../timeline/toolRowDecorations.ts";
import { useTimelineThreadId } from "../../timeline/threadContext.ts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { TimelineRowCtx } from "./timelineRowContext";
import { formatScreenRunDuration } from "./ScreenRunInline.tsx";

const LazyProofTimelineCard = lazy(() => import("../../timeline/ProofTimelineCard.tsx"));

const GENERIC_SCREEN_TITLES = new Set(["screen tool", "goat_screen_run"]);

// Seam: expanded-only details beneath a `goat_screen_run` row (per-call receipts, custom title,
// steps, and error recovery hints). Collapsed rows stay strictly on one flush line with no
// indented second-line strip.
export function ScreenRunMetaStrip({
  itemId,
  expanded = false,
}: {
  readonly itemId: string | undefined;
  readonly expanded?: boolean;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const threadId = useTimelineThreadId();
  const rowCtx = use(TimelineRowCtx);
  const screenRun = use(ToolRowDecorationsContext).get(itemId ?? "")?.screenRun;
  if (!expanded || screenRun === undefined) return null;

  const hasCalls = Boolean(screenRun.calls && screenRun.calls.length > 0);
  const rawTitle = screenRun.title?.trim();
  const title =
    rawTitle && !GENERIC_SCREEN_TITLES.has(rawTitle.toLowerCase()) ? rawTitle : undefined;
  const steps =
    !hasCalls && screenRun.steps && screenRun.steps.length > 0
      ? screenRun.steps
      : !hasCalls && screenRun.action?.trim()
        ? [screenRun.action.trim()]
        : [];
  const errorCode = screenRun.errorCode?.trim() || undefined;

  const showDetailHeader =
    title !== undefined || steps.length > 0 || errorCode !== undefined;
  const envId = rowCtx?.activeThreadEnvironmentId;
  const isRemoteThread =
    typeof envId === "string" && envId.length > 0 && envId !== GOAT2_ENVIRONMENT_ID && envId !== "local";
  const proofCellId =
    threadId && screenRun.cellId && screenRun.status !== "running" && !isRemoteThread
      ? screenRun.cellId
      : null;

  if (!showDetailHeader && !hasCalls && !proofCellId) {
    return null;
  }

  return (
    <div
      className="ms-7 mt-1 flex min-w-0 flex-col gap-1"
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      {showDetailHeader ? (
        <div
          className="flex min-w-0 flex-wrap items-center gap-1.5 text-xs text-muted-foreground"
          data-screen-run-meta=""
        >
          {title !== undefined ? (
            <span
              data-screen-run-title=""
              className="min-w-0 truncate font-medium text-foreground/90"
            >
              {title}
            </span>
          ) : null}

          {steps.map((step, index) => (
            <span
              key={`${step}-${index}`}
              data-screen-run-step={step}
              className="inline-flex shrink-0 items-center rounded-sm bg-muted/60 px-1.5 py-0.5 font-mono text-xs text-muted-foreground"
            >
              {step}
            </span>
          ))}

          {errorCode !== undefined ? (
            <Badge size="sm" variant="error" data-screen-run-error={errorCode}>
              {errorCode}
            </Badge>
          ) : null}
        </div>
      ) : null}

      {hasCalls && screenRun.calls ? (
        <div
          className="flex flex-col gap-0.5 text-xs text-muted-foreground tabular-nums"
          data-screen-run-calls=""
        >
          {screenRun.calls.map((call, index) => (
            <div key={index}>
              {call.method} · {screenOutcomeLabel(call.outcome, locale)} ·{" "}
              {localizeDurationText(formatScreenRunDuration(call.durationMs), locale)}
              {call.errorCode
                ? ` · ${call.errorCode} · ${t(
                    call.errorCode === "screen_paused"
                      ? "chat.screenResume"
                      : "chat.screenInspect",
                  )}`
                : ""}
            </div>
          ))}
        </div>
      ) : null}
      {proofCellId && threadId ? (
        <Suspense fallback={null}>
          <LazyProofTimelineCard
            threadId={threadId}
            cellId={proofCellId}
            isRemoteThread={isRemoteThread}
          />
        </Suspense>
      ) : null}
    </div>
  );
}
