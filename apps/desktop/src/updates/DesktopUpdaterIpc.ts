import type { BrowserWindow } from "electron";
import type { UpdateMenuNotice } from "./menuUpdateCheck.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { matchesReadyTarget, readyTarget } from "./desktopUpdatesHelpers.ts";
import { createReadySnooze } from "./readySnooze.ts";
import { desktopText } from "../i18n/desktopText.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { DesktopUpdateInstallPolicy, DesktopUpdates, UpdateActionResult } from "./DesktopUpdates.ts";
import { isDesktopUpdateChannel, isDesktopUpdateInstallPolicy } from "./FileUpdateStorage.ts";
import type { DesktopUpdateChannel } from "./updateChannels.ts";
import type {
  ConfirmUpdateWorkspaceResult,
  DesktopUpdateInstallMode,
  DesktopUpdateInstallRequest,
  DesktopUpdateState,
  RestartHostResult,
} from "./updateMachine.ts";

export interface UpdaterIpcEvent {
  readonly sender: unknown;
  readonly senderFrame: unknown;
}

export interface UpdaterIpcMain<TEvent extends UpdaterIpcEvent = UpdaterIpcEvent> {
  handle(
    channel: string,
    listener: (event: TEvent, ...args: unknown[]) => unknown,
  ): void;
  removeHandler(channel: string): void;
}

export interface UpdaterBroadcastTarget {
  isDestroyed(): boolean;
  send(channel: string, state: DesktopUpdateState): void;
}

export interface InstallDesktopUpdaterIpcOptions<TEvent extends UpdaterIpcEvent = UpdaterIpcEvent> {
  readonly ipcMain: UpdaterIpcMain<TEvent>;
  readonly updates: Pick<
    DesktopUpdates,
    "getState" | "setChannel" | "setInstallPolicy" | "check" | "download" | "install" | "subscribe" | "dispose"
  > & {
    readonly forceQuitAndRelaunch?: () => Promise<UpdateActionResult>;
    readonly dismissPostUpdate?: () => DesktopUpdateState;
    readonly noteAppliedUpdate?: (applied: NonNullable<ConfirmUpdateWorkspaceResult["appliedUpdate"]>) => void;
  };
  /** Build's default channel: enforces Dev lock-in (Dev cannot leave "dev"; non-Dev cannot enter "dev"). */
  readonly buildDefaultChannel?: DesktopUpdateChannel;
  /** GOAT 2 (Nightly): the build cannot leave its default channel at all. */
  readonly channelLocked?: boolean;
  readonly isTrustedInvoke: (event: TEvent) => boolean;
  readonly getBroadcastTargets: () => Iterable<UpdaterBroadcastTarget>;
  readonly beforeInstall?: () => Promise<unknown>;
  readonly onChannelChanged?: (channel: DesktopUpdateChannel) => Promise<void> | void;
  readonly onInstallPolicyChanged?: (policy: DesktopUpdateInstallPolicy) => Promise<void> | void;
  /** The workspace window mounted after an update applied (GOAT 1 #3992): clears the awaiting-workspace install record. */
  readonly confirmWorkspaceMounted?: () => Promise<ConfirmUpdateWorkspaceResult | boolean>;
  /** Reveals or opens the swap/install helper log file. */
  readonly openUpdateLog?: () => Promise<boolean>;
  /** Replaces a host older than this app ships. Without force a busy host is only reported. */
  readonly restartHost?: (force: boolean) => Promise<RestartHostResult>;
  readonly onDispose?: () => void;
  readonly log?: (line: string) => void;
}

export interface DesktopUpdaterIpcController {
  readonly readySnooze: Pick<ReturnType<typeof createReadySnooze>, "get" | "snooze">;
  presentMenuResult(win: BrowserWindow | undefined, notice: UpdateMenuNotice): Promise<boolean>;
  /** Sends the current update state snapshot to a newly loaded renderer target. */
  syncTarget(target: UpdaterBroadcastTarget): void;
  dispose(): void;
}

const VALID_INSTALL_MODES = new Set<DesktopUpdateInstallMode>([
  "interactive",
  "force",
  "when-work-finishes",
  "ui-only",
  "cancel",
]);

