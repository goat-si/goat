import { randomUUID } from "node:crypto";
import { BrowserWindow, shell, type IpcMainInvokeEvent } from "electron";
import type { MacPermissionTarget } from "./permissions/MacPermissionHelper.ts";

type Subsystems = typeof import("./mainSubsystems.ts");

export function desktopSettingsDeps(event: IpcMainInvokeEvent, input: {
  readonly trustedInvoke: (event: { readonly sender: Electron.WebContents; readonly senderFrame: Electron.WebFrameMain | null }) => boolean;
  readonly lazy: Subsystems;
  readonly DATA_DIR: string;
  readonly cuaSafetyBridge: ReturnType<Subsystems["createCuaSafetyBridge"]>;
  readonly log: (line: string) => void;
}) {
  const { trustedInvoke, lazy, DATA_DIR, cuaSafetyBridge, log } = input;
  return {
    trustedInvoke,
    platform: process.platform,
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

