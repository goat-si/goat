// Typed view models for Settings > Computer use, wired directly to `@goat2/contracts-rs`
// `ComputerUsePermissions`, `ComputerUseHelperSource`, and `HostSettings`. Shared by Web
// (apps/web/src/host/computerUseViewModel.ts binds its catalog) and Mobile: every label goes through the
// caller's `ComputerUseTranslate`, so this file holds no catalog, locale lookup or DOM.
import type {
  ComputerUseHelperSource as ContractComputerUseHelperSource,
  ComputerUsePermissions,
  CursorNameLabel,
  HostSettings,
} from "@goat2/contracts-rs";
import type {
  ComputerUsePermissionsPayload,
  PlatformPreflightItem,
  PlatformPreflightStatus,
} from "./computerUsePermissions.ts";
import type { UpdateSettingsBody } from "./settings.ts";
import type { CommandResult } from "./wire.ts";

/** Every catalog key the Computer use view model reads; Web's `webT` must accept each one. */
export type ComputerUseTextKey =
  | "settings.computerUse.grant.allowed"
  | "settings.computerUse.grant.notAllowed"
  | "settings.computerUse.guidance.linuxDetail"
  | "settings.computerUse.guidance.linuxTitle"
  | "settings.computerUse.guidance.otherDetail"
  | "settings.computerUse.guidance.otherTitle"
  | "settings.computerUse.guidance.windowsDetail"
  | "settings.computerUse.guidance.windowsTitle"
  | "settings.computerUse.health.checkFailed"
  | "settings.computerUse.health.checking"
  | "settings.computerUse.health.disabled"
  | "settings.computerUse.health.driverNotInstalled"
  | "settings.computerUse.health.driverUnavailable"
  | "settings.computerUse.health.identityUnverified"
  | "settings.computerUse.health.notChecked"
  | "settings.computerUse.health.notReported"
  | "settings.computerUse.health.partlyReady"
  | "settings.computerUse.health.permissionNeeded"
  | "settings.computerUse.health.ready"
  | "settings.computerUse.health.unknown"
  | "settings.computerUse.health.unreachable"
  | "settings.computerUse.linux.atspiDetail"
  | "settings.computerUse.linux.atspiTitle"
  | "settings.computerUse.linux.captureDetail"
  | "settings.computerUse.linux.captureTitle"
  | "settings.computerUse.linux.inputDetail"
  | "settings.computerUse.linux.inputTitle"
  | "settings.computerUse.linux.inputUinputDetail"
  | "settings.computerUse.linux.sessionDetail"
  | "settings.computerUse.linux.sessionTitle"
  | "settings.computerUse.linux.tipAtspi"
  | "settings.computerUse.linux.tipGnomeWinrects"
  | "settings.computerUse.linux.tipWaylandPortal"
  | "settings.computerUse.linux.tipX11Compositor"
  | "settings.computerUse.source.bundled"
  | "settings.computerUse.source.checking"
  | "settings.computerUse.source.driverInstalled"
  | "settings.computerUse.source.hostApp"
  | "settings.computerUse.source.installed"
  | "settings.computerUse.source.notDetected"
  | "settings.computerUse.source.shared"
  | "settings.computerUse.source.sharedNightly"
  | "settings.computerUse.status.hostOffline"
  | "settings.computerUse.summary.checkFailed"
  | "settings.computerUse.summary.disabled"
  | "settings.computerUse.summary.driverNotInstalled"
  | "settings.computerUse.summary.driverUnavailable"
  | "settings.computerUse.summary.driverUnavailableLinux"
  | "settings.computerUse.summary.driverUnavailableWindows"
  | "settings.computerUse.summary.hostOffline"
  | "settings.computerUse.summary.identityUnverified"
  | "settings.computerUse.summary.permissionMissing"
  | "settings.computerUse.summary.permissionMissingLinux"
  | "settings.computerUse.summary.permissionMissingWindows"
  | "settings.computerUse.summary.ready"
  | "settings.computerUse.summary.readyLinuxPartial"
  | "settings.computerUse.summary.readyShared"
  | "settings.computerUse.summary.restart"
  | "settings.computerUse.summary.restartGeneric"
  | "settings.computerUse.summary.unreachable"
  | "settings.computerUse.summary.unreachableGeneric"
  | "settings.computerUse.summary.waiting"
  | "settings.computerUse.tips.cannotTell"
  | "settings.computerUse.tips.listedTwice"
  | "settings.computerUse.tips.notAllowed"
  | "settings.computerUse.tips.notAllowedHelperApp"
  | "settings.computerUse.tips.notAllowedShared"
  | "settings.computerUse.tips.notAllowedSharedNightly"
  | "settings.computerUse.tips.onlyThisSwitch"
  | "settings.computerUse.tips.tccutilReset"
  | "settings.computerUse.waitingHint.app"
  | "settings.computerUse.waitingHint.helperApp"
  | "settings.computerUse.windows.captureDetail"
  | "settings.computerUse.windows.captureTitle"
  | "settings.computerUse.windows.inputDetail"
  | "settings.computerUse.windows.inputTitle"
  | "settings.computerUse.windows.sessionDetail"
  | "settings.computerUse.windows.sessionTitle"
  | "settings.computerUse.windows.tipSession0"
  | "settings.computerUse.windows.tipSmartAppControl"
  | "settings.computerUse.windows.tipUac"
  | "settings.computerUse.windows.tipUipi"
  | "settings.computerUse.windows.uiaDetail"
  | "settings.computerUse.windows.uiaTitle"
  | "settings.permissions.grant.unknown";

