import { randomUUID } from "node:crypto";
import { BrowserWindow, shell, type IpcMain, type IpcMainInvokeEvent } from "electron";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import type { MacPermissionTarget } from "./permissions/MacPermissionHelper.ts";

type Subsystems = typeof import("./mainSubsystems.ts");

export function desktopSettingsDeps(event: IpcMainInvokeEvent, input: {
  readonly trustedInvoke: (event: { readonly sender: Electron.WebContents; readonly senderFrame: Electron.WebFrameMain | null }) => boolean;
  readonly lazy: Subsystems;
  readonly DATA_DIR: string;
  readonly cuaSafetyBridge: ReturnType<Subsystems["withAutoStage"]>;
  readonly log: (line: string) => void;
}) {
  const { trustedInvoke, lazy, DATA_DIR, cuaSafetyBridge, log } = input;
  return {
    trustedInvoke,
    platform: process.platform,
    macosVersion: process.platform === "darwin" ? process.getSystemVersion() : null,
    openExternal: (url: string) => shell.openExternal(url),
    resolveTarget: (rawTarget: unknown) =>
      lazy.resolveLocalGuideTarget(rawTarget, process.execPath, { dataDir: DATA_DIR }),
    showGuide: async (permission: "accessibility" | "screen-recording", target?: MacPermissionTarget) => {
      try {
        const ownBundle = lazy.ownGuideBundle(process.execPath);
        const canonicalOwn = ownBundle
          ? (lazy.resolveTrustedGuideTarget(ownBundle, "local", process.execPath) ?? ownBundle)
          : undefined;
        const isHelperTarget = target !== undefined && target.bundlePath !== canonicalOwn;
        await lazy.showPermissionGuide(randomUUID(), permission, "local", {
          owner: BrowserWindow.fromWebContents(event.sender),
          ...(target ? { target } : {}),
          ...(isHelperTarget
            ? { isGranted: () => cuaSafetyBridge.checkPermissionGrant(permission) }
            : {}),
          onGranted: () => {
            void cuaSafetyBridge.invalidateReadiness();
          },
        });
      } catch (error) {
        log(`Could not show permission helper: ${String(error)}`);
      }
    },
  };
}

export function registerDesktopSettingsIpc(input: {
  readonly ipcMain: IpcMain;
  readonly trustedInvoke: (event: { readonly sender: Electron.WebContents; readonly senderFrame: Electron.WebFrameMain | null }) => boolean;
  readonly getLazy: () => Subsystems;
  readonly DATA_DIR: string;
  readonly getCuaSafetyBridge: () => ReturnType<Subsystems["withAutoStage"]>;
  readonly log: (line: string) => void;
}): void {
  const { ipcMain, trustedInvoke, getLazy, DATA_DIR, getCuaSafetyBridge, log } = input;
  const settingsDeps = (event: Electron.IpcMainInvokeEvent) => desktopSettingsDeps(event, {
    trustedInvoke, lazy: getLazy(), DATA_DIR, cuaSafetyBridge: getCuaSafetyBridge(), log,
  });
  ipcMain.handle(IPC_CHANNELS.OPEN_SYSTEM_SETTINGS, (event, pane: unknown, target: unknown) =>
    getLazy().openSystemSettings(event, pane, settingsDeps(event), target),
  );
  ipcMain.handle(IPC_CHANNELS.OPEN_PERMISSION_GUIDE, (event, pane: unknown, target: unknown) =>
    getLazy().openPermissionGuide(event, pane, settingsDeps(event), target),
  );
  ipcMain.handle(IPC_CHANNELS.REQUEST_COMPUTER_USE_PERMISSION, (event) =>
    getLazy().requestComputerUsePermissionPrompt(event, {
      trustedInvoke,
      platform: process.platform,
      requestHost: () => getCuaSafetyBridge().requestPermissionPrompt(),
    }),
  );
  ipcMain.handle(IPC_CHANNELS.CLOSE_PERMISSION_GUIDE, (event) =>
    getLazy().closePermissionGuideIpc(event, {
      trustedInvoke,
      platform: process.platform,
      closeGuide: () => {
        getLazy().closeLocalPermissionGuide();
        void getCuaSafetyBridge().invalidateReadiness();
      },
    }),
  );
  // Legacy settings callers see the retired HUD as disabled, including on upgrades.
  // Both answers are constant and touch no state, so any sender gets the same false (no trust check needed).
  ipcMain.handle(IPC_CHANNELS.CUA_MINI_HUD_GET_ENABLED, () => false);
  ipcMain.handle(IPC_CHANNELS.CUA_MINI_HUD_SET_ENABLED, () => false);
  const autoStageOff = { supported: false, enabled: false };
  ipcMain.handle(IPC_CHANNELS.AUTO_STAGE_GET, (event) =>
    trustedInvoke(event) ? getCuaSafetyBridge().autoStage.state() : autoStageOff,
  );
  ipcMain.handle(IPC_CHANNELS.AUTO_STAGE_SET, (event, enabled: unknown) =>
    trustedInvoke(event) && typeof enabled === "boolean" ? getCuaSafetyBridge().autoStage.setEnabled(enabled) : autoStageOff,
  );
  ipcMain.handle(IPC_CHANNELS.LOGIN_ITEM_GET_STATE, (event) =>
    getLazy().handleDesktopLoginItemGet(event, trustedInvoke, log),
  );
  ipcMain.handle(IPC_CHANNELS.CHROMIUM_SANDBOX_GET_STATUS, (event) =>
    getLazy().handleChromiumSandboxStatus(event, trustedInvoke, getLazy().chromiumSandbox(log)),
  );
  ipcMain.handle(IPC_CHANNELS.LOGIN_ITEM_SET_ENABLED, (event, enabled: unknown) =>
    getLazy().handleDesktopLoginItemSet(event, enabled, trustedInvoke, log),
  );
}

