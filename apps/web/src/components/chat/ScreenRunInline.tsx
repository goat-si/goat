// Single-line `goat_screen_run` row icon & inline summary for TimelineWorkEntryRow:
// replaces the leading goat-horn icon with the bespoke Browser / Computer / Phone SVG
// and keeps target, tense-aware verb, action count, and single duration on ONE flush row.
import type { ScreenRunMeta } from "@goat2/contracts-rs";
import { Fragment, use, useState } from "react";
import { SurfaceUseIcon } from "../icons/SurfaceUseIcons.tsx";
import { localizeDurationText } from "../../durationText.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { screenOutcomeLabel, screenSubjectLabel } from "../../timeline/screenCellRow.ts";
import { NativeAppIcon } from "./TimelineToolActivityIcon";
import { TimelineRowCtx } from "./timelineRowContext";
import {
  deriveSurfaceActivity,
  inferScreenRunSurface,
  primarySurfaceIconTarget,
  surfaceActivityVerbKey,
} from "../../timeline/surfaceActivityChips.ts";
import { markSurfaceIconFailed, useSurfaceIconUrl } from "../../timeline/surfaceIconUrl.ts";

const GENERIC_SCREEN_TITLES = new Set(["screen tool", "goat_screen_run"]);

export function formatScreenRunDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const mins = Math.floor(seconds / 60);
  const rem = Math.round(seconds % 60);
  return rem === 0 ? `${mins}m` : `${mins}m ${rem}s`;
}

const loadedSurfaceIconUrls = new Set<string>();

function SurfaceHashImageIcon({
  iconHash,
  url,
  surface,
  fallback,
}: {
  readonly iconHash: string;
  readonly url: string;
  readonly surface: "browser" | "computer" | "phone";
  readonly fallback: React.ReactNode;
}) {
  const [loadedUrl, setLoadedUrl] = useState<string | null>(() =>
    loadedSurfaceIconUrls.has(url) ? url : null,
  );
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const ready = loadedUrl === url && failedUrl !== url;

  return (
    <span className="relative inline-flex size-4 shrink-0 items-center justify-center">
      {!ready ? fallback : null}
      {failedUrl !== url ? (
        <img
          src={url}
          alt=""
          aria-hidden="true"
          loading="lazy"
          decoding="async"
          referrerPolicy="no-referrer"
          data-surface-real-icon={ready ? surface : undefined}
          className={
            ready
              ? "block size-4 shrink-0 rounded-[3px] object-contain"
              : "pointer-events-none absolute inset-0 size-4 opacity-0"
          }
          onLoad={() => {
            loadedSurfaceIconUrls.add(url);
            setLoadedUrl(url);
          }}
          onError={() => {
            loadedSurfaceIconUrls.delete(url);
            setFailedUrl(url);
            markSurfaceIconFailed(iconHash);
          }}
        />
      ) : null}
    </span>
  );
}

export function ScreenRunRowIcon({
  screenRun,
}: {
  readonly screenRun: ScreenRunMeta;
}) {
  const target = primarySurfaceIconTarget(screenRun);
  const surfaceIconUrl = useSurfaceIconUrl(target.iconHash);
  const rowCtx = use(TimelineRowCtx);
  const fallback = (
    <SurfaceUseIcon
      surface={target.surface}
      aria-hidden="true"
      className="block size-3.5 shrink-0 opacity-75 light:brightness-60"
    />
  );

  if (target.iconHash && surfaceIconUrl) {
    return (
      <SurfaceHashImageIcon
        key={surfaceIconUrl}
        iconHash={target.iconHash}
        url={surfaceIconUrl}
        surface={target.surface}
        fallback={fallback}
      />
    );
  }

  if (
    target.surface === "computer" &&
    rowCtx?.activeThreadEnvironmentId &&
    (target.bundleId || target.appName)
  ) {
    const appRef = target.bundleId
      ? ({ _tag: "app-id", appId: target.bundleId } as const)
      : ({ _tag: "display-name", displayName: target.appName ?? "" } as const);
    return (
      <NativeAppIcon
        environmentId={rowCtx.activeThreadEnvironmentId}
        app={appRef}
        className="block size-4 shrink-0 rounded-[3px]"
        bare
        fallback={fallback}
      />
    );
  }

  return (
    <span className="inline-flex size-4 shrink-0 items-center justify-center">
      {fallback}
    </span>
  );
}