export type ComputerUseTextVars = Readonly<Record<string, string | number>>;

/** Looks up one label in the caller's language catalog. */
export type ComputerUseTranslate = (key: ComputerUseTextKey, vars?: ComputerUseTextVars) => string;

/** The `.app` bundle the macOS floating permission guide points at (Web: `DesktopPermissionGuideTarget`). */
export interface ComputerUsePermissionGuideTarget {
  readonly bundlePath?: string;
  readonly name?: string;
}

export type ComputerUsePlatformKind = "macos" | "linux" | "windows" | "unknown";

export type ComputerUseHelperSourceKind =
  | "shared_goat1_nightly"
  | "shared_goat1"
  | "installed"
  | "bundled"
  | "app"
  | "unknown";

export type ComputerUseHealthTone = "ready" | "warn" | "danger" | "muted";

export type ComputerUseReadinessKind =
  | "ready"
  | "permission_missing"
  | "helper_unreachable"
  | "identity_unverified"
  | "driver_unavailable"
  | "disabled"
  | "unavailable"
  | "unknown";

export type CursorNameLabelMode = CursorNameLabel;

export interface ComputerUseCursorSettings {
  readonly showAgentCursor: boolean;
  readonly cursorNameLabel: CursorNameLabelMode;
  readonly cursorWindowBorder: boolean;
}

export type HostSettingsWithCursor = HostSettings;

export interface CursorSettingsPatch {
  readonly showAgentCursor?: boolean;
  readonly cursorNameLabel?: CursorNameLabelMode;
  readonly cursorWindowBorder?: boolean;
}

export const DEFAULT_COMPUTER_USE_CURSOR_SETTINGS: ComputerUseCursorSettings = {
  showAgentCursor: true,
  cursorNameLabel: "minimal",
  cursorWindowBorder: true,
};

export function resolveComputerUseCursorSettings(
  settings: HostSettingsWithCursor | null | undefined,
): ComputerUseCursorSettings {
  const showAgentCursor =
    typeof settings?.showAgentCursor === "boolean"
      ? settings.showAgentCursor
      : DEFAULT_COMPUTER_USE_CURSOR_SETTINGS.showAgentCursor;
  const cursorNameLabel: CursorNameLabelMode =
    settings?.cursorNameLabel === "always" || settings?.cursorNameLabel === "minimal"
      ? settings.cursorNameLabel
      : DEFAULT_COMPUTER_USE_CURSOR_SETTINGS.cursorNameLabel;
  const cursorWindowBorder =
    typeof settings?.cursorWindowBorder === "boolean"
      ? settings.cursorWindowBorder
      : DEFAULT_COMPUTER_USE_CURSOR_SETTINGS.cursorWindowBorder;
  return {
    showAgentCursor,
    cursorNameLabel,
    cursorWindowBorder,
  };
}

type UpdateSettingsPatch = UpdateSettingsBody;

/**
 * Sends cursor settings patches directly over the typed `update_settings` command.
 */
export function sendCursorSettingsPatch(
  updateSettings: (patch: UpdateSettingsPatch) => Promise<CommandResult>,
  patch: CursorSettingsPatch,
): Promise<CommandResult> {
  return updateSettings({
    ...(patch.showAgentCursor !== undefined ? { showAgentCursor: patch.showAgentCursor } : {}),
    ...(patch.cursorNameLabel !== undefined ? { cursorNameLabel: patch.cursorNameLabel } : {}),
    ...(patch.cursorWindowBorder !== undefined ? { cursorWindowBorder: patch.cursorWindowBorder } : {}),
  });
}

export interface ComputerUseHelperStatusView {
  readonly source: ComputerUseHelperSourceKind;
  readonly sourceBadge: string;
  readonly isSharedGoat1: boolean;
  readonly isSharedHelper: boolean;
  readonly readinessKind: ComputerUseReadinessKind;
  readonly helperUnreachable: boolean;
  readonly permissionMissing: boolean;
  readonly name: string | null;
  readonly bundleId: string | null;
  readonly helperPath: string | null;
  readonly showInFinderPath: string | null;
  readonly enabled: boolean | null;
  readonly needsRestart: boolean;
  readonly diagnosticReason: string | null;
  readonly displayServer: string | null;
  readonly inputMode: "background" | "foreground_only" | "mixed" | null;
  readonly driverVersion: string | null;
  /** The host has no driver yet and can install the pinned one itself (`driverState: "not_installed"`). */
  readonly driverInstallable: boolean;
  /** Not macOS, and the host reports an installed driver (`driverState: "installed"`; a driver version counts only from a host that sends no `driverState`). */
  readonly driverInstalled: boolean;
  /** Linux, the driver ready, and a `linuxSession` check that needs action, is unavailable or is limited (#5679). */
  readonly linuxGaps: boolean;
  readonly preflightItems: ReadonlyArray<PlatformPreflightItem>;
  readonly healthLabel: string;
  readonly healthTone: ComputerUseHealthTone;
  readonly statusSummary: string;
  readonly checkedAt: number | null;
  readonly isHelperApp: boolean;
}

