import { useEffect, useRef, useState } from "react";
import {
  desktopReleasePageUrl,
  useDesktopUpdates,
  type DesktopUpdatesStore,
} from "../desktop/desktopUpdates.ts";
import type { AppliedDesktopUpdateInfo, DesktopUpdateState } from "../env.d.ts";
import { useWebT, webT } from "../i18n/index.ts";
import {
  AlertDialog,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { ChevronRightIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { BootBelow, BootStage } from "../shell/BootScreen.tsx";
import { toastManager } from "../components/ui/toast";
import { UpdateReadyBanner } from "./UpdateReadyBanner.tsx";

const BANNER_CLICK_GUARD_MS = 500;
const OVERLAY_ELAPSED_REVEAL_S = 5;
const OVERLAY_STALLED_REVEAL_S = 15;

export function showUpdateAppliedToast(
  applied: AppliedDesktopUpdateInfo,
  onWhatsChanged?: () => void,
): void {
  toastManager.add({
    type: "success",
    title: webT("desktop.updates.updatedToastTitle", { version: applied.targetVersion }),
    description: webT("desktop.updates.updatedToastDescription"),
    timeout: 8_000,
    ...(onWhatsChanged
      ? {
          actionProps: {
            children: webT("desktop.updates.updatedToastAction"),
            onClick: onWhatsChanged,
          },
        }
      : {}),
  });
}

function restartStepKey(state: DesktopUpdateState):
  | "desktop.updates.restartStepPausing"
  | "desktop.updates.restartStepFlushing"
  | "desktop.updates.restartStepHelpers"
  | "desktop.updates.restartStepSwapping"
  | "desktop.updates.restartStepRelaunching" {
  if (state.status === "relaunching") return "desktop.updates.restartStepRelaunching";
  if (state.status === "restarting_swapping") return "desktop.updates.restartStepSwapping";
  switch (state.restart?.stoppingStep) {
    case "flushing_threads":
      return "desktop.updates.restartStepFlushing";
    case "closing_helpers":
      return "desktop.updates.restartStepHelpers";
    case "swapping":
      return "desktop.updates.restartStepSwapping";
    case "pausing_runs":
    default:
      return "desktop.updates.restartStepPausing";
  }
}

type InstallAnswer = "force" | "when-work-finishes" | "ui-only";

/** One answer as a 2-line row: what it is called and what it does to the work, the app and the host core. */
function AnswerRow({
  title,
  body,
  disabled = false,
  onChoose,
  ...marks
}: {
  readonly title: string;
  readonly body: string;
  readonly disabled?: boolean;
  readonly onChoose: () => void;
  readonly "data-slot"?: string;
  readonly "data-restart-confirm": InstallAnswer;
}) {
  return (
    <button
      type="button"
      aria-disabled={disabled || undefined}
      onClick={disabled ? undefined : onChoose}
      className="flex w-full items-center gap-3 px-3 py-2.5 text-left outline-none hover:bg-muted/50 focus-visible:bg-muted/50 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring aria-disabled:cursor-default aria-disabled:hover:bg-transparent"
      {...marks}
    >
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className={disabled ? "text-[13px] font-semibold text-muted-foreground" : "text-[13px] font-semibold text-foreground"}>{title}</span>
        <span className="text-xs leading-[1.4] text-muted-foreground">{body}</span>
      </span>
      <ChevronRightIcon className={disabled ? "invisible size-3.5 shrink-0" : "size-3.5 shrink-0 text-muted-foreground"} aria-hidden />
    </button>
  );
}

/**
 * Asks what happens to running work before an update restarts anything ("restarting_confirm_active"). Every answer says
 * what it does to the host core, so none leaves it on the old version unannounced.
 * Safe Focus Rule: initial focus (data-slot="dialog-action") lands on waiting, never on an answer that stops work.
 */
export function RestartActiveWorkDialog({
  store,
}: {
  readonly store?: DesktopUpdatesStore;
} = {}) {
  const desktop = useDesktopUpdates(store);
  const t = useWebT();
  const state = desktop.state;
  const open = state?.status === "restarting_confirm_active";
  if (!open || state === null) return null;

  const targetVersion = state.stagedVersion ?? state.downloadedVersion ?? state.availableVersion ?? state.currentVersion;
  const count = state.restart?.activeWorkCount ?? null;
  const description =
    count === null
      ? t("desktop.updates.confirmActiveUnknown")
      : count === 1
        ? t("desktop.updates.confirmActiveOne")
        : t("desktop.updates.confirmActiveOther", { count });
  const appOnly = state.restart?.uiOnlyAvailable === true;
  const answer = (mode: InstallAnswer | "cancel") => () => {
    void desktop.installUpdate({ mode });
  };

  return (
    <AlertDialog open={open} onOpenChange={(nextOpen) => (nextOpen ? undefined : answer("cancel")())}>
      <AlertDialogPopup data-restart-active-work-dialog="" className="max-w-md">
        <AlertDialogHeader>
          <AlertDialogTitle className="text-base">
            {t("desktop.updates.confirmActiveTitle", { version: targetVersion })}
          </AlertDialogTitle>
          <AlertDialogDescription className="text-sm">{description}</AlertDialogDescription>
        </AlertDialogHeader>
        <div className="px-5 pb-4">
          <div className="divide-y divide-[var(--goat2-overlay-divider)] overflow-hidden rounded-lg border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)]">
            <AnswerRow
              data-restart-confirm="force"
              title={t("desktop.updates.choiceStopTitle")}
              body={t("desktop.updates.choiceStopBody")}
              onChoose={answer("force")}
            />
            <AnswerRow
              data-slot="dialog-action"
              data-restart-confirm="when-work-finishes"
              title={t("desktop.updates.choiceWaitTitle")}
              body={t("desktop.updates.choiceWaitBody")}
              onChoose={answer("when-work-finishes")}
            />
            <AnswerRow
              data-restart-confirm="ui-only"
              title={t("desktop.updates.choiceAppOnlyTitle")}
              body={t(appOnly ? "desktop.updates.choiceAppOnlyBody" : "desktop.updates.choiceAppOnlyUnavailable")}
              disabled={!appOnly}
              onChoose={answer("ui-only")}
            />
          </div>
        </div>
        <AlertDialogFooter>
          <Button type="button" size="sm" variant="outline" data-restart-confirm-cancel="" onClick={answer("cancel")}>
            {t("fleetUpdates.dialog.cancel")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}

/**
 * Full-window restart screen shown while stopping active work / swapping / relaunching. It is the boot surface
 * (shell/BootScreen.tsx: shell background, GOAT mark, hairline), so the restart and the relaunched window's
 * first frames read as one screen.
 * Steps: 0-500ms live copy -> >5s elapsed counter + Cancel -> >15s Escape Hatch bar.
 */
export function RestartProgressOverlay({
  store,
  nowMs = Date.now,
}: {
  readonly store?: DesktopUpdatesStore;
  readonly nowMs?: () => number;
} = {}) {
  const desktop = useDesktopUpdates(store);
  const t = useWebT();
  const state = desktop.state;
  const active =
    state !== null &&
    (state.status === "restarting_stopping_work" ||
      state.status === "restarting_swapping" ||
      state.status === "relaunching");

  const startedAtMs = state?.restart?.startedAtMs ?? null;
  const [elapsedSeconds, setElapsedSeconds] = useState(0);

  const canCancel =
    state !== null &&
    state.status === "restarting_stopping_work" &&
    state.restart?.stoppingStep !== "closing_helpers";

  // oxlint-disable-next-line goat/react-effect-budget -- drives live 1s elapsed ticker and Escape cancellation only while restart overlay is active
  useEffect(() => {
    if (!active || startedAtMs === null) {
      setElapsedSeconds(0);
      return;
    }
    const tick = () => {
      setElapsedSeconds(Math.max(0, Math.floor((nowMs() - startedAtMs) / 1000)));
    };
    tick();
    const stopTicking = visibleInterval(tick, 1000);
    const onKeyDown = (event: KeyboardEvent) => {
      containTab(event);
      if (event.key === "Escape" && canCancel) {
        event.preventDefault();
        void desktop.installUpdate({ mode: "cancel" });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      stopTicking();
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [active, startedAtMs, canCancel, desktop, nowMs]);

  if (!active || state === null) return null;

  const stalled = state.restart?.stalled === true || elapsedSeconds >= OVERLAY_STALLED_REVEAL_S;
  // During a swap only the app knows whether force quit is safe (an installer helper may own the relaunch).
  const canForceQuit = state.status !== "restarting_swapping" || state.restart?.stalled === true;
  const showElapsed = !stalled && elapsedSeconds >= OVERLAY_ELAPSED_REVEAL_S;
  const version = state.stagedVersion ?? state.downloadedVersion ?? state.availableVersion;
  const manualUrl = version ? desktopReleasePageUrl(version) : null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={t("desktop.updates.restartingAction")}
      data-restart-progress-overlay=""
      data-restart-status={state.status}
      data-restart-stalled={stalled ? "true" : "false"}
      ref={holdFocus}
      tabIndex={-1}
      className="goat-boot"
      style={{
        zIndex: "var(--z-index-modal, 50)",
        backgroundColor: "var(--goat2-bg)",
        outline: "none",
        animation: "goat-boot-in var(--duration-exit, 150ms) ease-out both",
      }}
    >
      <BootStage />
      <BootBelow>
        <p data-restart-step-copy="" className="goat-boot-title" aria-live="polite">
          {t(restartStepKey(state))}
        </p>

        {showElapsed ? (
          <div className="flex items-center justify-center gap-3">
            <p data-restart-elapsed="" className="text-xs tabular-nums text-muted-foreground">
              {t("desktop.updates.restartStillStopping", { seconds: elapsedSeconds })}
            </p>
            {canCancel ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                data-restart-overlay-cancel=""
                onClick={() => {
                  void desktop.installUpdate({ mode: "cancel" });
                }}
              >
                {t("fleetUpdates.dialog.cancel")}
              </Button>
            ) : null}
          </div>
        ) : null}

        {stalled ? (
          <div data-restart-escape-hatch="" className="flex max-w-sm flex-col items-center gap-3">
            <p className="text-xs leading-relaxed text-muted-foreground">
              {t(canForceQuit ? "desktop.updates.restartTakingLong" : "desktop.updates.swapTakingLong")}
            </p>
            <div className="flex flex-wrap items-center justify-center gap-2">
              {canForceQuit ? (
                <Button
                  type="button"
                  size="xs"
                  variant="default"
                  data-restart-force-quit=""
                  onClick={() => {
                    void desktop.forceQuitAndRelaunch();
                  }}
                >
                  {t("desktop.updates.forceQuitReopen")}
                </Button>
              ) : null}
              <Button
                type="button"
                size="xs"
                variant="outline"
                data-restart-open-log=""
                onClick={() => {
                  void desktop.openUpdateLog();
                }}
              >
                {t("desktop.updates.openLog")}
              </Button>
            </div>
            {manualUrl && version ? (
              <a
                className="text-xs text-muted-foreground underline decoration-dotted underline-offset-4 hover:text-foreground"
                href={manualUrl}
                target="_blank"
                rel="noreferrer noopener"
              >
                {t("common.aboutManualDownload", { version })}
              </a>
            ) : null}
          </div>
        ) : null}
      </BootBelow>
    </div>
  );
}

/**
 * The restart overlay is modal: focus moves into it when it appears and goes back where it was when it goes. A module
 * function, so React calls it once per mount (a ref callback's returned cleanup runs on unmount).
 */
function holdFocus(node: HTMLDivElement | null): (() => void) | undefined {
  if (node === null) return undefined;
  const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  node.focus();
  return () => {
    if (previous?.isConnected) previous.focus();
  };
}

/**
 * Keeps Tab inside the restart overlay: the workspace behind it is covered and must not take focus. Runs on the window,
 * so focus that fell to the body (the focused Cancel disappears when the restart stalls) comes back into the overlay.
 */
function containTab(event: KeyboardEvent): void {
  if (event.key !== "Tab") return;
  const overlay = document.querySelector<HTMLElement>("[data-restart-progress-overlay]");
  if (overlay === null) return;
  const items = [...overlay.querySelectorAll<HTMLElement>("button:not([disabled]), a[href]")];
  const first = items[0];
  const last = items.at(-1);
  const at = document.activeElement;
  const inside = at instanceof Node && overlay.contains(at);
  if (first === undefined || last === undefined) {
    event.preventDefault();
    overlay.focus();
  } else if (!inside) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
  } else if (event.shiftKey && (at === first || at === overlay)) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && at === last) {
    event.preventDefault();
    first.focus();
  }
}

/**
 * Root recovery banner mounted alongside OlderHostBanner for unlinked-bundle recovery,
 * failed update applications, and translocated/read-only environment guidance.
 * Enforces a 500ms mount accidental-click guard on restart/quit CTAs.
 */
export function UpdateRecoveryBanner({
  store,
  nowMs = Date.now,
}: {
  readonly store?: DesktopUpdatesStore;
  readonly nowMs?: () => number;
} = {}) {
  const desktop = useDesktopUpdates(store);
  const [dismissedKey, setDismissedKey] = useState<string | null>(null);

  const state = desktop.state;
  const isUnlinked = state?.status === "unlinked_bundle_restart_required";
  const isReadOnlyError = state?.status === "error_translocated_or_readonly";
  const hasFailure = Boolean(state?.notAppliedVersion || state?.lastInstallFailure);
  const bannerKey = isUnlinked
    ? "unlinked"
    : isReadOnlyError
      ? `readonly:${state?.message ?? ""}`
      : hasFailure
        ? `failed:${state?.notAppliedVersion ?? state?.lastInstallFailure?.version ?? ""}`
        : null;

  if (bannerKey === null || dismissedKey === bannerKey || state === null) return <UpdateReadyBanner desktop={desktop} nowMs={nowMs} />;

  return (
    <UpdateRecoveryBannerContent
      key={bannerKey}
      desktop={desktop}
      state={state}
      isUnlinked={isUnlinked}
      isReadOnlyError={isReadOnlyError}
      onDismiss={() => setDismissedKey(bannerKey)}
      nowMs={nowMs}
    />
  );
}

function UpdateRecoveryBannerContent({
  desktop,
  state,
  isUnlinked,
  isReadOnlyError,
  onDismiss,
  nowMs,
}: {
  readonly desktop: ReturnType<typeof useDesktopUpdates>;
  readonly state: DesktopUpdateState;
  readonly isUnlinked: boolean;
  readonly isReadOnlyError: boolean;
  readonly onDismiss: () => void;
  readonly nowMs: () => number;
}) {
  const t = useWebT();
  const [mountedAt] = useState(() => nowMs());

  const guardedClick = (fn: () => void) => {
    if (nowMs() - mountedAt < BANNER_CLICK_GUARD_MS) return;
    fn();
  };

  const version = state.notAppliedVersion ?? state.lastInstallFailure?.version ?? state.availableVersion;
  const manualUrl = version ? desktopReleasePageUrl(version) : null;

  return (
    <div
      role="alert"
      aria-live="assertive"
      data-update-recovery-banner={isUnlinked ? "unlinked" : isReadOnlyError ? "readonly" : "failure"}
      className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/60 px-4 py-2 text-xs text-foreground"
    >
      <div className="min-w-0 flex-1">
        {isUnlinked ? (
          <>
            <span className="font-medium">{t("desktop.updates.unlinkedBundleTitle")}</span>
            <span className="ml-1.5 text-muted-foreground">{t("desktop.updates.unlinkedBundleDescription")}</span>
          </>
        ) : (
          <span className="text-foreground">
            {desktop.summary.failureNotice ?? state.message ?? state.installationNotice ?? t("desktop.updates.errorFallback")}
          </span>
        )}
      </div>
      <div className="flex shrink-0 flex-wrap items-center gap-2">
        {isUnlinked ? (
          <Button
            type="button"
            size="xs"
            variant="default"
            data-recovery-quit-reopen=""
            onClick={() => guardedClick(() => { void desktop.forceQuitAndRelaunch(); })}
          >
            {t("desktop.updates.quitAndReopen")}
          </Button>
        ) : !isReadOnlyError &&
          (desktop.summary.actionKind === "install" ||
            desktop.summary.actionKind === "download" ||
            desktop.summary.actionKind === "check") ? (
          <Button
            type="button"
            size="xs"
            variant="default"
            data-recovery-retry=""
            onClick={() =>
              guardedClick(() => {
                if (desktop.summary.actionKind === "install") void desktop.installUpdate();
                else if (desktop.summary.actionKind === "download") void desktop.downloadUpdate();
                else void desktop.checkForUpdate();
              })
            }
          >
            {t("desktop.updates.retryAction")}
          </Button>
        ) : null}
        <Button
          type="button"
          size="xs"
          variant="outline"
          data-recovery-open-log=""
          onClick={() => {
            void desktop.openUpdateLog();
          }}
        >
          {t("desktop.updates.openLog")}
        </Button>
        {!isUnlinked && manualUrl && version ? (
          <a
            className="text-xs text-muted-foreground underline decoration-dotted underline-offset-4 hover:text-foreground"
            href={manualUrl}
            target="_blank"
            rel="noreferrer noopener"
          >
            {t("common.aboutManualDownload", { version })}
          </a>
        ) : null}
        {!isUnlinked ? (
          <Button
            type="button"
            size="xs"
            variant="ghost"
            data-recovery-dismiss=""
            onClick={onDismiss}
          >
            {t("fleetUpdates.dialog.cancel")}
          </Button>
        ) : null}
      </div>
    </div>
  );
}

/** App-root mount rendering both active-work confirmation and restart progress overlays. */
export function DesktopRestartCoordinator({
  store,
}: {
  readonly store?: DesktopUpdatesStore;
} = {}) {
  return (
    <>
      <RestartActiveWorkDialog {...(store !== undefined ? { store } : {})} />
      <RestartProgressOverlay {...(store !== undefined ? { store } : {})} />
    </>
  );
}
