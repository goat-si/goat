import { accessSync, constants, existsSync, mkdtempSync, rmdirSync } from "node:fs";
import { dirname, join } from "node:path";
import {
  isDesktopUpdateChannelLocked,
  resolveDefaultDesktopUpdateChannel,
  type DesktopUpdateChannel,
} from "./updateChannels.ts";
import {
  classifyDesktopUpdateInstallation,
  getDesktopUpdateInstallationMessage,
  isMacAppTranslocatedPath,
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
  readonly probeDirectoryWritable?: (path: string) => void;
  readonly existsSync?: (path: string) => boolean;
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
  readonly installationReason?: import("./updateInstallation.ts").DesktopUpdateInstallationReason;
  readonly autoDownloadBlocked?: boolean;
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
  let readOnlyVolume = false;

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

export function detectDesktopUpdateInstallationReason(input: {
  readonly platform?: NodeJS.Platform;
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly appBundlePath?: string | null;
  readonly probes?: UpdateInstallationFsProbes;
  readonly bundleId?: string;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly windowsPaths?: WindowsInstallPathProbes;
}): import("./updateInstallation.ts").DesktopUpdateInstallationReason | null {
  const platform = input.platform ?? process.platform;
  if (platform === "win32") return detectWindowsInstallationReason(input);
  if (platform === "linux") return detectLinuxInstallationReason(input);
  if (platform !== "darwin") return null;
  if (input.isPackaged === false) return null;

  const bundlePath =
    input.appBundlePath !== undefined
      ? input.appBundlePath
      : resolveMacAppBundlePath(input.execPath ?? process.execPath);
  if (isMacAppTranslocatedPath(bundlePath) || isMacAppTranslocatedPath(input.execPath ?? process.execPath)) {
    return "translocated";
  }
  if (bundlePath === null || bundlePath.trim().length === 0) return null;

  const probes = input.probes ?? {};
  const bundleProbe = probeWritableAndReadOnly(bundlePath, probes);
  const parentProbe = probeWritableAndReadOnly(dirname(bundlePath), probes);
  const contentsProbe = probeWritableAndReadOnly(join(bundlePath, "Contents"), probes);
  let readOnlyVolume =
    bundleProbe.readOnlyVolume || parentProbe.readOnlyVolume || contentsProbe.readOnlyVolume;
  let parentWritable = parentProbe.writable;
  try {
    const probe = probes.probeDirectoryWritable ?? ((path: string) => {
      const temporary = mkdtempSync(join(path, ".goat2-write-probe-"));
      rmdirSync(temporary);
    });
    probe(dirname(bundlePath));
  } catch (error) {
    const code = getErrnoCode(error);
    if (code === "EROFS") readOnlyVolume = true;
    else if (code === "EACCES" || code === "EPERM") parentWritable = false;
  }

  return classifyDesktopUpdateInstallation({
    platform,
    appBundlePath: bundlePath,
    bundleWritable: bundleProbe.writable && contentsProbe.writable,
    parentWritable,
    readOnlyVolume,
  });
}

export function detectDesktopUpdateInstallationNotice(
  input: {
    readonly platform?: NodeJS.Platform;
    readonly isPackaged?: boolean;
    readonly execPath?: string;
    readonly appBundlePath?: string | null;
    readonly probes?: UpdateInstallationFsProbes;
    readonly bundleId?: string;
    readonly env?: Readonly<Record<string, string | undefined>>;
    readonly windowsPaths?: WindowsInstallPathProbes;
  },
  resolvedReason?: import("./updateInstallation.ts").DesktopUpdateInstallationReason | null,
): string | undefined {
  const reason = resolvedReason !== undefined ? resolvedReason : detectDesktopUpdateInstallationReason(input);
  return reason === null ? undefined : getDesktopUpdateInstallationMessage(reason);
}

/** L7: Detect Linux Flatpak, Snap, Nix, and read-only / system-owned prefixes pre-download. */
function detectLinuxInstallationReason(input: {
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly probes?: UpdateInstallationFsProbes;
  readonly env?: Readonly<Record<string, string | undefined>>;
}): import("./updateInstallation.ts").DesktopUpdateInstallationReason | null {
  if (input.isPackaged === false) return null;
  const env = input.env ?? process.env;
  const probes = input.probes ?? {};
  const checkExists = probes.existsSync ?? existsSync;
  const execPath = input.execPath ?? process.execPath;

  const isFlatpak = Boolean(env["FLATPAK_ID"]?.trim()) || checkExists("/.flatpak-info");
  if (isFlatpak) {
    return classifyDesktopUpdateInstallation({
      platform: "linux",
      appBundlePath: execPath,
      bundleWritable: false,
      parentWritable: false,
      readOnlyVolume: true,
      linuxPackageManager: "flatpak",
    });
  }
  const isSnap = Boolean(env["SNAP"]?.trim()) || execPath.startsWith("/snap/");
  if (isSnap) {
    return classifyDesktopUpdateInstallation({
      platform: "linux",
      appBundlePath: execPath,
      bundleWritable: false,
      parentWritable: false,
      readOnlyVolume: true,
      linuxPackageManager: "snap",
    });
  }
  if (execPath.startsWith("/nix/store/")) {
    return classifyDesktopUpdateInstallation({
      platform: "linux",
      appBundlePath: execPath,
      bundleWritable: false,
      parentWritable: false,
      readOnlyVolume: true,
      linuxPackageManager: "nix",
    });
  }

  const appImage = typeof env["APPIMAGE"] === "string" && env["APPIMAGE"].trim().length > 0 ? env["APPIMAGE"].trim() : null;
  const target = appImage ?? dirname(execPath);
  const targetProbe = probeWritableAndReadOnly(target, probes);
  const parentProbe = probeWritableAndReadOnly(dirname(target), probes);
  const isSystemPrefix = target.startsWith("/usr/") || target === "/usr" || target.startsWith("/opt/") || target === "/opt";
  let readOnlyVolume = targetProbe.readOnlyVolume || parentProbe.readOnlyVolume;
  if (!readOnlyVolume && isSystemPrefix && (!targetProbe.writable || !parentProbe.writable)) {
    readOnlyVolume = true;
  }
  return classifyDesktopUpdateInstallation({
    platform: "linux",
    appBundlePath: target,
    bundleWritable: targetProbe.writable,
    parentWritable: parentProbe.writable,
    readOnlyVolume,
  });
}

/** An installed Windows release outside the folder its installer updates (the same check the install runs). */
function detectWindowsInstallationReason(input: {
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly bundleId?: string;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly windowsPaths?: WindowsInstallPathProbes;
}): import("./updateInstallation.ts").DesktopUpdateInstallationReason | null {
  if (input.isPackaged === false) return null;
  const execPath = input.execPath ?? process.execPath;
  let identity: ReturnType<typeof resolveWindowsInstallIdentity>;
  try {
    identity = resolveWindowsInstallIdentity(input.bundleId, execPath);
  } catch {
    // Not an installed release (a dev build): it does not install updates at all.
    return null;
  }
  return classifyDesktopUpdateInstallation({
    platform: "win32",
    appBundlePath: execPath,
    bundleWritable: true,
    parentWritable: true,
    readOnlyVolume: false,
    windowsDefaultFolder: isWindowsDefaultInstallFolder(execPath, identity, input.env ?? process.env, input.windowsPaths),
  });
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
  const installationInput = {
    ...(input.platform !== undefined ? { platform: input.platform } : {}),
    ...(input.isPackaged !== undefined ? { isPackaged: input.isPackaged } : {}),
    ...(input.execPath !== undefined ? { execPath: input.execPath } : {}),
    ...(input.appBundlePath !== undefined ? { appBundlePath: input.appBundlePath } : {}),
    ...(input.probes !== undefined ? { probes: input.probes } : {}),
    ...(input.bundleId !== undefined ? { bundleId: input.bundleId } : {}),
    ...(input.env !== undefined ? { env: input.env } : {}),
    ...(input.windowsPaths !== undefined ? { windowsPaths: input.windowsPaths } : {}),
  };
  const installationReason = detectDesktopUpdateInstallationReason(installationInput);
  const installationNotice = detectDesktopUpdateInstallationNotice(installationInput, installationReason);
  const autoDownloadBlocked =
    installationReason === "translocated" ||
    installationReason === "read-only-volume" ||
    installationReason === "linux-flatpak" ||
    installationReason === "linux-snap" ||
    installationReason === "linux-nix" ||
    installationReason === "linux-read-only" ||
    installationReason === "windows-custom-folder";

  return {
    channel,
    runtimeInfo,
    ...(installationNotice !== undefined ? { installationNotice } : {}),
    ...(installationReason !== null ? { installationReason } : {}),
    ...(autoDownloadBlocked ? { autoDownloadBlocked: true } : {}),
  };
}
