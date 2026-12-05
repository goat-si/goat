import { useWebT } from "../../../../i18n/index.ts";
// Composer SnapShot button, active-composer delivery target, and live capture feedback strip (S4-08).
// Uses useSyncExternalStore + React 19 ref cleanup with zero useEffect/useMemo/useCallback hooks.
import { useRef } from "react";
import {
  captureDesktopSnapShot,
  dismissSnapShotFeedback,
  formatSnapShotShortcutLabel,
  getDesktopSnapShotPlatformInfo,
  openSnapShotPermissionSettings,
  registerActiveSnapShotComposer,
  useSnapShotUiState,
  type SnapShotCaptureSuccess,
} from "../../../../desktop/snapShot.ts";
import { CircleAlertIcon, SnapShotIcon, XIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";

export function ComposerSnapShotDeliveryTarget(props: {
  readonly onCaptured: (result: SnapShotCaptureSuccess) => void;
}) {
  const latestRef = useRef(props.onCaptured);
  latestRef.current = props.onCaptured;
  const mountRef = useRef((el: HTMLSpanElement | null) => {
    if (!el) return;
    return registerActiveSnapShotComposer((result) => latestRef.current(result));
  });
  return <span ref={mountRef.current} data-snapshot-delivery-target="true" hidden />;
}

export function ComposerSnapShotButton(props: {
  readonly canAttach: boolean;
  readonly onCaptured: (result: SnapShotCaptureSuccess) => void;
  readonly focusComposer: () => void;
}) {
  const t = useWebT();
  const ui = useSnapShotUiState();
  const platform = getDesktopSnapShotPlatformInfo();
  // Off until Settings > SnapShots > Enable SnapShots is on (desktop SnapShot settings, default enabled: false in
  // apps/desktop/src/snapShot/shortcut.ts). Owner 2026-12-05: no Take snapshot button by default; in a browser
  // (no desktop state) it never shows. GOAT 1 has no composer snapshot button at all.
  if (ui.state?.settings.enabled !== true) return null;
  const capturing = ui.status === "capturing" || ui.state?.capturing === true;
  const shortcutHint =
    platform.supported && ui.state.settings.shortcut
      ? formatSnapShotShortcutLabel(ui.state.settings.shortcut, platform.isMac)
      : "";

  const tooltipText = capturing
    ? t("composer.snapshotCapturingHint")
    : !platform.supported
      ? (platform.unsupportedReason ?? t("composer.snapshotUnsupported"))
      : shortcutHint
        ? t("composer.snapshotShortcut", { shortcut: shortcutHint })
        : t("composer.snapshotTake");

  const handleClick = () => {
    if (!props.canAttach || capturing) return;
    void captureDesktopSnapShot({ includeContext: false }).then((result) => {
      if (result.ok) {
        props.onCaptured(result);
        props.focusComposer();
      }
    });
  };

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            data-composer-snapshot-button="true"
            data-snapshot-capturing={capturing ? "true" : undefined}
            data-snapshot-supported={platform.supported ? "true" : "false"}
            disabled={!props.canAttach || capturing}
            onPointerDown={(event) => event.preventDefault()}
            onClick={handleClick}
            aria-label={t(capturing ? "composer.snapshotCapturing" : "composer.snapshotTake")}
            aria-busy={capturing || undefined}
            className={cn(
              capturing && "animate-pulse text-primary",
              !platform.supported && "opacity-70",
            )}
          />
        }
      >
        <SnapShotIcon />
      </TooltipTrigger>
      <TooltipPopup>{tooltipText}</TooltipPopup>
    </Tooltip>
  );
}

export function ComposerSnapShotFeedbackBanner(props: {
  readonly canAttach?: boolean;
  readonly onCaptured?: (result: SnapShotCaptureSuccess) => void;
  readonly focusComposer?: () => void;
}) {
  const t = useWebT();
  const ui = useSnapShotUiState();
  if (ui.status === "idle" || !ui.feedbackMessage) return null;

  const platform = getDesktopSnapShotPlatformInfo();
  const isError = ui.status === "error";
  const isCapturing = ui.status === "capturing";
  const isPermissionError = ui.errorCode === "SCREEN_RECORDING_PERMISSION_DENIED";
  const canRetry =
    props.canAttach !== false &&
    isError &&
    platform.supported &&
    ui.errorCode !== "UNSUPPORTED_PLATFORM" &&
    ui.errorCode !== "CAPTURE_BUSY";

  const handleRetry = () => {
    if (props.canAttach === false) return;
    void captureDesktopSnapShot({ includeContext: false }).then((result) => {
      if (result.ok) {
        props.onCaptured?.(result);
        props.focusComposer?.();
      }
    });
  };

  return (
    <div
      role={isError ? "alert" : "status"}
      data-composer-snapshot-feedback={ui.status}
      data-snapshot-error-code={ui.errorCode ?? undefined}
      className={cn(
        "mb-2 flex items-center justify-between gap-2 rounded-lg border px-2.5 py-1.5 text-xs",
        isError
          ? "border-destructive/35 bg-destructive/10 text-destructive"
          : isCapturing
            ? "border-primary/35 bg-primary/10 text-foreground"
            : "border-border/80 bg-muted/45 text-secondary-label",
      )}
    >
      <div className="flex min-w-0 items-center gap-1.5">
        {isError ? (
          <CircleAlertIcon className="size-3.5 shrink-0" aria-hidden="true" />
        ) : (
          <SnapShotIcon
            className={cn("size-3.5 shrink-0", isCapturing && "animate-pulse text-primary")}
            aria-hidden="true"
          />
        )}
        <span className="truncate">{ui.feedbackMessage}</span>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {isPermissionError ? (
          <button
            type="button"
            data-snapshot-open-settings="screen-recording"
            onClick={() => void openSnapShotPermissionSettings("screen-recording")}
            className="cursor-pointer rounded px-1.5 py-0.5 font-medium underline underline-offset-2 hover:opacity-85 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
          >
            {t("settings.snapshots.screenRecording.open")}
          </button>
        ) : null}
        {canRetry ? (
          <button
            type="button"
            data-snapshot-retry="true"
            onClick={handleRetry}
            className="cursor-pointer rounded px-1.5 py-0.5 font-medium underline underline-offset-2 hover:opacity-85 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
          >
            {t("status.action.retry")}
          </button>
        ) : null}
        {!isCapturing ? (
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            data-snapshot-dismiss="true"
            aria-label={t("settings.snapshots.feedback.dismissAria")}
            onClick={dismissSnapShotFeedback}
          >
            <XIcon className="size-3" />
          </Button>
        ) : null}
      </div>
    </div>
  );
}
