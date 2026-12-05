import { useWebT } from "../../../../i18n/index.ts";
// Seam: compact GOAT 1-style safe metadata strip under a `goat_screen_run` row showing
// the preserved cell title, bound app/tab target chips, action count, receipt step pills,
// duration badge, and error code badge when present.
import { use } from "react";
import { ClockIcon, GlobeIcon, MonitorIcon } from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import { ToolRowDecorationsContext } from "../../goat2/timeline/toolRowDecorations.ts";

const GENERIC_SCREEN_TITLES = new Set(["screen tool", "goat_screen_run"]);

function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const mins = Math.floor(seconds / 60);
  const rem = Math.round(seconds % 60);
  return rem === 0 ? `${mins}m` : `${mins}m ${rem}s`;
}

export function ScreenRunMetaStrip({ itemId, expanded = false }: { readonly itemId: string | undefined; readonly expanded?: boolean }) {
  const t = useWebT();
  const screenRun = use(ToolRowDecorationsContext).get(itemId ?? "")?.screenRun;
  if (screenRun === undefined) return null;

  if (screenRun.calls?.length) {
    if (!expanded) return null;
    return <div className="ms-7 mt-1 text-xs text-muted-foreground" data-screen-run-calls="">
      {screenRun.calls.map((call, index) => <div key={index}>
        {call.method} · {call.outcome} · {formatDuration(call.durationMs)}
        {call.errorCode ? ` · ${call.errorCode} · ${t(call.errorCode === "screen_paused" ? "chat.screenResume" : "chat.screenInspect")}` : ""}
      </div>)}
    </div>;
  }
  const rawTitle = screenRun.title?.trim();
  const title =
    rawTitle && !GENERIC_SCREEN_TITLES.has(rawTitle.toLowerCase()) ? rawTitle : undefined;
  const targets = screenRun.targets ?? [];
  const steps =
    screenRun.steps && screenRun.steps.length > 0
      ? screenRun.steps
      : screenRun.action?.trim()
        ? [screenRun.action.trim()]
        : [];
  const actionCount =
    typeof screenRun.actionCount === "number" && screenRun.actionCount > 0
      ? screenRun.actionCount
      : undefined;
  const duration =
    typeof screenRun.durationMs === "number" &&
    Number.isFinite(screenRun.durationMs) &&
    screenRun.durationMs >= 0
      ? formatDuration(screenRun.durationMs)
      : undefined;
  const errorCode = screenRun.errorCode?.trim() || undefined;

  if (
    title === undefined &&
    targets.length === 0 &&
    steps.length === 0 &&
    actionCount === undefined &&
    duration === undefined &&
    errorCode === undefined
  ) {
    return null;
  }

  return (
    <div
      className="ms-7 mt-1 flex min-w-0 flex-wrap items-center gap-1.5 text-2xs text-muted-foreground"
      data-screen-run-meta=""
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      {title !== undefined ? (
        <span
          data-screen-run-title=""
          className="min-w-0 truncate font-medium text-foreground/90"
        >
          {title}
        </span>
      ) : null}

      {targets.map((target, index) => {
        const isApp = target.kind === "app";
        return (
          <span
            key={`${target.kind}:${target.label}:${index}`}
            data-screen-target-kind={target.kind}
            {...(isApp && target.bundleId ? { "data-screen-target-bundle-id": target.bundleId } : {})}
            className="inline-flex max-w-[16rem] items-center gap-1 rounded-sm border border-border/70 bg-muted/50 px-1.5 py-0.5 text-2xs text-foreground/85"
          >
            {isApp ? (
              <MonitorIcon aria-hidden="true" className="size-3 shrink-0 text-muted-foreground" />
            ) : (
              <GlobeIcon aria-hidden="true" className="size-3 shrink-0 text-muted-foreground" />
            )}
            <span className="truncate">{target.label}</span>
          </span>
        );
      })}

      {actionCount !== undefined ? (
        <span data-screen-run-action-count={actionCount} className="shrink-0 tabular-nums">
          {`${actionCount} ${actionCount === 1 ? "action" : "actions"}`}
        </span>
      ) : null}

      {steps.map((step, index) => (
        <span
          key={`${step}-${index}`}
          data-screen-run-step={step}
          className="inline-flex shrink-0 items-center rounded-sm bg-muted/60 px-1.5 py-0.5 font-mono text-2xs text-muted-foreground"
        >
          {step}
        </span>
      ))}

      {duration !== undefined ? (
        <span
          data-screen-run-duration=""
          className="inline-flex shrink-0 items-center gap-0.5 tabular-nums"
        >
          <ClockIcon aria-hidden="true" className="size-3" />
          {duration}
        </span>
      ) : null}

      {errorCode !== undefined ? (
        <Badge size="sm" variant="error" data-screen-run-error={errorCode}>
          {errorCode}
        </Badge>
      ) : null}
    </div>
  );
}
