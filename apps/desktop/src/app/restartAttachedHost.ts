import { dialog, type BrowserWindow } from "electron";
import { desktopPluralId, desktopText } from "../i18n/desktopText.ts";
import type { HostState, ReplaceOutcome } from "../hostSupervisor.ts";
import { localizeHostReason } from "./hostWindowTitle.ts";

export interface RestartAttachedHostDeps {
  readonly dataDir: string;
  readonly ownerId: string;
  readonly supervisor: {
    readonly state: HostState;
    replaceAttached(ownerId: string): Promise<ReplaceOutcome>;
    replaceAttachedWhenIdle(ownerId: string): Promise<ReplaceOutcome>;
    cancelReplaceWhenIdle(): void;
  };
}

/**
 * Restart GOAT host on a host the app attached to (owner rule 2026-11-29, R-L slice 1b): replaced
 * only when proven started by this app and idle (HostSupervisor.replaceAttached); with runs
 * in flight it offers to restart after they finish; otherwise it says why not and changes nothing.
 */
export async function restartAttachedHost(win: BrowserWindow | undefined, deps: RestartAttachedHostDeps): Promise<void> {
  const supervisor = deps.supervisor;
  const DATA_DIR = deps.dataDir;
  const ownerId = deps.ownerId;
  const show = (options: Electron.MessageBoxOptions) => (win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options));
  const notOurs = (reason: string) =>
    show({
      type: "info",
      message: desktopText("hostCannotRestart"),
      // The command names this app's own data dir: a bare goat2-host stop means ~/.goat2.
      detail: desktopText("hostCannotRestartDetail", { reason: localizeHostReason(reason), path: DATA_DIR }),
      buttons: [desktopText("ok")],
    });
  if (supervisor.state.replaceQueued) {
    const { response } = await show({
      type: "info",
      message: desktopText("hostRestartQueued"),
      buttons: [desktopText("hostKeepWaiting"), desktopText("hostCancelRestart")],
      defaultId: 0,
      cancelId: 0,
    });
    if (response === 1) supervisor.cancelReplaceWhenIdle();
    return;
  }
  const outcome = await supervisor.replaceAttached(ownerId);
  if (outcome.kind === "replaced") return;
  if (outcome.kind === "refused") {
    await notOurs(outcome.reason);
    return;
  }
  // "proven" is never returned (a proven idle host is replaced); "busy" remains.
  if (outcome.kind !== "busy") return;
  const { response } = await show({
    type: "question",
    message: desktopText(desktopPluralId("hostBusy", outcome.busyThreads), { count: outcome.busyThreads }),
    detail: desktopText("hostRestartBusyDetail"),
    buttons: [desktopText("hostRestartAfter"), desktopText("cancel")],
    defaultId: 0,
    cancelId: 1,
  });
  if (response !== 0) return;
  const later = await supervisor.replaceAttachedWhenIdle(ownerId);
  if (later.kind === "refused" && later.reason !== "cancelled.") await notOurs(later.reason);
}