async function installFromRenderer<TEvent extends UpdaterIpcEvent>(
  options: InstallDesktopUpdaterIpcOptions<TEvent>, request: DesktopUpdateInstallRequest | undefined,
  readySnooze: DesktopUpdaterIpcController["readySnooze"],
) {
  const { updates } = options;
  // Only a new request reads the work first. An answer to the open question must not be overtaken by a later one.
  if (options.beforeInstall !== undefined && (request?.mode ?? "interactive") === "interactive") {
    try {
      await options.beforeInstall();
    } catch (error) {
      options.log?.(`updates: beforeInstall refresh failed (continuing fail-closed): ${String(error)}`);
    }
  }
  if (request?.expectedReady && !matchesReadyTarget(request.expectedReady, readyTarget(updates.getState(), readySnooze.get()))) {
    return { accepted: false, completed: false, state: updates.getState() };
  }
  return updates.install(request);
}

function parseInstallRequest(raw: unknown): DesktopUpdateInstallRequest | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (typeof raw !== "object" || Array.isArray(raw)) {
    throw new UpdateDiagnostic("updateDiagnostic77", { v1: "invalid update install request" });
  }
  const obj = raw as Record<string, unknown>;
  let mode: DesktopUpdateInstallMode | undefined;
  if (obj["mode"] !== undefined) {
    if (typeof obj["mode"] !== "string" || !VALID_INSTALL_MODES.has(obj["mode"] as DesktopUpdateInstallMode)) {
      throw new UpdateDiagnostic("updateDiagnostic77", { v1: "invalid update install mode" });
    }
    mode = obj["mode"] as DesktopUpdateInstallMode;
  }
  let attemptId: string | undefined;
  if (obj["attemptId"] !== undefined) {
    if (typeof obj["attemptId"] !== "string" || obj["attemptId"].length === 0 || obj["attemptId"].length > 128) {
      throw new UpdateDiagnostic("updateDiagnostic77", { v1: "invalid update attemptId" });
    }
    attemptId = obj["attemptId"];
  }
  const target = obj["expectedReady"];
  if (target !== undefined && (!target || typeof target !== "object" ||
    !("epoch" in target) || typeof target.epoch !== "string" || !("seq" in target) || !Number.isSafeInteger(target.seq) ||
    !("version" in target) || typeof target.version !== "string" || (mode && mode !== "interactive"))) {
    throw new UpdateDiagnostic("updateDiagnostic77", { v1: "invalid update target" });
  }
  return {
    ...(target ? { expectedReady: target as NonNullable<DesktopUpdateInstallRequest["expectedReady"]> } : {}),
    ...(mode !== undefined ? { mode } : {}),
    ...(attemptId !== undefined ? { attemptId } : {}),
  };
}

function normalizeConfirmWorkspaceResult(raw: ConfirmUpdateWorkspaceResult | boolean | undefined): ConfirmUpdateWorkspaceResult {
  if (typeof raw === "boolean") return { confirmed: raw };
  if (raw && typeof raw === "object" && typeof raw.confirmed === "boolean") return raw;
  return { confirmed: false };
}

const HANDLED_UPDATE_CHANNELS = [
  IPC_CHANNELS.UPDATE_MENU_SHOWN,
  IPC_CHANNELS.UPDATE_GET_STATE,
  IPC_CHANNELS.UPDATE_READY_SNOOZE_GET,
  IPC_CHANNELS.UPDATE_READY_SNOOZE,
  IPC_CHANNELS.UPDATE_SET_CHANNEL,
  IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY,
  IPC_CHANNELS.UPDATE_CHECK,
  IPC_CHANNELS.UPDATE_DOWNLOAD,
  IPC_CHANNELS.UPDATE_INSTALL,
  IPC_CHANNELS.UPDATE_FORCE_QUIT_AND_RELAUNCH,
  IPC_CHANNELS.UPDATE_OPEN_LOG,
  IPC_CHANNELS.UPDATE_RESTART_HOST,
  IPC_CHANNELS.UPDATE_DISMISS_POST_UPDATE,
  IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE,
] as const;

