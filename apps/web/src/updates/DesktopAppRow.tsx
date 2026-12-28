import { localizeHostError } from "../i18n/hostErrors";
// The GOAT desktop app's row in the Update dialog (App & servers tab).
// On this machine, inside the desktop app, the row follows the app's own updater, which downloads updates
// in the background and coordinates the restart with the host (GOAT 1: ElectronUpdater autoDownload,
// apps/desktop/src/electron/ElectronUpdater.ts:149, and the "Update downloaded" toast with its restart,
// apps/web/src/components/desktopUpdate.toast.tsx:55-72 @ 916b5ccc1b2). GOAT 1 said it in a toast; GOAT 2
// says it in the row, with the restart beside it. Anywhere else the host cannot update the app, so the row
// says in one muted line that the app updates itself there.
import { Fragment } from "react";
import type { DesktopUpdateState } from "../env.d.ts";
import {
  desktopReleasePageUrl,
  isRestartingDesktopUpdateStatus,
  type UseDesktopUpdatesResult,
} from "../desktop/desktopUpdates.ts";
import type { FleetAppOrServerUpdateItem } from "../host/fleetUpdateRpc.ts";
import { useWebT } from "../i18n/index.ts";
import { MonitorIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { Spinner } from "../components/ui/spinner";
import {
  formatMachineDisplayName,
  isLocalMachinePlaceholder,
  formatVersionDelta,
  isThisMachineItem,
} from "./updateEverything.logic.ts";

type WebT = ReturnType<typeof useWebT>;
type RowAction = "check" | "download" | "install";

interface DesktopAppRowView {
  readonly text: string;
  readonly tone: "muted" | "error";
  readonly busy: boolean;
  readonly progress: number | null;
  readonly action: { readonly kind: RowAction; readonly label: string } | null;
  readonly targetVersion: string | null;
  /** After a failed download or install: the version's release page, to install it by hand (GOAT 1 #3993). */
  readonly manualDownload: { readonly version: string; readonly url: string } | null;
}

const OFFERED: ReadonlyArray<DesktopUpdateState["status"]> = [
  "available",
  "downloading",
  "staging",
  "ready",
  "downloaded",
  "restarting_confirm_active",
  "restarting_stopping_work",
  "restarting_swapping",
  "relaunching",
];

/** The version the app is moving to, while it has one. */
function offeredVersion(state: DesktopUpdateState): string | null {
  if (OFFERED.includes(state.status) || ((state.status === "error" || state.status === "error_retryable") && state.errorContext === "download")) {
    return state.stagedVersion ?? state.downloadedVersion ?? state.availableVersion;
  }
  return null;
}

/** What the row says for each state of the desktop updater, and the one action it offers. */
export function describeDesktopAppRow(
  state: DesktopUpdateState | null,
  t: WebT,
  restartingPending = false,
): DesktopAppRowView {
  const view = (over: Partial<DesktopAppRowView> & Pick<DesktopAppRowView, "text">): DesktopAppRowView => ({
    tone: "muted", busy: false, progress: null, action: null, targetVersion: state ? offeredVersion(state) : null,
    manualDownload: null, ...over,
  });
  const failed = (text: string, kind: RowAction, version: string | null): DesktopAppRowView => view({
    text, tone: "error", action: { kind, label: t("fleetUpdates.dialog.retry") },
    manualDownload: version ? { version, url: desktopReleasePageUrl(version) } : null,
  });
  if (state === null || !state.enabled || state.status === "disabled") {
    return view({ text: state?.installationNotice ?? t("desktop.updates.disabledDescription") });
  }
  if (restartingPending || isRestartingDesktopUpdateStatus(state.status)) {
    return view({
      text: t("fleetUpdates.desktopApp.restarting"),
      busy: true,
      action: { kind: "install", label: t("desktop.updates.restartingAction") },
    });
  }
  const paused = state.installPolicy === "paused";
  switch (state.status) {
    case "checking":
      return view({ text: t("desktop.updates.checkingDescription"), busy: true });
    case "up-to-date":
    case "up_to_date":
      return view({ text: t("fleetUpdates.desktopApp.upToDate") });
    case "available":
      if (state.errorContext === "download" && state.message) {
        return failed(state.message, "download", state.availableVersion);
      }
      return view({
        text: paused ? t("fleetUpdates.desktopApp.autoOff") : t("desktop.updates.availableGeneric"),
        action: { kind: "download", label: t("fleetUpdates.desktopApp.download") },
      });
    case "downloading": {
      const percent = state.downloadPercent === null ? null : Math.max(0, Math.min(100, Math.round(state.downloadPercent)));
      return view({
        text: percent === null
          ? t("fleetUpdates.desktopApp.downloadingNoPercent")
          : t("fleetUpdates.desktopApp.downloading", { percent }),
        busy: true,
        progress: percent,
      });
    }
    case "staging":
      return view({
        text: t("fleetUpdates.desktopApp.staging"),
        busy: true,
      });
    case "ready":
    case "downloaded": {
      if (state.errorContext === "install" && state.message) {
        return failed(
          t("fleetUpdates.desktopApp.installFailed", { message: state.message }),
          "install",
          state.stagedVersion ?? state.downloadedVersion ?? state.availableVersion,
        );
      }
      const isExternalInstaller = state.status === "ready" && state.preStaged === false;
      const count = state.pendingRestartWorkCount;
      const waiting = typeof count === "number" && count > 0
        ? t(count === 1 ? "fleetUpdates.dialog.statusWaitingBusyOne" : "fleetUpdates.dialog.statusWaitingBusyOther", { count })
        : t("fleetUpdates.desktopApp.readyWaiting");
      const text = state.pendingRestartReason === "running-work"
        ? waiting
        : state.installPolicy === "install-on-quit"
          ? t("fleetUpdates.desktopApp.readyOnQuit")
          : paused || state.pendingRestartReason === "paused"
            ? t("fleetUpdates.desktopApp.readyPaused")
            : t("fleetUpdates.desktopApp.readyIdle");
      return view({
        text,
        action: {
          kind: "install",
          label: isExternalInstaller
            ? t("desktop.updates.installInstallerAction")
            : t("desktop.updates.installAction"),
        },
      });
    }
    case "unlinked_bundle_restart_required":
      return view({
        text: t("desktop.updates.unlinkedBundleDescription"),
        tone: "error",
        action: { kind: "install", label: t("desktop.updates.quitAndReopen") },
      });
    case "error_disk_space":
      return failed(
        state.message ?? t("desktop.updates.errorDiskSpace"),
        state.availableVersion ? "download" : "check",
        state.errorDetail?.manualDownloadVersion ?? state.availableVersion,
      );
    case "error_permission": {
      const retryVersion = state.errorDetail?.manualDownloadVersion ?? state.downloadedVersion ?? state.availableVersion;
      if (state.canRetry) {
        return failed(
          state.message ?? state.installationNotice ?? t("desktop.updates.errorFallback"),
          state.downloadedVersion ? "install" : state.availableVersion ? "download" : "check",
          retryVersion,
        );
      }
      return view({
        text: state.message ?? state.installationNotice ?? t("desktop.updates.errorFallback"),
        tone: "error",
        manualDownload: retryVersion
          ? { version: retryVersion, url: desktopReleasePageUrl(retryVersion) }
          : null,
      });
    }
    case "error_translocated_or_readonly":
      return view({
        text: state.message ?? state.installationNotice ?? t("desktop.updates.errorFallback"),
        tone: "error",
        manualDownload: state.availableVersion
          ? { version: state.availableVersion, url: desktopReleasePageUrl(state.availableVersion) }
          : null,
      });
    case "timeout_stalled":
      return failed(
        state.message ?? t("desktop.updates.errorStalled"),
        state.downloadedVersion ? "install" : "check",
        state.downloadedVersion ?? state.availableVersion,
      );
    case "error":
    case "error_retryable": {
      const retryInstall = state.errorContext === "install" && (state.stagedVersion !== null || state.downloadedVersion !== null);
      const retryDownload = state.errorContext === "download" && state.availableVersion !== null;
      return failed(
        state.message ? localizeHostError(state.message) : t("desktop.updates.errorFallback"),
        retryInstall ? "install" : retryDownload ? "download" : "check",
        retryInstall ? (state.downloadedVersion ?? state.availableVersion) : retryDownload ? state.availableVersion : null,
      );
    }
    case "idle":
    default:
      return view({ text: state.installationNotice ?? t("fleetUpdates.desktopApp.idle") });
  }
}

export function DesktopAppRow({
  item,
  desktop,
  installInFooter = false,
}: {
  readonly installInFooter?: boolean;
  readonly item: FleetAppOrServerUpdateItem;
  /** The app's own updater when this row is the machine this desktop app runs on; null anywhere else. */
  readonly desktop: UseDesktopUpdatesResult | null;
}) {
  const t = useWebT();
  const local = isThisMachineItem(item) && !item.hostSubtitle &&
    isLocalMachinePlaceholder(item.hostName, t("fleetUpdates.dialog.thisMachine"));
  const machineName = formatMachineDisplayName(item.hostName, item.hostSubtitle);
  const state = desktop?.state ?? null;
  // Why the last update did not install (the Windows installer's message and folder, #4262), whatever the row says now.
  const failureNotice = desktop?.actionError ?? desktop?.summary.failureNotice ?? null;
  const restartingPending = desktop?.restartingPending === true;
  const view = desktop
    ? describeDesktopAppRow(state, t, restartingPending)
    : {
        text: t(isThisMachineItem(item) ? "fleetUpdates.desktopApp.updatesItselfHere" : "fleetUpdates.desktopApp.updatesItselfThere"),
        tone: "muted" as const, busy: false, progress: null, action: null, targetVersion: null,
        manualDownload: null,
      };
  const currentVersion = state?.currentVersion ?? item.currentVersion;
  const versions = formatVersionDelta(currentVersion, view.targetVersion);
  const kindLabel = t("fleetUpdates.dialog.appSubtitle");
  const manualDownload = view.manualDownload ?? (desktop?.summary.failureNotice ? desktop.summary.manualDownload : null) ?? null;
  const run = (kind: RowAction) => {
    if (!desktop || restartingPending) return;
    if (state?.status === "unlinked_bundle_restart_required") {
      void desktop.forceQuitAndRelaunch();
      return;
    }
    if (kind === "install") void desktop.installUpdate();
    else if (kind === "download") void desktop.downloadUpdate();
    else void desktop.checkForUpdate();
  };

  return (
    <div
      data-fleet-row={item.id}
      data-fleet-row-kind="desktop-app"
      data-desktop-app-status={desktop ? state?.status ?? "disabled" : "elsewhere"}
      className="flex items-start justify-between gap-3 px-3 py-2.5 transition-colors hover:bg-muted/25"
    >
      <div className="flex min-w-0 flex-1 items-start gap-2.5">
        <span
          aria-hidden
          className="mt-0.5 inline-flex size-4.5 shrink-0 items-center justify-center rounded-sm border border-border/80 bg-muted/40 text-muted-foreground sm:size-4"
        >
          <MonitorIcon className="size-3" />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-sm font-medium text-foreground">{local ? kindLabel : machineName}</span>
            {!local && <span className="rounded-sm bg-muted px-1.5 py-0.5 text-xs font-medium text-muted-foreground">
              {t("fleetUpdates.dialog.badgeApp")}
            </span>}
          </div>
          <p className="mt-0.5 text-xs tabular-nums text-muted-foreground">
            {!local && <span className="whitespace-nowrap">{kindLabel}</span>}
            {/* Each version stays on one line; the line wraps only at the spaces between them. */}
            {versions && !local ? " · " : null}
            {versions
              ? versions.split(" ").map((part, index) => (
                  <Fragment key={index}>
                    {index > 0 ? " " : null}
                    <span className="whitespace-nowrap">{part}</span>
                  </Fragment>
                ))
              : null}
          </p>
          {view.tone === "error" ? (
            <p role="alert" className="mt-1 text-xs text-error-foreground">{view.text}</p>
          ) : (
            <p data-desktop-app-note="" className="mt-0.5 flex items-center gap-1.5 text-xs text-muted-foreground">
              {view.busy && view.progress === null ? <Spinner size="xs" tone="muted" /> : null}
              <span>{view.text}</span>
            </p>
          )}
          {failureNotice ? (
            <p role="alert" data-desktop-app-failure="" className="mt-1 text-xs text-error-foreground [overflow-wrap:anywhere]">
              {failureNotice}
            </p>
          ) : null}
          {view.progress !== null ? (
            <div
              role="progressbar"
              aria-label={t("fleetUpdates.desktopApp.progressAria")}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={view.progress}
              className="mt-1.5 h-1 w-full max-w-48 overflow-hidden rounded-full bg-muted"
            >
              <div className="h-full rounded-full bg-foreground/60 transition-[width]" style={{ width: view.progress + "%" }} />
            </div>
          ) : null}
          {manualDownload ? (
            <a
              className="mt-1 inline-block text-xs text-muted-foreground underline decoration-dotted underline-offset-4 hover:text-foreground"
              href={manualDownload.url}
              target="_blank"
              rel="noreferrer noopener"
            >
              {t("common.aboutManualDownload", { version: manualDownload.version })}
            </a>
          ) : null}
        </div>
      </div>
      {view.action && !(installInFooter && view.action.kind === "install") ? (
        <div className="shrink-0 self-center">
          <Button
            type="button"
            size="xs"
            variant="outline"
            className="gap-1.5"
            aria-busy={view.busy || undefined}
            disabled={view.busy}
            data-desktop-app-action={view.action.kind}
            onClick={() => run(view.action?.kind ?? "check")}
          >
            {view.busy ? <Spinner size="xs" tone="current" /> : null}
            <span>{view.action.label}</span>
          </Button>
        </div>
      ) : null}
    </div>
  );
}
