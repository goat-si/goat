// Adapted from apps/desktop/src/window/DesktopApplicationMenu.ts:68-162 @ 916b5ccc1b2 (checkForUpdatesFromMenu,
// handleCheckForUpdatesMenuClick): every "Check for Updates…" from the app menu ends in a native dialog, so the person
// sees the result without opening Settings › About (GOAT 1 #3989, P1-04.3 item 1). GOAT 2 differences: the updater is a
// plain class (check/download/install), a disabled updater reports through its state, and a check refused because
// another update action runs says so instead of staying silent.
import type { MessageBoxOptions } from "electron";
import type { UpdateActionResult } from "./DesktopUpdates.ts";
import type { DesktopUpdateState } from "./updateMachine.ts";

export interface MenuUpdateCheckDeps {
  readonly displayName: string;
  readonly updates: {
    check(): Promise<{ checked: boolean; state: DesktopUpdateState }>;
    download(): Promise<UpdateActionResult>;
    install(): Promise<UpdateActionResult>;
  };
  readonly showMessageBox: (options: MessageBoxOptions) => Promise<{ response: number }>;
}

export async function checkForUpdatesFromMenu(deps: MenuUpdateCheckDeps): Promise<void> {
  const { displayName, updates, showMessageBox } = deps;
  const describe = (version: string | null) =>
    version === null ? `A new version of ${displayName}` : `${displayName} ${version}`;
  const result = await updates.check();
  const state = result.state;

  if (state.status === "disabled" || (!result.checked && !state.enabled)) {
    await showMessageBox({
      type: "info",
      title: "Updates unavailable",
      message: "Automatic updates are not available right now.",
      ...(state.message ? { detail: state.message } : {}),
      buttons: ["OK"],
    });
    return;
  }
  if (state.status === "checking") {
    await showMessageBox({
      type: "info",
      title: "Checking for updates",
      message: `${displayName} is already checking for updates.`,
      buttons: ["OK"],
    });
    return;
  }
  if (state.status === "up-to-date") {
    await showMessageBox({
      type: "info",
      title: "You're up to date!",
      message: `${displayName} ${state.currentVersion} is currently the newest version available.`,
      buttons: ["OK"],
    });
  } else if (state.status === "available") {
    const { response } = await showMessageBox({
      type: "info",
      title: "Update available",
      message: `${describe(state.availableVersion)} is available.`,
      detail: `You're running ${displayName} ${state.currentVersion}.`,
      buttons: ["Download", "Later"],
      defaultId: 0,
      cancelId: 1,
    });
    if (response === 0) await updates.download();
  } else if (state.status === "downloading") {
    await showMessageBox({
      type: "info",
      title: "Update downloading",
      message: `${describe(state.availableVersion)} is already downloading.`,
      buttons: ["OK"],
    });
  } else if (state.status === "downloaded") {
    const { response } = await showMessageBox({
      type: "info",
      title: "Update ready",
      message: `${describe(state.downloadedVersion ?? state.availableVersion)} is ready to install.`,
      detail: `${displayName} will restart to install it. Any running tasks will be interrupted.`,
      buttons: ["Restart", "Later"],
      defaultId: 0,
      cancelId: 1,
    });
    if (response !== 0) return;
    const install = await updates.install();
    const { errorContext, message } = install.state;
    if (!install.accepted || (!install.completed && (errorContext === "install" || errorContext === "download"))) {
      await showMessageBox({
        type: "warning",
        title: "Update installation failed",
        message: "Could not install the update.",
        detail: message ?? "Please try again later.",
        buttons: ["OK"],
      });
    }
  } else if (state.status === "error") {
    await showMessageBox({
      type: "warning",
      title: "Update check failed",
      message: "Could not check for updates.",
      detail: state.message ?? "An unknown error occurred. Please try again later.",
      buttons: ["OK"],
    });
  }
}