function menuDelivery<TEvent extends UpdaterIpcEvent>(
  { ipcMain, getBroadcastTargets }: InstallDesktopUpdaterIpcOptions<TEvent>,
  assertTrusted: (event: TEvent) => void,
) {
  let disposed = false;
  let nextMenuId = 0;
  let pending: { id: number; target: Electron.WebContents; win: BrowserWindow; claimed: boolean; finish(shown: boolean): void } | undefined;
  ipcMain.handle(IPC_CHANNELS.UPDATE_MENU_SHOWN, (event, id, stage) => {
    assertTrusted(event);
    if (!pending || event.sender !== pending.target || pending.id !== id) return false;
    const { win, target } = pending;
    const live = !win.isDestroyed() && win.isVisible() && !target.isDestroyed() && !target.isCrashed() && !target.isLoadingMainFrame();
    if (stage === "claim" && live && !pending.claimed) {
      pending.claimed = true;
      return true;
    }
    if (stage !== "shown" || !pending.claimed) return false;
    pending.finish(live);
    return live;
  });

  return {
    async presentMenuResult(win: BrowserWindow | undefined, notice: UpdateMenuNotice) {
      if (disposed || pending || !win || win.isDestroyed() || !win.isVisible()) return false;
      const target = win.webContents;
      if (target.isDestroyed() || target.isCrashed() || target.isLoadingMainFrame() ||
        !Array.from(getBroadcastTargets()).includes(target)) return false;
      const id = ++nextMenuId;
      return new Promise<boolean>((resolve) => {
        const finish = (shown: boolean) => {
          if (pending?.id !== id) return;
          pending = undefined;
          clearTimeout(timer);
          target.off("destroyed", failed);
          target.off("render-process-gone", failed);
          target.off("did-navigate", failed);
          target.off("unresponsive", failed);
          resolve(shown);
        };
        const failed = () => finish(false);
        const deadline = Date.now() + 2000;
        const timer = setTimeout(failed, 2000);
        pending = { target, win, id, claimed: false, finish };
        target.once("destroyed", failed);
        target.once("render-process-gone", failed);
        target.once("did-navigate", failed);
        target.once("unresponsive", failed);
        try { target.send(IPC_CHANNELS.UPDATE_MENU, { id, notice, deadline }); }
        catch { failed(); }
      });
    },
    dispose() {
      disposed = true;
      pending?.finish(false);
    },
  };
}