const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u;
const WINDOWS_DRIVE_PATH_PATTERN = /^[A-Za-z]:[\\/]/;
const WINDOWS_FORBIDDEN_PATH_CHARS = /[<>"|?*]/;
const HELPER_UNREACHABLE_HINT =
  /helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|helper[_\s-]+unreachable|helper\s+timed\s*out|no\s+response\s+from\s+(?:the\s+)?helper/i;

function readTrimmedString(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed.length === 0 || CONTROL_CHAR_PATTERN.test(trimmed)) return null;
  return trimmed;
}

/**
 * Returns true when the host reports that the computer-use helper did not answer the readiness check.
 * Kept strictly distinct from `permission_missing` so users are never told to re-grant existing permissions.
 */
export function isHelperUnreachable(permissions: ComputerUsePermissions | null): boolean {
  if (permissions === null) return false;
  if (permissions.state === "helper_unreachable") return true;
  if (permissions.state === "ready" || permissions.state === "permission_missing") {
    return false;
  }
  const diagnostic = readTrimmedString(permissions.diagnosticReason) ?? "";
  const nextStep = readTrimmedString(permissions.nextStep) ?? "";
  return HELPER_UNREACHABLE_HINT.test(diagnostic) || HELPER_UNREACHABLE_HINT.test(nextStep);
}

function isSafePosixRevealPath(value: string): boolean {
  if (!value.startsWith("/") || value.startsWith("//") || value.startsWith("-")) return false;
  if (value.split("/").includes("..")) return false;
  return true;
}

function isSafeWindowsRevealPath(value: string): boolean {
  if (!WINDOWS_DRIVE_PATH_PATTERN.test(value)) return false;
  // Reject UNC-like prefixes, alternate data streams (extra colons after drive letter), and shell/reserved chars.
  const rest = value.slice(2);
  if (rest.includes(":") || WINDOWS_FORBIDDEN_PATH_CHARS.test(rest)) return false;
  if (rest.split(/[\\/]/).includes("..")) return false;
  return true;
}

/**
 * Validates a local file path before offering "Show in Finder / Explorer / Files".
 * Accepts safe absolute POSIX paths (`/...`) and Windows drive paths (`C:\...` / `C:/...`),
 * rejecting UNC paths (`//...`, `\\...`), relative paths, flag prefixes, traversal (`..`),
 * control characters, and Windows reserved/shell metacharacters.
 */
export function isSafeRevealPath(
  value: string | null | undefined,
  platform?: ComputerUsePlatformKind,
): value is string {
  if (typeof value !== "string") return false;
  if (value.length === 0 || CONTROL_CHAR_PATTERN.test(value)) return false;
  if (platform === "windows") return isSafeWindowsRevealPath(value);
  if (platform === "macos" || platform === "linux") return isSafePosixRevealPath(value);
  return isSafePosixRevealPath(value) || isSafeWindowsRevealPath(value);
}

/**
 * Resolves the explicit `.app` bundle target for the macOS floating permission guide from host permissions.
 * Prefers `helperPath` over `showInFinderPath`; returns `undefined` when no safe `.app` bundle path is reported
 * so desktop falls back to its own smart helper default.
 */
export function resolvePermissionGuideTarget(
  permissions: ComputerUsePermissions | null,
): ComputerUsePermissionGuideTarget | undefined {
  const helperPath = readTrimmedString(permissions?.helperPath);
  if (isSafeRevealPath(helperPath, "macos") && helperPath.endsWith(".app")) {
    const name = readTrimmedString(permissions?.grantee?.name);
    return name ? { bundlePath: helperPath, name } : { bundlePath: helperPath };
  }
  const showInFinderPath = readTrimmedString(permissions?.showInFinderPath);
  if (isSafeRevealPath(showInFinderPath, "macos") && showInFinderPath.endsWith(".app")) {
    const name = readTrimmedString(permissions?.grantee?.name);
    return name ? { bundlePath: showInFinderPath, name } : { bundlePath: showInFinderPath };
  }
  return undefined;
}

export function resolveComputerUsePlatform(
  desktopPlatform: string | undefined,
  hostPlatform: ComputerUsePermissions["platform"] | undefined,
): ComputerUsePlatformKind {
  if (hostPlatform === "macos") return "macos";
  if (hostPlatform === "linux") return "linux";
  if (hostPlatform === "windows") return "windows";
  if (desktopPlatform === "darwin") return "macos";
  if (desktopPlatform === "linux") return "linux";
  if (desktopPlatform === "win32") return "windows";
  return "unknown";
}

