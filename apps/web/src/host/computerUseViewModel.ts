// Typed view models for Settings > Computer use, wired directly to `@goat2/contracts-rs`
// `ComputerUsePermissions`, `ComputerUseHelperSource`, and `HostSettings`.
import type {
  ComputerUseHelperSource as ContractComputerUseHelperSource,
  ComputerUsePermissions,
  CursorNameLabel,
  HostSettings,
} from "@goat2/contracts-rs";
import type { DesktopPermissionGuideTarget } from "../env.d.ts";
import { getWebLocale, webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import type {
  ComputerUsePermissionsPayload,
  PlatformPreflightItem,
  PlatformPreflightStatus,
} from "./computerUsePermissions.ts";
import type { CommandBody, CommandResult } from "./wire.ts";

export type ComputerUsePlatformKind = "macos" | "linux" | "windows" | "unknown";

export type ComputerUseHelperSource =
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

type UpdateSettingsPatch = Omit<CommandBody<"update_settings">, "type">;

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
  readonly source: ComputerUseHelperSource;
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
): DesktopPermissionGuideTarget | undefined {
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
): { source: ComputerUseHelperSource; badge: WebTranslationKey; isHelperApp: boolean; isSharedHelper: boolean } | null {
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
): { source: ComputerUseHelperSource; badge: WebTranslationKey; isHelperApp: boolean; isSharedHelper: boolean } {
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
  locale: WebLocale,
): { label: string; tone: ComputerUseHealthTone } {
  if (permissions === null && permissionsError) {
    return { label: webT("settings.computerUse.health.checkFailed", undefined, locale), tone: "danger" };
  }
  if (permissions === null && capability === null) {
    return { label: webT("settings.computerUse.status.hostOffline", undefined, locale), tone: "muted" };
  }
  switch (readinessKind) {
    case "disabled":
      return { label: webT("settings.computerUse.health.disabled", undefined, locale), tone: "muted" };
    case "unavailable":
      return { label: webT("settings.computerUse.health.notReported", undefined, locale), tone: "muted" };
    case "ready":
      return { label: webT("settings.computerUse.health.ready", undefined, locale), tone: "ready" };
    case "helper_unreachable":
      return { label: webT("settings.computerUse.health.unreachable", undefined, locale), tone: "warn" };
    case "permission_missing":
      return { label: webT("settings.computerUse.health.permissionNeeded", undefined, locale), tone: "warn" };
    case "identity_unverified":
      return { label: webT("settings.computerUse.health.identityUnverified", undefined, locale), tone: "warn" };
    case "driver_unavailable":
      return { label: webT("settings.computerUse.health.driverUnavailable", undefined, locale), tone: "danger" };
    default:
      return permissions === null
        ? {
            label:
              capability === true
                ? webT("settings.computerUse.health.checking", undefined, locale)
                : webT("settings.computerUse.health.notChecked", undefined, locale),
            tone: "muted",
          }
        : { label: webT("settings.computerUse.health.unknown", undefined, locale), tone: "muted" };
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
  readonly labelKey: WebTranslationKey;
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
  readonly locale: WebLocale;
}): string {
  const { locale, platform } = input;
  if (!input.hasPermissions && input.permissionsError) {
    return webT("settings.computerUse.summary.checkFailed", undefined, locale);
  }
  if (!input.hasPermissions && input.capability === null) {
    return webT("settings.computerUse.summary.hostOffline", undefined, locale);
  }
  if (input.readinessKind === "disabled") {
    return webT("settings.computerUse.summary.disabled", undefined, locale);
  }
  if (input.readinessKind === "helper_unreachable") {
    return platform === "windows" || platform === "linux"
      ? webT("settings.computerUse.summary.unreachableGeneric", undefined, locale)
      : webT("settings.computerUse.summary.unreachable", undefined, locale);
  }
  if (input.needsRestart) {
    return platform === "windows" || platform === "linux"
      ? webT("settings.computerUse.summary.restartGeneric", undefined, locale)
      : webT("settings.computerUse.summary.restart", undefined, locale);
  }
  if (input.readinessKind === "ready") {
    return input.isSharedHelper
      ? webT("settings.computerUse.summary.readyShared", undefined, locale)
      : webT("settings.computerUse.summary.ready", undefined, locale);
  }
  if (input.readinessKind === "permission_missing") {
    if (platform === "windows") {
      return webT("settings.computerUse.summary.permissionMissingWindows", undefined, locale);
    }
    if (platform === "linux") {
      return webT("settings.computerUse.summary.permissionMissingLinux", undefined, locale);
    }
    return webT("settings.computerUse.summary.permissionMissing", undefined, locale);
  }
  if (input.readinessKind === "identity_unverified") {
    return webT("settings.computerUse.summary.identityUnverified", undefined, locale);
  }
  if (input.readinessKind === "driver_unavailable") {
    if (platform === "windows") {
      return webT("settings.computerUse.summary.driverUnavailableWindows", undefined, locale);
    }
    if (platform === "linux") {
      return webT("settings.computerUse.summary.driverUnavailableLinux", undefined, locale);
    }
    return webT("settings.computerUse.summary.driverUnavailable", undefined, locale);
  }
  return webT("settings.computerUse.summary.waiting", undefined, locale);
}