export function installDesktopUpdaterIpc<TEvent extends UpdaterIpcEvent = UpdaterIpcEvent>(
  options: InstallDesktopUpdaterIpcOptions<TEvent>,
): DesktopUpdaterIpcController {
  const { ipcMain, updates, isTrustedInvoke, getBroadcastTargets } = options;
  let disposed = false;

  const readySnooze = createReadySnooze({ notify: (state) => {
    for (const target of getBroadcastTargets()) {
      try {
        if (!target.isDestroyed()) target.send(IPC_CHANNELS.UPDATE_READY_SNOOZE_STATE, state as never);
      } catch (error) { options.log?.(`updates: failed to broadcast snooze: ${String(error)}`); }
    }
  } });

  const assertTrusted = (event: TEvent): void => {
    if (!isTrustedInvoke(event)) {
      throw new Error("Untrusted IPC sender.");
    }
  };

  const menu = menuDelivery(options, assertTrusted);
  ipcMain.handle(IPC_CHANNELS.UPDATE_GET_STATE, (event): DesktopUpdateState => {
    assertTrusted(event);
    return updates.getState();
  });

  ipcMain.handle(IPC_CHANNELS.UPDATE_READY_SNOOZE_GET, (event) => { assertTrusted(event); return readySnooze.get(); });
  ipcMain.handle(IPC_CHANNELS.UPDATE_READY_SNOOZE, (event, version) => {
    assertTrusted(event);
    // Not a version: nothing is snoozed.
    if (typeof version !== "string" || version.trim().length === 0 || version.length > 128) return readySnooze.get();
    return readySnooze.snooze(version);
  });

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_SET_CHANNEL,
    async (event, channel: unknown): Promise<DesktopUpdateState> => {
      assertTrusted(event);
      if (!isDesktopUpdateChannel(channel)) {
        throw new UpdateDiagnostic("updateDiagnostic54");
      }
      if (options.buildDefaultChannel === "dev" && channel !== "dev") {
        throw new UpdateDiagnostic("updateDiagnostic55");
      }
      if (options.channelLocked === true && channel !== options.buildDefaultChannel) {
        throw new UpdateDiagnostic("updateDiagnostic56");
      }
      if (
        options.buildDefaultChannel !== undefined &&
        options.buildDefaultChannel !== "dev" &&
        channel === "dev"
      ) {
        throw new UpdateDiagnostic("updateDiagnostic57");
      }
      const state = await updates.setChannel(channel);
      if (options.onChannelChanged !== undefined) {
        try {
          await options.onChannelChanged(channel);
        } catch (error) {
          options.log?.(`updates: could not persist update channel: ${String(error)}`);
        }
      }
      return state;
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY,
    async (event, policy: unknown): Promise<DesktopUpdateState> => {
      assertTrusted(event);
      if (!isDesktopUpdateInstallPolicy(policy)) {
        throw new UpdateDiagnostic("updateDiagnostic58");
      }
      const state = updates.setInstallPolicy(policy);
      if (options.onInstallPolicyChanged !== undefined) {
        try {
          await options.onInstallPolicyChanged(policy);
        } catch (error) {
          options.log?.(`updates: could not persist update install policy: ${String(error)}`);
        }
      }
      return state;
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_CHECK,
    async (event): Promise<{ checked: boolean; state: DesktopUpdateState }> => {
      assertTrusted(event);
      return updates.check();
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_DOWNLOAD,
    async (event): Promise<UpdateActionResult> => {
      assertTrusted(event);
      return updates.download();
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_INSTALL,
    async (event, rawRequest?: unknown): Promise<UpdateActionResult> => {
      assertTrusted(event);
      const request = parseInstallRequest(rawRequest);
      return installFromRenderer(options, request, readySnooze);
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_FORCE_QUIT_AND_RELAUNCH,
    async (event): Promise<UpdateActionResult> => {
      assertTrusted(event);
      if (typeof updates.forceQuitAndRelaunch === "function") {
        return updates.forceQuitAndRelaunch();
      }
      return { accepted: false, completed: false, state: updates.getState() };
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_OPEN_LOG,
    async (event): Promise<boolean> => {
      assertTrusted(event);
      return (await options.openUpdateLog?.()) ?? false;
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_RESTART_HOST,
    async (event, raw?: unknown): Promise<RestartHostResult> => {
      assertTrusted(event);
      if (options.restartHost === undefined) return { kind: "refused", reason: desktopText("hostReasonNotAttached") };
      // Only the person's confirmed answer ends running work; anything else asks the host first.
      return options.restartHost(typeof raw === "object" && raw !== null && (raw as { force?: unknown }).force === true);
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_DISMISS_POST_UPDATE,
    (event): DesktopUpdateState => {
      assertTrusted(event);
      return updates.dismissPostUpdate?.() ?? updates.getState();
    },
  );

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE,
    async (event): Promise<ConfirmUpdateWorkspaceResult> => {
      assertTrusted(event);
      const raw = await options.confirmWorkspaceMounted?.();
      const result = normalizeConfirmWorkspaceResult(raw);
      if (result.confirmed && result.appliedUpdate !== undefined) {
        updates.noteAppliedUpdate?.(result.appliedUpdate);
      }
      return result;
    },
  );

  const sendStateToTarget = (target: UpdaterBroadcastTarget, state: DesktopUpdateState): void => {
    try {
      if (target.isDestroyed()) return;
      target.send(IPC_CHANNELS.UPDATE_STATE, state);
    } catch (error) {
      options.log?.(`updates: failed to broadcast update state: ${String(error)}`);
    }
  };

  const unsubscribe = updates.subscribe((state) => {
    if (disposed) return;
    for (const target of getBroadcastTargets()) {
      sendStateToTarget(target, state);
    }
  });

  return {
    readySnooze,
    presentMenuResult: menu.presentMenuResult,
    syncTarget(target: UpdaterBroadcastTarget): void {
      if (disposed) return;
      sendStateToTarget(target, updates.getState());
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      menu.dispose();
      readySnooze.dispose();
      unsubscribe();
      for (const channel of HANDLED_UPDATE_CHANNELS) {
        ipcMain.removeHandler(channel);
      }
      options.onDispose?.();
      updates.dispose();
    },
  };
}