function classifySourceFromContract(
  rawSource: ContractComputerUseHelperSource | undefined,
): { source: ComputerUseHelperSourceKind; badge: ComputerUseTextKey; isHelperApp: boolean; isSharedHelper: boolean } | null {
  switch (rawSource) {
    case "shared_goat1_nightly":
      return {
        source: "shared_goat1_nightly",
        badge: "settings.computerUse.source.sharedNightly",
        isHelperApp: true,
        isSharedHelper: true,
      };
    case "shared_goat1":
      return {
        source: "shared_goat1",
        badge: "settings.computerUse.source.shared",
        isHelperApp: true,
        isSharedHelper: true,
      };
    case "installed":
      return {
        source: "installed",
        badge: "settings.computerUse.source.installed",
        isHelperApp: true,
        isSharedHelper: false,
      };
    case "bundled":
      return {
        source: "bundled",
        badge: "settings.computerUse.source.bundled",
        isHelperApp: true,
        isSharedHelper: false,
      };
    default:
      return null;
  }
}

function classifySourceFromGrantee(
  name: string | null,
  bundleId: string | null,
): { source: ComputerUseHelperSourceKind; badge: ComputerUseTextKey; isHelperApp: boolean; isSharedHelper: boolean } {
  const lowerId = bundleId?.toLowerCase() ?? "";
  const lowerName = name?.toLowerCase() ?? "";
  const isHelperApp =
    lowerId.includes("computer-use") ||
    lowerId.includes("helper") ||
    lowerName.includes("computer use") ||
    lowerName.includes("helper");

  if (!bundleId && !name) {
    return { source: "unknown", badge: "settings.computerUse.source.notDetected", isHelperApp: false, isSharedHelper: false };
  }
  if (lowerId === "si.goat.desktop.nightly.computer-use") {
    return {
      source: "shared_goat1_nightly",
      badge: "settings.computerUse.source.sharedNightly",
      isHelperApp: true,
      isSharedHelper: true,
    };
  }
  if (lowerId === "si.goat.desktop.computer-use") {
    return {
      source: "shared_goat1",
      badge: "settings.computerUse.source.shared",
      isHelperApp: true,
      isSharedHelper: true,
    };
  }
  if (isHelperApp && lowerId.includes(".dev.")) {
    return { source: "bundled", badge: "settings.computerUse.source.bundled", isHelperApp: true, isSharedHelper: false };
  }
  if (isHelperApp) {
    return { source: "installed", badge: "settings.computerUse.source.installed", isHelperApp: true, isSharedHelper: false };
  }
  return { source: "app", badge: "settings.computerUse.source.hostApp", isHelperApp: false, isSharedHelper: false };
}

function deriveReadinessKind(
  permissions: ComputerUsePermissions | null,
  capability: boolean | null | undefined,
  effectiveEnabled: boolean | null,
): ComputerUseReadinessKind {
  if (effectiveEnabled === false) return "disabled";
  if (capability === false) return "unavailable";
  if (permissions === null) return "unknown";
  if (isHelperUnreachable(permissions)) return "helper_unreachable";
  switch (permissions.state) {
    case "ready":
      return "ready";
    case "permission_missing":
      return "permission_missing";
    case "identity_unverified":
      return "identity_unverified";
    case "driver_unavailable":
      return "driver_unavailable";
    default:
      return "unknown";
  }
}

function deriveHealth(
  readinessKind: ComputerUseReadinessKind,
  permissions: ComputerUsePermissions | null,
  capability: boolean | null | undefined,
  permissionsError: string | null,
  t: ComputerUseTranslate,
  linuxGaps = false,
): { label: string; tone: ComputerUseHealthTone } {
  if (readinessKind === "driver_unavailable" && permissions?.driverState === "not_installed") {
    return { label: t("settings.computerUse.health.driverNotInstalled"), tone: "warn" };
  }
  if (permissions === null && permissionsError) {
    return { label: t("settings.computerUse.health.checkFailed"), tone: "danger" };
  }
  if (permissions === null && capability === null) {
    return { label: t("settings.computerUse.status.hostOffline"), tone: "muted" };
  }
  switch (readinessKind) {
    case "disabled":
      return { label: t("settings.computerUse.health.disabled"), tone: "muted" };
    case "unavailable":
      return { label: t("settings.computerUse.health.notReported"), tone: "muted" };
    case "ready":
      return linuxGaps
        ? { label: t("settings.computerUse.health.partlyReady"), tone: "warn" }
        : { label: t("settings.computerUse.health.ready"), tone: "ready" };
    case "helper_unreachable":
      return { label: t("settings.computerUse.health.unreachable"), tone: "warn" };
    case "permission_missing":
      return { label: t("settings.computerUse.health.permissionNeeded"), tone: "warn" };
    case "identity_unverified":
      return { label: t("settings.computerUse.health.identityUnverified"), tone: "warn" };
    case "driver_unavailable":
      return { label: t("settings.computerUse.health.driverUnavailable"), tone: "danger" };
    default:
      return permissions === null
        ? {
            label:
              capability === true
                ? t("settings.computerUse.health.checking")
                : t("settings.computerUse.health.notChecked"),
            tone: "muted",
          }
        : { label: t("settings.computerUse.health.unknown"), tone: "muted" };
  }
}

/**
 * Resolves the status badge for an individual permission row (Accessibility / Screen Recording)
 * so check failures and offline hosts are surfaced distinctly instead of misleading "Not granted" / "Not checked yet".
 */
