import { use } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import { Badge } from "../../../components/ui/badge";
import { ToolRowDecorationsContext } from "../../goat2/timeline/toolRowDecorations.ts";
import { formatScreenRunDuration } from "./ScreenRunInline.tsx";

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

  if (!showDetailHeader && !hasCalls) {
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
              {call.method} · {call.outcome} · {formatScreenRunDuration(call.durationMs)}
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
    </div>
  );
}
