import { desktopText, type DesktopTranslator } from "../i18n/desktopText.ts";
// Adapted from apps/desktop/src/window/DesktopApplicationMenu.ts:68-162 @ 916b5ccc1b2 (checkForUpdatesFromMenu,
// handleCheckForUpdatesMenuClick): every "Check for Updates…" from the app menu ends in a native dialog, so the person
// sees the result without opening Settings › About (GOAT 1 #3989, P1-04.3 item 1). GOAT 2 differences: the updater is a
// plain class (check/download/install), a disabled updater reports through its state, and a check refused because
// another update action runs says so instead of staying silent.
import type { MessageBoxOptions } from "electron";
import type { UpdateActionResult } from "./DesktopUpdates.ts";
import { isDownloadBlockedNoticeId, resolveInstallationNoticeId } from "./desktopUpdatesHelpers.ts";
import type { DesktopUpdateState } from "./updateMachine.ts";

export interface MenuUpdateCheckDeps {
  readonly displayName: string;
  readonly translate?: DesktopTranslator;
  readonly updates: {
    check(): Promise<{ checked: boolean; state: DesktopUpdateState }>;
    download(): Promise<UpdateActionResult>;
    install(): Promise<UpdateActionResult>;
  };
  readonly showMessageBox: (options: MessageBoxOptions) => Promise<{ response: number }>;
}

export async function checkForUpdatesFromMenu(deps: MenuUpdateCheckDeps): Promise<void> {
  const { displayName, updates, showMessageBox } = deps;
  const t = deps.translate ?? desktopText;
  const result = await updates.check();
  const state = result.state;

  if (state.status === "disabled" || (!result.checked && !state.enabled)) {
    await showMessageBox({
      type: "info",
      title: t("updateUnavailable"),
      message: t("updateUnavailableMessage"),
      ...(state.message ? { detail: state.message } : {}),
      buttons: [t("ok")],
    });
    return;
  }
  if (state.status === "checking") {
    await showMessageBox({
      type: "info",
      title: t("updateChecking"),
      message: t("updateAlreadyChecking", { name: displayName }),
      buttons: [t("ok")],
    });
    return;
  }
  if (state.status === "up-to-date" || state.status === "up_to_date") {
    await showMessageBox({
      type: "info",
      title: t("updateUpToDate"),
      message: t("updateNewest", { name: displayName, version: state.currentVersion }),
      ...(state.installationNotice ? { detail: state.installationNotice } : {}),
      buttons: [t("ok")],
    });
  } else if (state.status === "available") {
    const noticeId = resolveInstallationNoticeId(state.installationNotice, t);
    const blocked = isDownloadBlockedNoticeId(noticeId);
    const runningDetail = t("updateRunningVersion", { name: displayName, version: state.currentVersion });
    const detail = state.installationNotice ? `${runningDetail}\n\n${state.installationNotice}` : runningDetail;
    const { response } = await showMessageBox({
      type: "info",
      title: t("updateAvailable"),
      message: state.availableVersion === null ? t("updateAvailableGeneric", { name: displayName }) : t("updateAvailableVersion", { name: displayName, version: state.availableVersion }),
      detail,
      buttons: blocked ? [t("ok")] : [t("download"), t("later")],
      defaultId: 0,
      cancelId: blocked ? 0 : 1,
    });
    if (!blocked && response === 0) {
      const downloaded = await updates.download();
      if (!downloaded.completed && downloaded.state.status === "error_translocated_or_readonly") {
        await showMessageBox({
          type: "warning",
          title: t("updateInstallFailed"),
          message: t("updateInstallFailedMessage"),
          detail: downloaded.state.message ?? downloaded.state.installationNotice ?? t("updateTryLater"),
          buttons: [t("ok")],
        });
      }
    }
  } else if (state.status === "downloading" || state.status === "staging") {
    await showMessageBox({
      type: "info",
      title: t("updateDownloading"),
      message: state.availableVersion === null ? t("updateDownloadingGeneric", { name: displayName }) : t("updateDownloadingVersion", { name: displayName, version: state.availableVersion }),
      buttons: [t("ok")],
    });
  } else if (state.status === "downloaded" || state.status === "ready") {
    const readyVersion = state.stagedVersion ?? state.downloadedVersion ?? state.availableVersion;
    const { response } = await showMessageBox({
      type: "info",
      title: t("updateReady"),
      message: readyVersion === null ? t("updateReadyGeneric", { name: displayName }) : t("updateReadyVersion", { name: displayName, version: readyVersion }),
      detail: t("updateRestartWarning", { name: displayName }),
      buttons: [t("restart"), t("later")],
      defaultId: 0,
      cancelId: 1,
    });
    if (response !== 0) return;
    const install = await updates.install();
    const { errorContext, message } = install.state;
    if (!install.accepted || (!install.completed && (errorContext === "install" || errorContext === "download"))) {
      await showMessageBox({
        type: "warning",
        title: t("updateInstallFailed"),
        message: t("updateInstallFailedMessage"),
        detail: message ?? t("updateTryLater"),
        buttons: [t("ok")],
      });
    }
  } else if (state.status === "unlinked_bundle_restart_required") {
    await showMessageBox({
      type: "warning",
      title: t("updateReady"),
      message: t("updateInstallFailedMessage"),
      detail: state.message ?? t("updateArtifactSwap"),
      buttons: [t("ok")],
    });
  } else if (
    state.status === "error" ||
    state.status === "error_retryable" ||
    state.status === "error_permission" ||
    state.status === "error_disk_space" ||
    state.status === "error_translocated_or_readonly" ||
    state.status === "timeout_stalled"
  ) {
    await showMessageBox({
      type: "warning",
      title: t("updateCheckFailed"),
      message: t("updateCheckFailedMessage"),
      detail: state.message ?? t("updateUnknownError"),
      buttons: [t("ok")],
    });
  }
}