export function deriveComputerUseGrantStatus(
  value: ComputerUsePermissions["accessibility"] | undefined,
  context?: {
    readonly permissionsError?: string | null;
    readonly capability?: boolean | null;
  },
): {
  readonly labelKey: ComputerUseTextKey;
  readonly tone: ComputerUseHealthTone;
} {
  if (value === "granted") return { labelKey: "settings.computerUse.grant.allowed", tone: "ready" };
  if (value === "missing") return { labelKey: "settings.computerUse.grant.notAllowed", tone: "warn" };
  if (value === undefined && readTrimmedString(context?.permissionsError) !== null) {
    return { labelKey: "settings.computerUse.health.checkFailed", tone: "danger" };
  }
  if (value === undefined && context?.capability === null) {
    return { labelKey: "settings.computerUse.status.hostOffline", tone: "muted" };
  }
  return { labelKey: "settings.permissions.grant.unknown", tone: "muted" };
}

function deriveStatusSummary(input: {
  readonly readinessKind: ComputerUseReadinessKind;
  readonly isSharedHelper: boolean;
  readonly needsRestart: boolean;
  readonly platform: ComputerUsePlatformKind;
  readonly capability: boolean | null | undefined;
  readonly permissionsError: string | null;
  readonly hasPermissions: boolean;
  readonly driverInstallable: boolean;
  readonly linuxGaps: boolean;
  readonly t: ComputerUseTranslate;
}): string {
  const { t, platform } = input;
  if (!input.hasPermissions && input.permissionsError) {
    return t("settings.computerUse.summary.checkFailed");
  }
  if (!input.hasPermissions && input.capability === null) {
    return t("settings.computerUse.summary.hostOffline");
  }
  if (input.readinessKind === "disabled") {
    return t("settings.computerUse.summary.disabled");
  }
  if (input.readinessKind === "helper_unreachable") {
    return platform === "windows" || platform === "linux"
      ? t("settings.computerUse.summary.unreachableGeneric")
      : t("settings.computerUse.summary.unreachable");
  }
  if (input.needsRestart) {
    return platform === "windows" || platform === "linux"
      ? t("settings.computerUse.summary.restartGeneric")
      : t("settings.computerUse.summary.restart");
  }
  if (input.readinessKind === "ready") {
    if (input.linuxGaps) return t("settings.computerUse.summary.readyLinuxPartial");
    return input.isSharedHelper
      ? t("settings.computerUse.summary.readyShared")
      : t("settings.computerUse.summary.ready");
  }
  if (input.readinessKind === "permission_missing") {
    if (platform === "windows") {
      return t("settings.computerUse.summary.permissionMissingWindows");
    }
    if (platform === "linux") {
      return t("settings.computerUse.summary.permissionMissingLinux");
    }
    return t("settings.computerUse.summary.permissionMissing");
  }
  if (input.readinessKind === "identity_unverified") {
    return t("settings.computerUse.summary.identityUnverified");
  }
  if (input.readinessKind === "driver_unavailable") {
    if (input.driverInstallable) {
      return t("settings.computerUse.summary.driverNotInstalled");
    }
    if (platform === "windows") {
      return t("settings.computerUse.summary.driverUnavailableWindows");
    }
    if (platform === "linux") {
      return t("settings.computerUse.summary.driverUnavailableLinux");
    }
    return t("settings.computerUse.summary.driverUnavailable");
  }
  return t("settings.computerUse.summary.waiting");
}

/**
 * Builds the Helper App Status Card view model strictly from `@goat2/contracts-rs` `ComputerUsePermissions`.
 */
