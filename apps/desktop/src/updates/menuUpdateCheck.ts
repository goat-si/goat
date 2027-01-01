import { desktopText, type DesktopTranslator } from "../i18n/desktopText.ts";
// Preserve the menu choices and native fallback from DesktopApplicationMenu.ts:71-160 @ 916b5ccc1b2.
import type { MessageBoxOptions } from "electron";
import type { UpdateActionResult } from "./DesktopUpdates.ts";
import { readyTarget, isDownloadBlockedNoticeId, resolveInstallationNoticeId } from "./desktopUpdatesHelpers.ts";
import type { DesktopUpdateInstallRequest, DesktopUpdateState, ReadyUpdateTarget } from "./updateMachine.ts";

export interface UpdateMenuNotice {
  readonly title: string;
  readonly message: string;
  readonly detail?: string;
  readonly warning: boolean;
  readonly ready?: ReadyUpdateTarget;
  readonly download?: { epoch: string; seq: number };
}

export interface MenuUpdateCheckDeps {
  readonly displayName: string;
  readonly translate?: DesktopTranslator;
  readonly readySnooze?: import("./DesktopUpdaterIpc.ts").DesktopUpdaterIpcController["readySnooze"];
  readonly updates: {
    getState?(): DesktopUpdateState;
    check(reason: "menu"): Promise<{ checked: boolean; state: DesktopUpdateState }>;
    download(): Promise<UpdateActionResult>;
    install(request: DesktopUpdateInstallRequest): Promise<UpdateActionResult>;
  };
  readonly showInAppUpdateWindow?: (notice: UpdateMenuNotice) => Promise<boolean>;
  readonly showMessageBox: (options: MessageBoxOptions) => Promise<{ response: number }>;
}

function menuPresenter(deps: MenuUpdateCheckDeps, state: DesktopUpdateState) {
  return async (box: MessageBoxOptions & { title: string }, action?: "download" | "ready") => {
    const ready = action === "ready" && deps.updates.getState?.() === state && readyTarget(state, deps.readySnooze?.get());
    const detail = action === "ready" ? state.installationNotice : box.detail;
    const notice: UpdateMenuNotice = {
      title: box.title, message: box.message, warning: box.type === "warning",
      ...(ready ? { ready } : {}),
      ...(detail ? { detail } : {}),
      ...(action === "download" ? { download: { epoch: state.epoch, seq: state.seq } } : {}),
    };
    // The renderer owns its actions. Only native responses may continue the native flow.
    if (await deps.showInAppUpdateWindow?.(notice).catch(() => false)) return { response: -1 };
    if (action === "ready") return nativeReady(deps, state, box);
    if (action === "download" && deps.updates.getState && deps.updates.getState() !== state) {
      const ok = (deps.translate ?? desktopText)("ok");
      await deps.showMessageBox({ ...box, buttons: [ok], defaultId: 0, cancelId: 0 });
      return { response: -1 };
    }
    return deps.showMessageBox(box);
  };
}

async function nativeReady(deps: MenuUpdateCheckDeps, state: DesktopUpdateState, box: MessageBoxOptions) {
  const snooze = deps.readySnooze?.get();
  const target = readyTarget(state, snooze);
  if (!target || deps.updates.getState?.() !== state) {
    const ok = (deps.translate ?? desktopText)("ok");
    await deps.showMessageBox({ ...box, detail: state.installationNotice ?? "", buttons: [ok], defaultId: 0, cancelId: 0 });
    return { response: -1 };
  }
  const since = performance.now();
  const { response } = await deps.showMessageBox(box);
  if (deps.updates.getState?.() !== state || deps.readySnooze?.get() !== snooze) return { response: -1 };
  if (response === 1) deps.readySnooze?.snooze(target.version);
  return { response: performance.now() - since < 500 ? -1 : response };
}

