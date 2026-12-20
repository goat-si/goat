// Electron runtime adapter for Discussion #2667 ("Open at login").
// Loaded lazily via mainSubsystems.ts so both this adapter and loginItemSettings.ts stay out of the boot chunk.
import { existsSync } from "node:fs";
import { app } from "electron";
import {
  getDesktopLoginItemState,
  setDesktopLoginItemEnabled,
  type DesktopLoginItemState,
  type ElectronLoginItemReadOptions,
  type ElectronLoginItemSettingsInput,
} from "./loginItemSettings.ts";

function electronLoginItemDeps<E>(
  trustedInvoke: (event: E) => boolean,
  log: (line: string) => void,
) {
  return {
    trustedInvoke,
    platform: process.platform,
    isPackaged: app.isPackaged,
    defaultApp: process.defaultApp,
    execPath: process.execPath,
    existsSync,
    readLoginItem: (options?: ElectronLoginItemReadOptions) =>
      options ? app.getLoginItemSettings(options) : app.getLoginItemSettings(),
    writeLoginItem: (settings: ElectronLoginItemSettingsInput) =>
      app.setLoginItemSettings(settings),
    log,
  };
}

export function handleDesktopLoginItemGet<E>(
  event: E,
  trustedInvoke: (event: E) => boolean,
  log: (line: string) => void,
): DesktopLoginItemState {
  return getDesktopLoginItemState(event, electronLoginItemDeps(trustedInvoke, log));
}

export function handleDesktopLoginItemSet<E>(
  event: E,
  enabled: unknown,
  trustedInvoke: (event: E) => boolean,
  log: (line: string) => void,
): DesktopLoginItemState {
  return setDesktopLoginItemEnabled(event, enabled, electronLoginItemDeps(trustedInvoke, log));
}