export function deriveComputerUseHelperStatus(
  permissions: ComputerUsePermissions | null,
  t: ComputerUseTranslate,
  options?: {
    readonly capability?: boolean | null;
    /** Authoritative master toggle override (from HostSettings.computerUseEnabled) when available. */
    readonly enabled?: boolean | null;
    /** Active target platform when known, used to avoid macOS copy leaks on Windows/Linux. */
    readonly platform?: ComputerUsePlatformKind;
    /** Latest permissions poll error, if any. */
    readonly permissionsError?: string | null;
  },
): ComputerUseHelperStatusView {
  const extended = permissions as ComputerUsePermissionsPayload | null;
  const resolvedPlatform: ComputerUsePlatformKind =
    options?.platform ??
    (permissions?.platform === "windows"
      ? "windows"
      : permissions?.platform === "linux"
        ? "linux"
        : permissions?.platform === "macos"
          ? "macos"
          : "unknown");
  const permissionsError = readTrimmedString(options?.permissionsError);
  const name = readTrimmedString(permissions?.grantee?.name);
  const bundleId = readTrimmedString(permissions?.grantee?.bundleId);

  const rawHelperPath = readTrimmedString(permissions?.helperPath);
  const helperPath = isSafeRevealPath(rawHelperPath) ? rawHelperPath : null;

  const rawShowInFinderPath = readTrimmedString(permissions?.showInFinderPath);
  const showInFinderPath = isSafeRevealPath(rawShowInFinderPath)
    ? rawShowInFinderPath
    : helperPath;

  const permissionsEnabled = typeof permissions?.enabled === "boolean" ? permissions.enabled : null;
  const effectiveEnabled =
    typeof options?.enabled === "boolean" ? options.enabled : permissionsEnabled;
  const needsRestart = permissions?.needsRestart === true;
  const diagnosticReason = readTrimmedString(permissions?.diagnosticReason);
  const displayServer = readTrimmedString(extended?.displayServer) ?? readTrimmedString(permissions?.linuxSession?.displayServer);
  const rawInputMode = extended?.inputMode;
  const inputMode: "background" | "foreground_only" | "mixed" | null =
    rawInputMode === "background" || rawInputMode === "foreground_only" || rawInputMode === "mixed"
      ? rawInputMode
      : null;
  const driverVersion = readTrimmedString(extended?.driverVersion ?? undefined);
  const preflightItems = Array.isArray(extended?.preflightItems) ? extended.preflightItems : [];
  const driverInstallable = permissions?.driverState === "not_installed";
  const driverInstalled =
    resolvedPlatform !== "macos" &&
    (permissions?.driverState === "installed" || (permissions?.driverState === undefined && driverVersion !== null));

  const fromContract = classifySourceFromContract(permissions?.helperSource);
  const fromGrantee = classifySourceFromGrantee(name, bundleId);
  // Linux and Windows run a driver, not a macOS helper app with a bundle identity (#5679).
  const driverSource = !fromContract && fromGrantee.source === "unknown" && driverInstalled;
  const source = fromContract ? fromContract.source : driverSource ? "installed" : fromGrantee.source;
  const sourceBadge = fromContract
    ? t(fromContract.badge)
    : driverSource
      ? t("settings.computerUse.source.driverInstalled")
      : permissions === null && options?.capability === true && !permissionsError
        ? t("settings.computerUse.source.checking")
        : t(fromGrantee.badge);
  const isSharedHelper = fromContract ? fromContract.isSharedHelper : fromGrantee.isSharedHelper;
  const isHelperApp = fromContract ? fromContract.isHelperApp : helperPath !== null || fromGrantee.isHelperApp;

  const readinessKind = deriveReadinessKind(permissions, options?.capability, effectiveEnabled);
  const helperUnreachable = readinessKind === "helper_unreachable";
  const permissionMissing = readinessKind === "permission_missing";
  const linuxGaps = resolvedPlatform === "linux" && readinessKind === "ready" && hasLinuxGaps(permissions?.linuxSession);
  const health = deriveHealth(readinessKind, permissions, options?.capability, permissionsError, t, linuxGaps);
  const statusSummary = deriveStatusSummary({
    readinessKind,
    isSharedHelper,
    needsRestart,
    platform: resolvedPlatform,
    capability: options?.capability,
    permissionsError,
    hasPermissions: permissions !== null,
    driverInstallable,
    linuxGaps,
    t,
  });

  return {
    source,
    sourceBadge,
    isSharedGoat1: isSharedHelper,
    isSharedHelper,
    readinessKind,
    helperUnreachable,
    permissionMissing,
    name,
    bundleId,
    helperPath,
    showInFinderPath,
    enabled: permissionsEnabled,
    needsRestart,
    diagnosticReason,
    displayServer,
    inputMode,
    driverVersion,
    driverInstallable,
    driverInstalled,
    linuxGaps,
    preflightItems,
    healthLabel: health.label,
    healthTone: health.tone,
    statusSummary,
    checkedAt: permissions?.checkedAt ?? null,
    isHelperApp,
  };
}

/**
 * Recovery steps shown inside the "Still not allowed?" disclosure.
 * Never executes tccutil automatically; shows the exact bundle ID commands for manual copy.
 */
export function cuaTroubleshootingTips(input: {
  readonly name: string;
  readonly bundleId: string | null;
  readonly isHelperApp: boolean;
  readonly source: ComputerUseHelperSourceKind;
  /** Labels in the caller's language. */
  readonly t: ComputerUseTranslate;
}): readonly string[] {
  const { name, bundleId, isHelperApp, source, t } = input;
  const firstTip =
    source === "shared_goat1_nightly"
      ? t("settings.computerUse.tips.notAllowedSharedNightly", { name })
      : source === "shared_goat1"
        ? t("settings.computerUse.tips.notAllowedShared", { name })
        : isHelperApp
          ? t("settings.computerUse.tips.notAllowedHelperApp", { name })
          : t("settings.computerUse.tips.notAllowed", { name });

  const tips: string[] = [firstTip];
  if (isHelperApp) {
    tips.push(t("settings.computerUse.tips.onlyThisSwitch", { name }));
  }
  tips.push(
    t("settings.computerUse.tips.cannotTell", { name }),
    t("settings.computerUse.tips.listedTwice", { name }),
  );
  if (bundleId) {
    tips.push(t("settings.computerUse.tips.tccutilReset", { bundleId }));
  }
  return tips;
}

/** Waiting hint shown after clicking Open guide while macOS permission grant is pending. */
export function cuaWaitingHint(input: {
  readonly name: string;
  readonly isHelperApp: boolean;
  /** Labels in the caller's language. */
  readonly t: ComputerUseTranslate;
}): string {
  const { t } = input;
  return input.isHelperApp
    ? t("settings.computerUse.waitingHint.helperApp", { name: input.name })
    : t("settings.computerUse.waitingHint.app", { name: input.name });
}

