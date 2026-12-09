import { accessSync, constants, statfsSync } from "node:fs";
import { dirname } from "node:path";
import {
  isDesktopUpdateChannelLocked,
  resolveDefaultDesktopUpdateChannel,
  type DesktopUpdateChannel,
} from "./updateChannels.ts";
import {
  classifyDesktopUpdateInstallation,
  getDesktopUpdateInstallationMessage,
} from "./updateInstallation.ts";
import {
  isWindowsDefaultInstallFolder,
  resolveWindowsInstallIdentity,
  type WindowsInstallPathProbes,
} from "./windowsUpdateInstaller.ts";

export interface DesktopUpdateRuntimeInfo {
  readonly hostArch: string;
  readonly appArch: string;
  readonly runningUnderArm64Translation: boolean;
}

export interface UpdateInstallationFsProbes {
  readonly accessSync?: (path: string, mode?: number) => void;
  readonly statfsSync?: (path: string) => unknown;
}

export interface DetectUpdateEnvironmentInput {
  readonly appVersion: string;
  readonly bundleId?: string;
  readonly savedChannel?: unknown;
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly runningUnderARM64Translation?: boolean;
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly appBundlePath?: string | null;
  readonly probes?: UpdateInstallationFsProbes;
  /** Windows: LOCALAPPDATA locates the default install folder (default: process.env). */
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly windowsPaths?: WindowsInstallPathProbes;
}

export interface DetectedUpdateEnvironment {
  readonly channel: DesktopUpdateChannel;
  readonly runtimeInfo: DesktopUpdateRuntimeInfo;
  readonly installationNotice?: string;
}

/** Extracts the enclosing macOS `.app` bundle path from an executable or resource path. */
export function resolveMacAppBundlePath(filePath: string | undefined): string | null {
  if (typeof filePath !== "string" || filePath.trim().length === 0) return null;
  const contentsIndex = filePath.indexOf(".app/Contents/");
  if (contentsIndex >= 0) {
    return filePath.slice(0, contentsIndex + ".app".length);
  }
  if (filePath.endsWith(".app")) {
    return filePath;
  }
  return null;
}

function getErrnoCode(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const code = (error as NodeJS.ErrnoException).code;
  return typeof code === "string" ? code : undefined;
}

function probeWritableAndReadOnly(
  targetPath: string,
  probes: UpdateInstallationFsProbes,
): { readonly writable: boolean; readonly readOnlyVolume: boolean } {
  const checkAccess = probes.accessSync ?? accessSync;
  const checkStatfs = probes.statfsSync ?? statfsSync;

  let readOnlyVolume = false;
  try {
    const fsInfo = checkStatfs(targetPath);
    if (
      typeof fsInfo === "object" &&
      fsInfo !== null &&
      "readOnly" in fsInfo &&
      (fsInfo as { readonly readOnly?: unknown }).readOnly === true
    ) {
      readOnlyVolume = true;
    }
  } catch (error) {
    if (getErrnoCode(error) === "EROFS") {
      readOnlyVolume = true;
    }
  }

  let writable = true;
  try {
    checkAccess(targetPath, constants.W_OK);
  } catch (error) {
    writable = false;
    if (getErrnoCode(error) === "EROFS") {
      readOnlyVolume = true;
    }
  }

  return { writable, readOnlyVolume };
}

export function detectDesktopUpdateInstallationNotice(input: {
  readonly platform?: NodeJS.Platform;
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly appBundlePath?: string | null;
  readonly probes?: UpdateInstallationFsProbes;
  readonly bundleId?: string;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly windowsPaths?: WindowsInstallPathProbes;
}): string | undefined {
  const platform = input.platform ?? process.platform;
  if (platform === "win32") return detectWindowsInstallationNotice(input);
  if (platform !== "darwin") return undefined;
  if (input.isPackaged === false) return undefined;

  const bundlePath =
    input.appBundlePath !== undefined
      ? input.appBundlePath
      : resolveMacAppBundlePath(input.execPath ?? process.execPath);
  if (bundlePath === null || bundlePath.trim().length === 0) return undefined;

  const probes = input.probes ?? {};
  const bundleProbe = probeWritableAndReadOnly(bundlePath, probes);
  const parentProbe = probeWritableAndReadOnly(dirname(bundlePath), probes);

  const reason = classifyDesktopUpdateInstallation({
    platform,
    appBundlePath: bundlePath,
    bundleWritable: bundleProbe.writable,
    parentWritable: parentProbe.writable,
    readOnlyVolume: bundleProbe.readOnlyVolume || parentProbe.readOnlyVolume,
  });

  return reason === null ? undefined : getDesktopUpdateInstallationMessage(reason);
}

