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
  readonly healthLabel: string;
  readonly healthTone: ComputerUseHealthTone;
  readonly statusSummary: string;
  readonly checkedAt: number | null;
  readonly isHelperApp: boolean;
}

const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u;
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

/**
 * Validates a local path before offering "Show in Finder".
 * Mirrors desktop `externalLauncher.ts` safety checks (absolute POSIX path, no UNC/flag prefix, no control chars).
 */
export function isSafeRevealPath(value: string | null | undefined): value is string {
  if (typeof value !== "string") return false;
  if (value.length === 0 || CONTROL_CHAR_PATTERN.test(value)) return false;
  if (!value.startsWith("/") || value.startsWith("//") || value.startsWith("-")) return false;
  if (value.split("/").includes("..")) return false;
  return true;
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
  if (isSafeRevealPath(helperPath) && helperPath.endsWith(".app")) {
    const name = readTrimmedString(permissions?.grantee?.name);
    return name ? { bundlePath: helperPath, name } : { bundlePath: helperPath };
  }
  const showInFinderPath = readTrimmedString(permissions?.showInFinderPath);
  if (isSafeRevealPath(showInFinderPath) && showInFinderPath.endsWith(".app")) {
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
  locale: WebLocale,
): { label: string; tone: ComputerUseHealthTone } {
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

function deriveStatusSummary(input: {
  readonly readinessKind: ComputerUseReadinessKind;
  readonly isSharedHelper: boolean;
  readonly needsRestart: boolean;
  readonly locale: WebLocale;
}): string {
  const { locale } = input;
  if (input.readinessKind === "disabled") {
    return webT("settings.computerUse.summary.disabled", undefined, locale);
  }
  if (input.readinessKind === "helper_unreachable") {
    return webT("settings.computerUse.summary.unreachable", undefined, locale);
  }
  if (input.needsRestart) {
    return webT("settings.computerUse.summary.restart", undefined, locale);
  }
  if (input.readinessKind === "ready") {
    return input.isSharedHelper
      ? webT("settings.computerUse.summary.readyShared", undefined, locale)
      : webT("settings.computerUse.summary.ready", undefined, locale);
  }
  if (input.readinessKind === "permission_missing") {
    return webT("settings.computerUse.summary.permissionMissing", undefined, locale);
  }
  if (input.readinessKind === "identity_unverified") {
    return webT("settings.computerUse.summary.identityUnverified", undefined, locale);
  }
  if (input.readinessKind === "driver_unavailable") {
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
    /** Language of the labels; defaults to the active web language. */
    readonly locale?: WebLocale;
  },
): ComputerUseHelperStatusView {
  const locale = options?.locale ?? getWebLocale();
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

  const fromContract = classifySourceFromContract(permissions?.helperSource);
  const fromGrantee = classifySourceFromGrantee(name, bundleId);
  const source = fromContract ? fromContract.source : fromGrantee.source;
  const sourceBadge = fromContract
    ? webT(fromContract.badge, undefined, locale)
    : permissions === null && options?.capability !== false
      ? webT("settings.computerUse.source.checking", undefined, locale)
      : webT(fromGrantee.badge, undefined, locale);
  const isSharedHelper = fromContract ? fromContract.isSharedHelper : fromGrantee.isSharedHelper;
  const isHelperApp = fromContract ? fromContract.isHelperApp : helperPath !== null || fromGrantee.isHelperApp;

  const readinessKind = deriveReadinessKind(permissions, options?.capability, effectiveEnabled);
  const helperUnreachable = readinessKind === "helper_unreachable";
  const permissionMissing = readinessKind === "permission_missing";
  const health = deriveHealth(readinessKind, permissions, options?.capability, locale);
  const statusSummary = deriveStatusSummary({
    readinessKind,
    isSharedHelper,
    needsRestart,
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