export interface PlatformReadinessChecklist {
  readonly items: ReadonlyArray<PlatformPreflightItem>;
  readonly tips: ReadonlyArray<string>;
}

function grantToPreflightStatus(
  grant: ComputerUsePermissions["accessibility"] | undefined,
  state: ComputerUsePermissions["state"] | undefined,
): PlatformPreflightStatus {
  if (grant === "granted") return "ready";
  if (grant === "missing") return "action_needed";
  if (state === "ready") return "ready";
  if (state === "driver_unavailable") return "unavailable";
  return "waiting";
}

/**
 * Derives structured Windows or Linux readiness items and troubleshooting tips from host permissions.
 * Prefers host-supplied `preflightItems` when available and falls back to accurate OS-specific checks
 * covering Windows (Session 0, UI Automation, UAC, UIPI, Smart App Control) and Linux
 * (X11/XWayland/Wayland, AT-SPI, desktop portal, compositor, foreground input).
 */
export function derivePlatformReadinessChecklist(
  platform: "windows" | "linux",
  permissions: ComputerUsePermissions | null,
  t: ComputerUseTranslate,
): PlatformReadinessChecklist {
  const extended = permissions as ComputerUsePermissionsPayload | null;
  const hostItems = Array.isArray(extended?.preflightItems) && extended.preflightItems.length > 0
    ? extended.preflightItems
    : null;

  if (platform === "windows") {
    const diagText = `${permissions?.diagnosticReason ?? ""} ${permissions?.nextStep ?? ""}`;
    const isSession0 = /session\s*0/i.test(diagText);
    const isUac = /\buac\b|secure[\s_-]?desktop|winlogon/i.test(diagText);
    const items: ReadonlyArray<PlatformPreflightItem> = hostItems ?? [
      {
        id: "session",
        status: isSession0
          ? "unavailable"
          : isUac
            ? "waiting"
            : permissions?.state === "ready"
              ? "ready"
              : permissions?.state === "driver_unavailable"
                ? "unavailable"
                : "waiting",
        title: t("settings.computerUse.windows.sessionTitle"),
        detail: t("settings.computerUse.windows.sessionDetail"),
      },
      {
        id: "uia_helper",
        status: permissions?.state === "driver_unavailable"
          ? "unavailable"
          : grantToPreflightStatus(permissions?.accessibility, permissions?.state),
        title: t("settings.computerUse.windows.uiaTitle"),
        detail: t("settings.computerUse.windows.uiaDetail"),
      },
      {
        id: "capture",
        status: grantToPreflightStatus(permissions?.screenRecording, permissions?.state),
        title: t("settings.computerUse.windows.captureTitle"),
        detail: t("settings.computerUse.windows.captureDetail"),
      },
      {
        id: "input",
        status: extended?.inputMode === "background" ? "ready" : "limited",
        title: t("settings.computerUse.windows.inputTitle"),
        detail: t("settings.computerUse.windows.inputDetail"),
      },
    ];
    return {
      items,
      tips: [
        t("settings.computerUse.windows.tipUac"),
        t("settings.computerUse.windows.tipUipi"),
        t("settings.computerUse.windows.tipSession0"),
        t("settings.computerUse.windows.tipSmartAppControl"),
      ],
    };
  }

  const session = permissions?.linuxSession;
  if (!hostItems && session) {
    return { items: linuxSessionItems(session, t), tips: linuxTips(t) };
  }
  const diagText = `${permissions?.diagnosticReason ?? ""} ${permissions?.nextStep ?? ""}`;
  const isHeadless = extended?.displayServer === "headless" || /headless|no\s+display|xdg_runtime_dir/i.test(diagText);
  const atspiStatus = grantToPreflightStatus(permissions?.accessibility, permissions?.state);
  const captureStatus = grantToPreflightStatus(permissions?.screenRecording, permissions?.state);
  const items: ReadonlyArray<PlatformPreflightItem> = hostItems ?? [
    {
      id: "display_server",
      status: isHeadless
        ? "action_needed"
        : permissions?.state === "ready"
          ? "ready"
          : permissions?.state === "driver_unavailable"
            ? "unavailable"
            : "waiting",
      title: t("settings.computerUse.linux.sessionTitle"),
      detail: t("settings.computerUse.linux.sessionDetail"),
    },
    {
      id: "atspi",
      status: atspiStatus,
      title: t("settings.computerUse.linux.atspiTitle"),
      detail: t("settings.computerUse.linux.atspiDetail"),
      copyCommand: "gsettings set org.gnome.desktop.interface toolkit-accessibility true",
    },
    {
      id: "capture",
      status: captureStatus,
      title: t("settings.computerUse.linux.captureTitle"),
      detail: t("settings.computerUse.linux.captureDetail"),
      ...(extended?.displayServer === "x11"
        ? { copyCommand: "setsid xcompmgr >/dev/null 2>&1 &" }
        : {}),
    },
    {
      id: "input",
      status: extended?.inputMode === "background" ? "ready" : "limited",
      title: t("settings.computerUse.linux.inputTitle"),
      detail: t("settings.computerUse.linux.inputDetail"),
    },
  ];
  return { items, tips: linuxTips(t) };
}