/** An installed Windows release outside the folder its installer updates (the same check the install runs). */
function detectWindowsInstallationNotice(input: {
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly bundleId?: string;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly windowsPaths?: WindowsInstallPathProbes;
}): string | undefined {
  if (input.isPackaged === false) return undefined;
  const execPath = input.execPath ?? process.execPath;
  let identity: ReturnType<typeof resolveWindowsInstallIdentity>;
  try {
    identity = resolveWindowsInstallIdentity(input.bundleId, execPath);
  } catch {
    // Not an installed release (a dev build): it does not install updates at all.
    return undefined;
  }
  const reason = classifyDesktopUpdateInstallation({
    platform: "win32",
    appBundlePath: execPath,
    bundleWritable: true,
    parentWritable: true,
    readOnlyVolume: false,
    windowsDefaultFolder: isWindowsDefaultInstallFolder(execPath, identity, input.env ?? process.env, input.windowsPaths),
  });
  return reason === null ? undefined : getDesktopUpdateInstallationMessage(reason);
}

export function detectDesktopUpdateRuntimeInfo(input: {
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly runningUnderARM64Translation?: boolean;
} = {}): DesktopUpdateRuntimeInfo {
  const platform = input.platform ?? process.platform;
  const appArch = input.arch ?? process.arch;
  const runningUnderArm64Translation = input.runningUnderARM64Translation === true;
  const hostArch =
    platform === "darwin" && appArch === "x64" && runningUnderArm64Translation ? "arm64" : appArch;
  return {
    hostArch,
    appArch,
    runningUnderArm64Translation,
  };
}

export function resolveInitialDesktopUpdateChannel(input: {
  readonly appVersion: string;
  readonly bundleId?: string;
  readonly savedChannel?: unknown;
}): DesktopUpdateChannel {
  const defaultChannel = resolveDefaultDesktopUpdateChannel(input.appVersion, input.bundleId);
  if (defaultChannel === "dev") return "dev";
  // GOAT 2 (Nightly) ignores a saved channel: it is locked to nightly.
  if (isDesktopUpdateChannelLocked(input.bundleId)) return defaultChannel;
  if (input.savedChannel === "latest" || input.savedChannel === "nightly") {
    return input.savedChannel;
  }
  return defaultChannel;
}

export function detectUpdateEnvironment(
  input: DetectUpdateEnvironmentInput,
): DetectedUpdateEnvironment {
  const channel = resolveInitialDesktopUpdateChannel({
    appVersion: input.appVersion,
    ...(input.bundleId !== undefined ? { bundleId: input.bundleId } : {}),
    ...(input.savedChannel !== undefined ? { savedChannel: input.savedChannel } : {}),
  });
  const runtimeInfo = detectDesktopUpdateRuntimeInfo({
    ...(input.platform !== undefined ? { platform: input.platform } : {}),
    ...(input.arch !== undefined ? { arch: input.arch } : {}),
    ...(input.runningUnderARM64Translation !== undefined
      ? { runningUnderARM64Translation: input.runningUnderARM64Translation }
      : {}),
  });
  const installationNotice = detectDesktopUpdateInstallationNotice({
    ...(input.platform !== undefined ? { platform: input.platform } : {}),
    ...(input.isPackaged !== undefined ? { isPackaged: input.isPackaged } : {}),
    ...(input.execPath !== undefined ? { execPath: input.execPath } : {}),
    ...(input.appBundlePath !== undefined ? { appBundlePath: input.appBundlePath } : {}),
    ...(input.probes !== undefined ? { probes: input.probes } : {}),
    ...(input.bundleId !== undefined ? { bundleId: input.bundleId } : {}),
    ...(input.env !== undefined ? { env: input.env } : {}),
    ...(input.windowsPaths !== undefined ? { windowsPaths: input.windowsPaths } : {}),
  });

  return {
    channel,
    runtimeInfo,
    ...(installationNotice !== undefined ? { installationNotice } : {}),
  };
}