/**
 * Builds the Helper App Status Card view model strictly from `@goat2/contracts-rs` `ComputerUsePermissions`.
 */
export function deriveComputerUseHelperStatus(
  permissions: ComputerUsePermissions | null,
  options?: {
    readonly capability?: boolean | null;
    /** Authoritative master toggle override (from HostSettings.computerUseEnabled) when available. */
    readonly enabled?: boolean | null;
    /** Active target platform when known, used to avoid macOS copy leaks on Windows/Linux. */
    readonly platform?: ComputerUsePlatformKind;
    /** Latest permissions poll error, if any. */
    readonly permissionsError?: string | null;
    /** Language of the labels; defaults to the active web language. */
    readonly locale?: WebLocale;
  },
): ComputerUseHelperStatusView {
  const locale = options?.locale ?? getWebLocale();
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
  const displayServer = readTrimmedString(extended?.displayServer);
  const rawInputMode = extended?.inputMode;
  const inputMode: "background" | "foreground_only" | "mixed" | null =
    rawInputMode === "background" || rawInputMode === "foreground_only" || rawInputMode === "mixed"
      ? rawInputMode
      : null;
  const driverVersion = readTrimmedString(extended?.driverVersion ?? undefined);
  const preflightItems = Array.isArray(extended?.preflightItems) ? extended.preflightItems : [];

  const fromContract = classifySourceFromContract(permissions?.helperSource);
  const fromGrantee = classifySourceFromGrantee(name, bundleId);
  const source = fromContract ? fromContract.source : fromGrantee.source;
  const sourceBadge = fromContract
    ? webT(fromContract.badge, undefined, locale)
    : permissions === null && options?.capability === true && !permissionsError
      ? webT("settings.computerUse.source.checking", undefined, locale)
      : webT(fromGrantee.badge, undefined, locale);
  const isSharedHelper = fromContract ? fromContract.isSharedHelper : fromGrantee.isSharedHelper;
  const isHelperApp = fromContract ? fromContract.isHelperApp : helperPath !== null || fromGrantee.isHelperApp;

  const readinessKind = deriveReadinessKind(permissions, options?.capability, effectiveEnabled);
  const helperUnreachable = readinessKind === "helper_unreachable";
  const permissionMissing = readinessKind === "permission_missing";
  const health = deriveHealth(readinessKind, permissions, options?.capability, permissionsError, locale);
  const statusSummary = deriveStatusSummary({
    readinessKind,
    isSharedHelper,
    needsRestart,
    platform: resolvedPlatform,
    capability: options?.capability,
    permissionsError,
    hasPermissions: permissions !== null,
    locale,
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
  readonly source: ComputerUseHelperSource;
  /** Language of the tips; defaults to the active web language. */
  readonly locale?: WebLocale;
}): readonly string[] {
  const { name, bundleId, isHelperApp, source } = input;
  const locale = input.locale ?? getWebLocale();
  const firstTip =
    source === "shared_goat1_nightly"
      ? webT("settings.computerUse.tips.notAllowedSharedNightly", { name }, locale)
      : source === "shared_goat1"
        ? webT("settings.computerUse.tips.notAllowedShared", { name }, locale)
        : isHelperApp
          ? webT("settings.computerUse.tips.notAllowedHelperApp", { name }, locale)
          : webT("settings.computerUse.tips.notAllowed", { name }, locale);

  const tips: string[] = [firstTip];
  if (isHelperApp) {
    tips.push(webT("settings.computerUse.tips.onlyThisSwitch", { name }, locale));
  }
  tips.push(
    webT("settings.computerUse.tips.cannotTell", { name }, locale),
    webT("settings.computerUse.tips.listedTwice", { name }, locale),
  );
  if (bundleId) {
    tips.push(webT("settings.computerUse.tips.tccutilReset", { bundleId }, locale));
  }
  return tips;
}

/** Waiting hint shown after clicking Open guide while macOS permission grant is pending. */
export function cuaWaitingHint(input: {
  readonly name: string;
  readonly isHelperApp: boolean;
  /** Language of the hint; defaults to the active web language. */
  readonly locale?: WebLocale;
}): string {
  const locale = input.locale ?? getWebLocale();
  return input.isHelperApp
    ? webT("settings.computerUse.waitingHint.helperApp", { name: input.name }, locale)
    : webT("settings.computerUse.waitingHint.app", { name: input.name }, locale);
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
  locale: WebLocale = getWebLocale(),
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
        title: webT("settings.computerUse.windows.sessionTitle", undefined, locale),
        detail: webT("settings.computerUse.windows.sessionDetail", undefined, locale),
      },
      {
        id: "uia_helper",
        status: permissions?.state === "driver_unavailable"
          ? "unavailable"
          : grantToPreflightStatus(permissions?.accessibility, permissions?.state),
        title: webT("settings.computerUse.windows.uiaTitle", undefined, locale),
        detail: webT("settings.computerUse.windows.uiaDetail", undefined, locale),
      },
      {
        id: "capture",
        status: grantToPreflightStatus(permissions?.screenRecording, permissions?.state),
        title: webT("settings.computerUse.windows.captureTitle", undefined, locale),
        detail: webT("settings.computerUse.windows.captureDetail", undefined, locale),
      },
      {
        id: "input",
        status: extended?.inputMode === "background" ? "ready" : "limited",
        title: webT("settings.computerUse.windows.inputTitle", undefined, locale),
        detail: webT("settings.computerUse.windows.inputDetail", undefined, locale),
      },
    ];
    return {
      items,
      tips: [
        webT("settings.computerUse.windows.tipUac", undefined, locale),
        webT("settings.computerUse.windows.tipUipi", undefined, locale),
        webT("settings.computerUse.windows.tipSession0", undefined, locale),
        webT("settings.computerUse.windows.tipSmartAppControl", undefined, locale),
      ],
    };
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
      title: webT("settings.computerUse.linux.sessionTitle", undefined, locale),
      detail: webT("settings.computerUse.linux.sessionDetail", undefined, locale),
    },
    {
      id: "atspi",
      status: atspiStatus,
      title: webT("settings.computerUse.linux.atspiTitle", undefined, locale),
      detail: webT("settings.computerUse.linux.atspiDetail", undefined, locale),
      copyCommand: "gsettings set org.gnome.desktop.interface toolkit-accessibility true",
    },
    {
      id: "capture",
      status: captureStatus,
      title: webT("settings.computerUse.linux.captureTitle", undefined, locale),
      detail: webT("settings.computerUse.linux.captureDetail", undefined, locale),
      ...(extended?.displayServer === "x11"
        ? { copyCommand: "setsid xcompmgr >/dev/null 2>&1 &" }
        : {}),
    },
    {
      id: "input",
      status: extended?.inputMode === "background" ? "ready" : "limited",
      title: webT("settings.computerUse.linux.inputTitle", undefined, locale),
      detail: webT("settings.computerUse.linux.inputDetail", undefined, locale),
    },
  ];
  return {
    items,
    tips: [
      webT("settings.computerUse.linux.tipAtspi", undefined, locale),
      webT("settings.computerUse.linux.tipWaylandPortal", undefined, locale),
      webT("settings.computerUse.linux.tipGnomeWinrects", undefined, locale),
      webT("settings.computerUse.linux.tipX11Compositor", undefined, locale),
    ],
  };
}

/** Non-macOS platform guidance for Linux, Windows, and browser sessions. */
export function nonMacPlatformGuidance(
  platform: Exclude<ComputerUsePlatformKind, "macos">,
  locale: WebLocale = getWebLocale(),
): {
  readonly title: string;
  readonly detail: string;
} {
  switch (platform) {
    case "linux":
      return {
        title: webT("settings.computerUse.guidance.linuxTitle", undefined, locale),
        detail: webT("settings.computerUse.guidance.linuxDetail", undefined, locale),
      };
    case "windows":
      return {
        title: webT("settings.computerUse.guidance.windowsTitle", undefined, locale),
        detail: webT("settings.computerUse.guidance.windowsDetail", undefined, locale),
      };
    default:
      return {
        title: webT("settings.computerUse.guidance.otherTitle", undefined, locale),
        detail: webT("settings.computerUse.guidance.otherDetail", undefined, locale),
      };
  }
}

/** Clock time of the last helper check, formatted for the active web language (or `locale`). */
export function formatCheckedAt(checkedAt: number | null, locale: WebLocale = getWebLocale()): string | null {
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