export function ScreenRunInlineSummary({
  screenRun,
  outcome,
  fallbackTitle,
}: {
  readonly screenRun: ScreenRunMeta;
  readonly outcome?: string | undefined;
  readonly fallbackTitle?: string | undefined;
}) {
  const t = useWebT();
  const locale = useWebLocale();
  const activity = deriveSurfaceActivity(screenRun);
  const running = screenRun.status === "running";
  const rawTitle = screenRun.title?.trim();
  const customTitle =
    rawTitle && !GENERIC_SCREEN_TITLES.has(rawTitle.toLowerCase()) ? rawTitle : undefined;

  const actionCount =
    typeof screenRun.actionCount === "number" && screenRun.actionCount > 0
      ? screenRun.actionCount
      : undefined;
  const hideSubsecondRunningDuration =
    running && typeof screenRun.durationMs === "number" && screenRun.durationMs < 1000;
  const duration =
    !hideSubsecondRunningDuration &&
    typeof screenRun.durationMs === "number" &&
    Number.isFinite(screenRun.durationMs) &&
    screenRun.durationMs >= 0
      ? localizeDurationText(formatScreenRunDuration(screenRun.durationMs), locale)
      : undefined;

  const errorCode = screenRun.errorCode?.trim() || undefined;
  const nonConfirmedOutcome =
    outcome && outcome !== "confirmed" && outcome !== errorCode ? outcome : undefined;

  const primaryChip = activity?.chips.at(-1);
  const primaryActionKey = primaryChip?.actionKey ?? activity?.primaryActionKey ?? null;
  const primaryVerbLabel =
    primaryActionKey !== null ? t(surfaceActivityVerbKey(primaryActionKey, running)) : null;

  const hasTargets = activity !== null && activity.chips.length > 0;

  return (
    <span
      data-screen-run-inline=""
      data-screen-surface={activity?.primarySurface ?? inferScreenRunSurface(screenRun)}
      data-screen-activity-state={running ? "running" : "done"}
      className="inline-flex min-w-0 flex-1 items-baseline gap-1.5 overflow-hidden text-work-log"
    >
      {running ? (
        <span
          aria-hidden="true"
          data-screen-activity-live-dot=""
          className="inline-block size-1.5 shrink-0 self-center rounded-full bg-foreground/75 motion-safe:animate-pulse"
        />
      ) : null}

      {hasTargets ? (
        <span className="inline-flex min-w-0 items-baseline gap-1.5 overflow-hidden">
          {activity.chips.map((chip, index) => (
            <Fragment key={`${chip.targetKind}:${chip.targetLabel}:${index}`}>
              {index > 0 ? (
                <span aria-hidden="true" className="shrink-0 text-muted-foreground/60">
                  ,
                </span>
              ) : null}
              <span
                data-screen-target-kind={chip.targetKind}
                data-screen-surface={chip.surface}
                data-screen-activity-state={chip.running ? "running" : "done"}
                {...(chip.bundleId ? { "data-screen-target-bundle-id": chip.bundleId } : {})}
                className="min-w-0 truncate font-medium text-secondary-label"
              >
                {screenSubjectLabel(chip.targetLabel, locale)}
              </span>
            </Fragment>
          ))}
          {activity.overflowTargetCount > 0 ? (
            <span
              data-screen-target-overflow={activity.overflowTargetCount}
              className="shrink-0 text-muted-foreground tabular-nums"
            >
              {`+${activity.overflowTargetCount}`}
            </span>
          ) : null}
          {primaryVerbLabel !== null ? (
            <>
              <span aria-hidden="true" className="shrink-0 text-muted-foreground/60">
                ·
              </span>
              <span
                data-screen-activity-action={primaryActionKey ?? undefined}
                className="shrink-0 text-muted-foreground"
              >
                {primaryVerbLabel}
              </span>
            </>
          ) : null}
        </span>
      ) : primaryVerbLabel !== null ? (
        <span className="inline-flex min-w-0 items-baseline gap-1.5 overflow-hidden">
          {customTitle ? (
            <>
              <span
                data-screen-run-title=""
                className="min-w-0 truncate font-medium text-secondary-label"
              >
                {customTitle}
              </span>
              <span aria-hidden="true" className="shrink-0 text-muted-foreground/60">
                ·
              </span>
            </>
          ) : null}
          <span
            data-screen-activity-action={primaryActionKey ?? undefined}
            className="shrink-0 text-muted-foreground"
          >
            {primaryVerbLabel}
          </span>
        </span>
      ) : (
        <span className="min-w-0 truncate text-secondary-label/85">
          {customTitle ?? fallbackTitle ?? t(surfaceActivityVerbKey("observing", running))}
        </span>
      )}

      {actionCount !== undefined ? (
        <>
          <span aria-hidden="true" className="shrink-0 text-muted-foreground/50">
            ·
          </span>
          <span
            data-screen-run-action-count={actionCount}
            className="shrink-0 text-muted-foreground tabular-nums"
          >
            {actionCount === 1
              ? t("screenCell.actionCountSingular")
              : t("screenCell.actionCountPlural", { count: actionCount })}
          </span>
        </>
      ) : null}

      {duration !== undefined ? (
        <>
          <span aria-hidden="true" className="shrink-0 text-muted-foreground/50">
            ·
          </span>
          <span
            data-screen-run-duration=""
            className="shrink-0 text-muted-foreground tabular-nums"
          >
            {duration}
          </span>
        </>
      ) : null}

      {errorCode !== undefined ? (
        <span
          data-screen-run-error={errorCode}
          className="shrink-0 rounded-sm bg-destructive/10 px-1.5 text-xs text-destructive"
        >
          {errorCode}
        </span>
      ) : nonConfirmedOutcome !== undefined ? (
        <span
          data-screen-outcome={nonConfirmedOutcome}
          className="shrink-0 rounded-sm bg-muted px-1.5 text-xs text-muted-foreground"
        >
          {screenOutcomeLabel(nonConfirmedOutcome, locale)}
        </span>
      ) : null}
    </span>
  );
}
