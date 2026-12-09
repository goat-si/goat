import { use } from "react";
import { SurfaceUseIcon } from "../../../../components/icons/SurfaceUseIcons.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { ClockIcon } from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import {
  deriveSurfaceActivity,
  surfaceActivityVerbKey,
} from "../../goat2/timeline/surfaceActivityChips.ts";
import { ToolRowDecorationsContext } from "../../goat2/timeline/toolRowDecorations.ts";
import { SurfaceActivityChip } from "./SurfaceActivityChip.tsx";

const GENERIC_SCREEN_TITLES = new Set(["screen tool", "goat_screen_run"]);

function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const mins = Math.floor(seconds / 60);
  const rem = Math.round(seconds % 60);
  return rem === 0 ? `${mins}m` : `${mins}m ${rem}s`;
}

// Seam: compact safe metadata & live 3-Use activity strip under a `goat_screen_run` row showing
// Browser site chips, Computer app chips, and Phone device/app chips with tense-aware action verbs,
// plus action count, receipt step pills, duration, error badge, and expanded per-call log.
export function ScreenRunMetaStrip({
  itemId,
  expanded = false,
}: {
  readonly itemId: string | undefined;
  readonly expanded?: boolean;
}) {
  const t = useWebT();
  const screenRun = use(ToolRowDecorationsContext).get(itemId ?? "")?.screenRun;
  if (screenRun === undefined) return null;

  const hasCalls = Boolean(screenRun.calls && screenRun.calls.length > 0);
  const activity = deriveSurfaceActivity(screenRun);
  const rawTitle = screenRun.title?.trim();
  // When `calls` receipts are present, TimelineWorkEntryRow already displays the row title via
  // screenRunPresentation; omit the duplicate title in the chip strip below it.
  const title =
    !hasCalls && rawTitle && !GENERIC_SCREEN_TITLES.has(rawTitle.toLowerCase())
      ? rawTitle
      : undefined;
  const steps =
    !hasCalls && screenRun.steps && screenRun.steps.length > 0
      ? screenRun.steps
      : !hasCalls && screenRun.action?.trim()
        ? [screenRun.action.trim()]
        : [];
  const actionCount =
    typeof screenRun.actionCount === "number" && screenRun.actionCount > 0
      ? screenRun.actionCount
      : undefined;
  const hideSubsecondRunningDuration =
    screenRun.status === "running" &&
    typeof screenRun.durationMs === "number" &&
    screenRun.durationMs < 1000;
  const duration =
    !hideSubsecondRunningDuration &&
    typeof screenRun.durationMs === "number" &&
    Number.isFinite(screenRun.durationMs) &&
    screenRun.durationMs >= 0
      ? formatDuration(screenRun.durationMs)
      : undefined;
  const errorCode = screenRun.errorCode?.trim() || undefined;

  const showPrimaryStrip =
    title !== undefined ||
    (activity !== null &&
      (activity.chips.length > 0 || activity.primaryActionKey !== null)) ||
    steps.length > 0 ||
    actionCount !== undefined ||
    duration !== undefined ||
    errorCode !== undefined;

  const showExpandedCalls = expanded && hasCalls;

  if (!showPrimaryStrip && !showExpandedCalls) {
    return null;
  }

  return (
    <div
      className="ms-7 mt-1 flex min-w-0 flex-col gap-1"
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => event.stopPropagation()}
    >
      {showPrimaryStrip ? (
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

          {activity !== null && activity.chips.length > 0 ? (
            <>
              {activity.chips.map((chip, index) => (
                <SurfaceActivityChip
                  key={`${chip.targetKind}:${chip.targetLabel}:${index}`}
                  chip={chip}
                />
              ))}
              {activity.overflowTargetCount > 0 ? (
                <span
                  data-screen-target-overflow={activity.overflowTargetCount}
                  className="shrink-0 text-xs text-muted-foreground tabular-nums"
                >
                  {`+${activity.overflowTargetCount}`}
                </span>
              ) : null}
            </>
          ) : activity !== null && activity.primaryActionKey !== null ? (
            <span
              data-screen-surface={activity.primarySurface}
              data-screen-activity-state={activity.running ? "running" : "done"}
              data-screen-activity-action={activity.primaryActionKey}
              className="inline-flex items-center gap-1.5 rounded-md border border-border/75 bg-muted/45 px-2 py-0.5 text-xs leading-4 text-foreground/90"
            >
              {activity.running ? (
                <span
                  aria-hidden="true"
                  data-screen-activity-live-dot=""
                  className="size-1.5 shrink-0 rounded-full bg-foreground/75 motion-safe:animate-pulse"
                />
              ) : null}
              <SurfaceUseIcon
                surface={activity.primarySurface}
                aria-hidden="true"
                className="size-3.5 shrink-0 text-muted-foreground"
              />
              <span>
                {t(surfaceActivityVerbKey(activity.primaryActionKey, activity.running))}
              </span>
            </span>
          ) : null}

          {actionCount !== undefined ? (
            <span
              data-screen-run-action-count={actionCount}
              className="shrink-0 tabular-nums"
            >
              {actionCount === 1
                ? t("screenCell.actionCountSingular")
                : t("screenCell.actionCountPlural", { count: actionCount })}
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
      ) : null}

      {showExpandedCalls && screenRun.calls ? (
        <div
          className="flex flex-col gap-0.5 text-xs text-muted-foreground tabular-nums"
          data-screen-run-calls=""
        >
          {screenRun.calls.map((call, index) => (
            <div key={index}>
              {call.method} · {call.outcome} · {formatDuration(call.durationMs)}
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
