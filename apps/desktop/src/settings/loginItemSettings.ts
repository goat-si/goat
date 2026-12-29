// Re-read Windows state after writes because Group Policy or Task Manager can silently prevent startup.
// On macOS this registers the GUI bundle independently of the host LaunchAgent.
import { win32 as win32Path } from "node:path";

export type DesktopLoginItemUnsupportedReason = "unsupported_platform" | "unpackaged";
export type DesktopLoginItemSystemState = "enabled" | "disabled" | "disabled_by_os" | "requires_approval";
export type DesktopLoginItemErrorCode =
  | "untrusted"
  | "invalid_input"
  | "unsupported_platform"
  | "unpackaged"
  | "read_failed"
  | "write_failed"
  | "os_refused";

export interface DesktopLoginItemState {
  readonly supported: boolean;
  readonly enabled: boolean;
  readonly systemState: DesktopLoginItemSystemState | null;
  readonly unsupportedReason: DesktopLoginItemUnsupportedReason | null;
  readonly ok: boolean;
  readonly errorCode: DesktopLoginItemErrorCode | null;
}

export interface WindowsLoginItemTarget {
  readonly path: string;
  readonly args: readonly string[];
}

export interface ElectronLoginItemSettingsSnapshot {
  readonly openAtLogin: boolean;
  readonly executableWillLaunchAtLogin?: boolean;
  readonly status?: string;
}

export interface ElectronLoginItemSettingsInput {
  readonly openAtLogin: boolean;
  readonly path?: string;
  readonly args?: string[];
}

export interface ElectronLoginItemReadOptions {
  readonly path?: string;
  readonly args?: string[];
}

export interface LoginItemIpcDeps<E> {
  readonly trustedInvoke: (event: E) => boolean;
  readonly platform: NodeJS.Platform;
  readonly isPackaged: boolean;
  readonly defaultApp?: boolean | undefined;
  readonly execPath: string;
  readonly existsSync: (path: string) => boolean;
  readonly readLoginItem: (options?: ElectronLoginItemReadOptions) => ElectronLoginItemSettingsSnapshot;
  readonly writeLoginItem: (settings: ElectronLoginItemSettingsInput) => void;
  readonly log: (line: string) => void;
}

const SQUIRREL_APP_DIR = /^app-\d/iu;
const MAC_ELECTRON_DEV_SUFFIX = "/electron.app/contents/macos/electron";

function errorState(
  errorCode: DesktopLoginItemErrorCode,
  options: {
    readonly supported?: boolean;
    readonly enabled?: boolean;
    readonly systemState?: DesktopLoginItemSystemState | null;
    readonly unsupportedReason?: DesktopLoginItemUnsupportedReason | null;
  } = {},
): DesktopLoginItemState {
  return {
    supported: options.supported ?? false,
    enabled: options.enabled ?? false,
    systemState: options.systemState ?? null,
    unsupportedReason: options.unsupportedReason ?? null,
    ok: false,
    errorCode,
  };
}

// Squirrel's app directory changes with each release, so launch through Update.exe.
export function resolveWindowsLoginItemTarget(input: {
  readonly execPath: string;
  readonly existsSync: (path: string) => boolean;
}): WindowsLoginItemTarget | null {
  const execPath = input.execPath.trim();
  if (execPath.length === 0) return null;
  const exeDir = win32Path.dirname(execPath);
  const exeName = win32Path.basename(execPath);
  if (exeName.length === 0) return null;
  const dirName = win32Path.basename(exeDir);
  if (SQUIRREL_APP_DIR.test(dirName)) {
    const updateExe = win32Path.resolve(exeDir, "..", "Update.exe");
    if (input.existsSync(updateExe)) {
      const processStartArg = /\s/u.test(exeName) ? `"${exeName}"` : exeName;
      return {
        path: updateExe,
        args: ["--processStart", processStartArg],
      };
    }
  }
  return {
    path: execPath,
    args: [],
  };
}

export function isPackagedLoginItemTargetSafe(input: {
  readonly platform: NodeJS.Platform;
  readonly isPackaged: boolean;
  readonly defaultApp?: boolean | undefined;
  readonly execPath: string;
}): { readonly supported: true } | { readonly supported: false; readonly reason: DesktopLoginItemUnsupportedReason } {
  if (input.platform !== "win32" && input.platform !== "darwin") {
    return { supported: false, reason: "unsupported_platform" };
  }
  if (!input.isPackaged || input.defaultApp === true) {
    return { supported: false, reason: "unpackaged" };
  }
  const trimmed = input.execPath.trim();
  if (trimmed.length === 0) {
    return { supported: false, reason: "unpackaged" };
  }
  if (input.platform === "win32") {
    if (win32Path.basename(trimmed).toLowerCase() === "electron.exe") {
      return { supported: false, reason: "unpackaged" };
    }
  } else if (trimmed.replaceAll("\\", "/").toLowerCase().endsWith(MAC_ELECTRON_DEV_SUFFIX)) {
    return { supported: false, reason: "unpackaged" };
  }
  return { supported: true };
}