function linuxTips(t: ComputerUseTranslate): ReadonlyArray<string> {
  return [
    t("settings.computerUse.linux.tipAtspi"),
    t("settings.computerUse.linux.tipWaylandPortal"),
    t("settings.computerUse.linux.tipGnomeWinrects"),
    t("settings.computerUse.linux.tipX11Compositor"),
  ];
}

/** Turns on toolkit accessibility so apps expose their controls over AT-SPI (GNOME). */
export const LINUX_ATSPI_COMMAND = "gsettings set org.gnome.desktop.interface toolkit-accessibility true";
/** Starts a compositor on a bare X11 display so window capture works. */
export const LINUX_X11_COMPOSITOR_COMMAND = "setsid xcompmgr >/dev/null 2>&1 &";
/**
 * Optional: lets this user write /dev/uinput (background input on X11) through a dedicated `uinput` group, which
 * grants creating input devices only (never reading keyboards). Takes effect after logging out and back in.
 */
export const LINUX_UINPUT_SETUP_COMMAND =
  `sudo groupadd -f uinput && echo 'KERNEL=="uinput", GROUP="uinput", MODE="0660", OPTIONS+="static_node=uinput"' | sudo tee /etc/udev/rules.d/60-goat-uinput.rules && sudo usermod -aG uinput "$USER" && sudo udevadm control --reload-rules && sudo udevadm trigger --name-match=uinput`;

const PROBE_STATUSES: ReadonlySet<string> = new Set(["ready", "action_needed", "waiting", "limited", "unavailable"]);

function probeStatus(value: string | undefined): PlatformPreflightStatus {
  return value !== undefined && PROBE_STATUSES.has(value) ? (value as PlatformPreflightStatus) : "waiting";
}

/** A Linux check that leaves the driver working with less; `waiting` (the desktop asks on first use) is none. */
const LINUX_GAP_STATUSES: ReadonlySet<string> = new Set(["action_needed", "unavailable", "limited"]);

function hasLinuxGaps(session: ComputerUsePermissions["linuxSession"]): boolean {
  return session !== undefined && [session.session, session.atspi, session.capture, session.input].some((s) => LINUX_GAP_STATUSES.has(s));
}

/** The Linux checklist from the host's own session checks (`linuxSession`), which need no driver. */
function linuxSessionItems(
  session: NonNullable<ComputerUsePermissions["linuxSession"]>,
  t: ComputerUseTranslate,
): ReadonlyArray<PlatformPreflightItem> {
  const atspi = probeStatus(session.atspi);
  const capture = probeStatus(session.capture);
  const input = probeStatus(session.input);
  const uinputBlocked = input === "limited" && session.uinputWritable === false;
  return [
    {
      id: "display_server",
      status: probeStatus(session.session),
      title: t("settings.computerUse.linux.sessionTitle"),
      detail: t("settings.computerUse.linux.sessionDetail"),
    },
    {
      id: "atspi",
      status: atspi,
      title: t("settings.computerUse.linux.atspiTitle"),
      detail: t("settings.computerUse.linux.atspiDetail"),
      ...(atspi === "action_needed" ? { copyCommand: LINUX_ATSPI_COMMAND } : {}),
    },
    {
      id: "capture",
      status: capture,
      title: t("settings.computerUse.linux.captureTitle"),
      detail: t("settings.computerUse.linux.captureDetail"),
      ...(capture === "limited" && session.displayServer === "x11" ? { copyCommand: LINUX_X11_COMPOSITOR_COMMAND } : {}),
    },
    {
      id: "input",
      status: input,
      title: t("settings.computerUse.linux.inputTitle"),
      detail: uinputBlocked ? t("settings.computerUse.linux.inputUinputDetail") : t("settings.computerUse.linux.inputDetail"),
      ...(uinputBlocked ? { copyCommand: LINUX_UINPUT_SETUP_COMMAND } : {}),
    },
  ];
}

/** Non-macOS platform guidance for Linux, Windows, and browser sessions. */
export function nonMacPlatformGuidance(
  platform: Exclude<ComputerUsePlatformKind, "macos">,
  t: ComputerUseTranslate,
): {
  readonly title: string;
  readonly detail: string;
} {
  switch (platform) {
    case "linux":
      return {
        title: t("settings.computerUse.guidance.linuxTitle"),
        detail: t("settings.computerUse.guidance.linuxDetail"),
      };
    case "windows":
      return {
        title: t("settings.computerUse.guidance.windowsTitle"),
        detail: t("settings.computerUse.guidance.windowsDetail"),
      };
    default:
      return {
        title: t("settings.computerUse.guidance.otherTitle"),
        detail: t("settings.computerUse.guidance.otherDetail"),
      };
  }
}

/** Clock time of the last helper check, formatted for `locale` (a BCP 47 tag such as "en" or "ko"). */
export function formatCheckedAt(checkedAt: number | null, locale: string): string | null {
  if (checkedAt === null || !Number.isFinite(checkedAt) || checkedAt <= 0) return null;
  try {
    return new Date(checkedAt).toLocaleTimeString(locale, {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return null;
  }
}