async function presentReady(deps: MenuUpdateCheckDeps, state: DesktopUpdateState, present: ReturnType<typeof menuPresenter>) {
  const { displayName, updates } = deps;
  const t = deps.translate ?? desktopText;
  if (state.errorContext === "install") {
    await present({
      type: "warning", title: t("updateInstallFailed"), message: t("updateInstallFailedMessage"),
      detail: state.message ?? t("updateTryLater"), buttons: [t("ok")],
    });
    return;
  }
  const readyVersion = state.stagedVersion ?? state.downloadedVersion ?? state.availableVersion;
  const { response } = await present({
    type: "info",
    title: t("updateReady"),
    message: readyVersion === null ? t("updateReadyGeneric", { name: displayName }) : t("updateReadyVersion", { name: displayName, version: readyVersion }),
    detail: t("updateRestartWarning", { name: displayName }),
    buttons: [t("restart"), t("later")],
    defaultId: 1,
    cancelId: 1,
  }, "ready");
  if (response !== 0) return;
  const expectedReady = readyTarget(state, deps.readySnooze?.get());
  if (!expectedReady || deps.updates.getState?.() !== state) return;
  const install = await updates.install({ expectedReady });
  const { errorContext, message } = install.state;
  if (!install.accepted || (!install.completed && (errorContext === "install" || errorContext === "download"))) {
    await present({
      type: "warning",
      title: t("updateInstallFailed"),
      message: t("updateInstallFailedMessage"),
      detail: message ?? t("updateTryLater"),
      buttons: [t("ok")],
    });
  }
}

export async function checkForUpdatesFromMenu(deps: MenuUpdateCheckDeps): Promise<void> {
  const { displayName, updates } = deps;
  const t = deps.translate ?? desktopText;
  const result = await updates.check("menu");
  const state = result.state;
  const present = menuPresenter(deps, state);

  if (state.status === "disabled" || (!result.checked && !state.enabled)) {
    await present({
      type: "info",
      title: t("updateUnavailable"),
      message: t("updateUnavailableMessage"),
      ...(state.message ? { detail: state.message } : {}),
      buttons: [t("ok")],
    });
    return;
  }
  if (state.status === "checking") {
    await present({
      type: "info",
      title: t("updateChecking"),
      message: t("updateAlreadyChecking", { name: displayName }),
      buttons: [t("ok")],
    });
    return;
  }
  if (state.status === "up-to-date" || state.status === "up_to_date") {
    await present({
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
    const { response } = await present({
      type: "info",
      title: t("updateAvailable"),
      message: state.availableVersion === null ? t("updateAvailableGeneric", { name: displayName }) : t("updateAvailableVersion", { name: displayName, version: state.availableVersion }),
      detail,
      buttons: blocked ? [t("ok")] : [t("download"), t("later")],
      defaultId: 0,
      cancelId: blocked ? 0 : 1,
    }, !blocked && state.availableVersion ? "download" : undefined);
    if (!blocked && response === 0 && (!updates.getState || updates.getState() === state)) {
      const downloaded = await updates.download();
      if (!downloaded.completed && downloaded.state.status === "error_translocated_or_readonly") {
        await present({
          type: "warning",
          title: t("updateInstallFailed"),
          message: t("updateInstallFailedMessage"),
          detail: downloaded.state.message ?? downloaded.state.installationNotice ?? t("updateTryLater"),
          buttons: [t("ok")],
        });
      }
    }
  } else if (state.status === "downloading" || state.status === "staging") {
    await present({
      type: "info",
      title: t("updateDownloading"),
      message: state.availableVersion === null ? t("updateDownloadingGeneric", { name: displayName }) : t("updateDownloadingVersion", { name: displayName, version: state.availableVersion }),
      buttons: [t("ok")],
    });
  } else if (state.status === "downloaded" || state.status === "ready") {
    await presentReady(deps, state, present);
  } else if (state.status === "unlinked_bundle_restart_required") {
    await present({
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
    await present({
      type: "warning",
      title: t("updateCheckFailed"),
      message: t("updateCheckFailedMessage"),
      detail: state.message ?? t("updateUnknownError"),
      buttons: [t("ok")],
    });
  }
}