function interpretSnapshot(
  platform: "win32" | "darwin",
  snapshot: ElectronLoginItemSettingsSnapshot,
): { readonly enabled: boolean; readonly systemState: DesktopLoginItemSystemState } {
  if (platform === "win32") {
    if (snapshot.openAtLogin) {
      if (snapshot.executableWillLaunchAtLogin === false) {
        return { enabled: true, systemState: "disabled_by_os" };
      }
      return { enabled: true, systemState: "enabled" };
    }
    return { enabled: false, systemState: "disabled" };
  }
  if (snapshot.status === "requires-approval") {
    return { enabled: true, systemState: "requires_approval" };
  }
  if (snapshot.openAtLogin || snapshot.status === "enabled") {
    return { enabled: true, systemState: "enabled" };
  }
  return { enabled: false, systemState: "disabled" };
}

function readOptionsForPlatform(
  platform: "win32" | "darwin",
  deps: Pick<LoginItemIpcDeps<unknown>, "execPath" | "existsSync">,
): { readonly ok: true; readonly options?: ElectronLoginItemReadOptions; readonly target?: WindowsLoginItemTarget } | { readonly ok: false } {
  if (platform === "darwin") return { ok: true };
  const target = resolveWindowsLoginItemTarget({ execPath: deps.execPath, existsSync: deps.existsSync });
  if (target === null) return { ok: false };
  return {
    ok: true,
    target,
    options: { path: target.path, args: [...target.args] },
  };
}

export function getDesktopLoginItemState<E>(event: E, deps: LoginItemIpcDeps<E>): DesktopLoginItemState {
  if (!deps.trustedInvoke(event)) return errorState("untrusted");
  const safety = isPackagedLoginItemTargetSafe({
    platform: deps.platform,
    isPackaged: deps.isPackaged,
    defaultApp: deps.defaultApp,
    execPath: deps.execPath,
  });
  if (!safety.supported) {
    return {
      supported: false,
      enabled: false,
      systemState: null,
      unsupportedReason: safety.reason,
      ok: true,
      errorCode: null,
    };
  }
  const platform = deps.platform as "win32" | "darwin";
  const resolved = readOptionsForPlatform(platform, deps);
  if (!resolved.ok) {
    return {
      supported: false,
      enabled: false,
      systemState: null,
      unsupportedReason: "unpackaged",
      ok: true,
      errorCode: null,
    };
  }
  try {
    const snapshot = deps.readLoginItem(resolved.options);
    const interpreted = interpretSnapshot(platform, snapshot);
    return {
      supported: true,
      enabled: interpreted.enabled,
      systemState: interpreted.systemState,
      unsupportedReason: null,
      ok: true,
      errorCode: null,
    };
  } catch (error) {
    deps.log(`login-item: failed to read OS login item settings: ${String(error)}`);
    return errorState("read_failed", { supported: true });
  }
}

export function setDesktopLoginItemEnabled<E>(
  event: E,
  rawEnabled: unknown,
  deps: LoginItemIpcDeps<E>,
): DesktopLoginItemState {
  if (!deps.trustedInvoke(event)) return errorState("untrusted");
  if (typeof rawEnabled !== "boolean") return errorState("invalid_input");
  const safety = isPackagedLoginItemTargetSafe({
    platform: deps.platform,
    isPackaged: deps.isPackaged,
    defaultApp: deps.defaultApp,
    execPath: deps.execPath,
  });
  if (!safety.supported) {
    return errorState(safety.reason, { supported: false, unsupportedReason: safety.reason });
  }
  const platform = deps.platform as "win32" | "darwin";
  const resolved = readOptionsForPlatform(platform, deps);
  if (!resolved.ok) {
    return errorState("unpackaged", { supported: false, unsupportedReason: "unpackaged" });
  }
  const writePayload: ElectronLoginItemSettingsInput =
    platform === "win32" && resolved.target
      ? { openAtLogin: rawEnabled, path: resolved.target.path, args: [...resolved.target.args] }
      : { openAtLogin: rawEnabled };
  try {
    deps.writeLoginItem(writePayload);
  } catch (error) {
    deps.log(`login-item: failed to update OS login item settings (openAtLogin=${String(rawEnabled)}): ${String(error)}`);
    try {
      const current = interpretSnapshot(platform, deps.readLoginItem(resolved.options));
      return errorState("write_failed", {
        supported: true,
        enabled: current.enabled,
        systemState: current.systemState,
      });
    } catch {
      return errorState("write_failed", { supported: true });
    }
  }
  try {
    const after = interpretSnapshot(platform, deps.readLoginItem(resolved.options));
    const applied = rawEnabled ? after.enabled : !after.enabled;
    if (!applied) {
      deps.log(
        `login-item: OS did not apply openAtLogin=${String(rawEnabled)} (observed state=${after.systemState})`,
      );
      return errorState("os_refused", {
        supported: true,
        enabled: after.enabled,
        systemState: after.systemState,
      });
    }
    return {
      supported: true,
      enabled: after.enabled,
      systemState: after.systemState,
      unsupportedReason: null,
      ok: true,
      errorCode: null,
    };
  } catch (error) {
    deps.log(`login-item: failed to verify OS login item settings after write: ${String(error)}`);
    return errorState("read_failed", { supported: true });
  }
}
