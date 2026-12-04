import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { DesktopUpdateInstallPolicy, DesktopUpdates, UpdateActionResult } from "./DesktopUpdates.ts";
import { isDesktopUpdateChannel, isDesktopUpdateInstallPolicy } from "./FileUpdateStorage.ts";
import type { DesktopUpdateChannel } from "./updateChannels.ts";
import type { DesktopUpdateState } from "./updateMachine.ts";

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
  >;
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
  readonly confirmWorkspaceMounted?: () => Promise<boolean>;
  readonly onDispose?: () => void;
  readonly log?: (line: string) => void;
}

export interface DesktopUpdaterIpcController {
  /** Sends the current update state snapshot to a newly loaded renderer target. */
  syncTarget(target: UpdaterBroadcastTarget): void;
  dispose(): void;
}

const HANDLED_UPDATE_CHANNELS = [
  IPC_CHANNELS.UPDATE_GET_STATE,
  IPC_CHANNELS.UPDATE_SET_CHANNEL,
  IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY,
  IPC_CHANNELS.UPDATE_CHECK,
  IPC_CHANNELS.UPDATE_DOWNLOAD,
  IPC_CHANNELS.UPDATE_INSTALL,
  IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE,
] as const;

export function installDesktopUpdaterIpc<TEvent extends UpdaterIpcEvent = UpdaterIpcEvent>(
  options: InstallDesktopUpdaterIpcOptions<TEvent>,
): DesktopUpdaterIpcController {
  const { ipcMain, updates, isTrustedInvoke, getBroadcastTargets } = options;
  let disposed = false;

  const assertTrusted = (event: TEvent): void => {
    if (!isTrustedInvoke(event)) {
      throw new Error("Untrusted IPC sender.");
    }
  };

  ipcMain.handle(IPC_CHANNELS.UPDATE_GET_STATE, (event): DesktopUpdateState => {
    assertTrusted(event);
    return updates.getState();
  });

  ipcMain.handle(
    IPC_CHANNELS.UPDATE_SET_CHANNEL,
    async (event, channel: unknown): Promise<DesktopUpdateState> => {
      assertTrusted(event);
      if (!isDesktopUpdateChannel(channel)) {
        throw new Error("Invalid desktop update channel.");
      }
      if (options.buildDefaultChannel === "dev" && channel !== "dev") {
        throw new Error("Cannot change the desktop update channel in a Dev build.");
      }
      if (options.channelLocked === true && channel !== options.buildDefaultChannel) {
        throw new Error("Cannot change the desktop update channel in a Nightly build.");
      }
      if (
        options.buildDefaultChannel !== undefined &&
        options.buildDefaultChannel !== "dev" &&
        channel === "dev"
      ) {
        throw new Error("Cannot switch a release or nightly build to the dev update channel.");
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
        throw new Error("Invalid desktop update install policy.");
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
    async (event): Promise<UpdateActionResult> => {
      assertTrusted(event);
      if (options.beforeInstall !== undefined) {
        await options.beforeInstall();
      }
      return updates.install();
    },
  );

  ipcMain.handle(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE, async (event): Promise<boolean> => {
    assertTrusted(event);
    return (await options.confirmWorkspaceMounted?.()) ?? false;
  });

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
    syncTarget(target: UpdaterBroadcastTarget): void {
      if (disposed) return;
      sendStateToTarget(target, updates.getState());
    },
    dispose(): void {
      if (disposed) return;
      disposed = true;
      unsubscribe();
      for (const channel of HANDLED_UPDATE_CHANNELS) {
        ipcMain.removeHandler(channel);
      }
      options.onDispose?.();
      updates.dispose();
    },
  };
}
