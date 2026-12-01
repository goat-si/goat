// Typed view models for Settings > Computer use, wired directly to `@goat2/contracts-rs`
// `ComputerUsePermissions`, `ComputerUseHelperSource`, and `HostSettings`.
import type {
  ComputerUseHelperSource as ContractComputerUseHelperSource,
  ComputerUsePermissions,
  CursorNameLabel,
  HostSettings,
} from "@goat2/contracts-rs";
import type { DesktopPermissionGuideTarget } from "../env.d.ts";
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
): { source: ComputerUseHelperSource; badge: string; isHelperApp: boolean; isSharedHelper: boolean } | null {
  switch (rawSource) {
    case "shared_goat1_nightly":
      return {
        source: "shared_goat1_nightly",
        badge: "Shared helper (Nightly)",
        isHelperApp: true,
        isSharedHelper: true,
      };
    case "shared_goat1":
      return {
        source: "shared_goat1",
        badge: "Shared helper",
        isHelperApp: true,
        isSharedHelper: true,
      };
    case "installed":
      return {
        source: "installed",
        badge: "Installed helper",
        isHelperApp: true,
        isSharedHelper: false,
      };
    case "bundled":
      return {
        source: "bundled",
        badge: "Bundled helper",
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
): { source: ComputerUseHelperSource; badge: string; isHelperApp: boolean; isSharedHelper: boolean } {
  const lowerId = bundleId?.toLowerCase() ?? "";
  const lowerName = name?.toLowerCase() ?? "";
  const isHelperApp =
    lowerId.includes("computer-use") ||
    lowerId.includes("helper") ||
    lowerName.includes("computer use") ||
    lowerName.includes("helper");

  if (!bundleId && !name) {
    return { source: "unknown", badge: "Helper not detected", isHelperApp: false, isSharedHelper: false };
  }
  if (lowerId === "si.goat.desktop.nightly.computer-use") {
    return {
      source: "shared_goat1_nightly",
      badge: "Shared helper (Nightly)",
      isHelperApp: true,
      isSharedHelper: true,
    };
  }
  if (lowerId === "si.goat.desktop.computer-use") {
    return {
      source: "shared_goat1",
      badge: "Shared helper",
      isHelperApp: true,
      isSharedHelper: true,
    };
  }
  if (isHelperApp && lowerId.includes(".dev.")) {
    return { source: "bundled", badge: "Bundled helper", isHelperApp: true, isSharedHelper: false };
  }
  if (isHelperApp) {
    return { source: "installed", badge: "Installed helper", isHelperApp: true, isSharedHelper: false };
  }
  return { source: "app", badge: "Host app", isHelperApp: false, isSharedHelper: false };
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
): { label: string; tone: ComputerUseHealthTone } {
  switch (readinessKind) {
    case "disabled":
      return { label: "Disabled", tone: "muted" };
    case "unavailable":
      return { label: "Not reported by host", tone: "muted" };
    case "ready":
      return { label: "Ready", tone: "ready" };
    case "helper_unreachable":
      return { label: "Helper did not answer", tone: "warn" };
    case "permission_missing":
      return { label: "Permission needed", tone: "warn" };
    case "identity_unverified":
      return { label: "Identity unverified", tone: "warn" };
    case "driver_unavailable":
      return { label: "Driver unavailable", tone: "danger" };
    default:
      return permissions === null
        ? { label: capability === true ? "Checking…" : "Not checked yet", tone: "muted" }
        : { label: "Status unknown", tone: "muted" };
  }
}

function deriveStatusSummary(input: {
  readonly readinessKind: ComputerUseReadinessKind;
  readonly isSharedHelper: boolean;
  readonly needsRestart: boolean;
}): string {
  if (input.readinessKind === "disabled") {
    return "Computer use is turned off on this host";
  }
  if (input.readinessKind === "helper_unreachable") {
    return "Helper did not answer. Existing macOS permissions do not need to be re-granted.";
  }
  if (input.needsRestart) {
    return "Restart required after granting Screen Recording";
  }
  if (input.readinessKind === "ready") {
    return input.isSharedHelper
      ? "Permissions verified via shared helper (no re-grant needed)"
      : "Permissions verified; ready for agent turns";
  }
  if (input.readinessKind === "permission_missing") {
    return "Waiting for macOS permission grants";
  }
  if (input.readinessKind === "identity_unverified") {
    return "App identity could not be verified";
  }
  if (input.readinessKind === "driver_unavailable") {
    return "Computer use driver unavailable";
  }
  return "Waiting for host permissions check";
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
  },
): ComputerUseHelperStatusView {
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
    ? fromContract.badge
    : permissions === null && options?.capability !== false
      ? "Checking helper…"
      : fromGrantee.badge;
  const isSharedHelper = fromContract ? fromContract.isSharedHelper : fromGrantee.isSharedHelper;
  const isHelperApp = fromContract ? fromContract.isHelperApp : helperPath !== null || fromGrantee.isHelperApp;

  const readinessKind = deriveReadinessKind(permissions, options?.capability, effectiveEnabled);
  const helperUnreachable = readinessKind === "helper_unreachable";
  const permissionMissing = readinessKind === "permission_missing";
  const health = deriveHealth(readinessKind, permissions, options?.capability);
  const statusSummary = deriveStatusSummary({
    readinessKind,
    isSharedHelper,
    needsRestart,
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
}): readonly string[] {
  const { name, bundleId, isHelperApp, source } = input;
  const sharedHint =
    source === "shared_goat1_nightly"
      ? ` GOAT 2 is sharing ${name} with GOAT (Nightly); make sure that exact copy is toggled on.`
      : source === "shared_goat1"
        ? ` GOAT 2 is sharing ${name} with another GOAT install; make sure that exact copy is toggled on.`
        : isHelperApp
          ? ` GOAT, GOAT Nightly, and GOAT 2 (Dev) can each list their own ${name}, and only the copy checked below counts.`
          : "";

  const tips: string[] = [
    `${name} is already on in the list but still shows Not allowed: macOS lists each copy as its own row under the same name, so the switch that is on may belong to another copy.${sharedHint} Try toggling the switch off and back on, or verify the path below.`,
  ];
  if (isHelperApp) {
    tips.push(
      `Only the switch for ${name} counts. Turning on GOAT, Terminal, or another app does not grant computer use permission.`,
    );
  }
  tips.push(
    `If you cannot tell which row is for this copy, or ${name} is missing from the list, click "Open guide" and drag it from the panel into System Settings, or show it in Finder and drag it in, then turn its switch on.`,
    `After an update or a new development build, macOS can treat ${name} as a new app and list it twice. You can remove a stale row with the minus button, but removing another GOAT app's row revokes that app's permission until allowed again.`,
  );
  if (bundleId) {
    tips.push(
      `To clear only the entries for the copy GOAT 2 is checking, run these in Terminal, then allow it again: tccutil reset Accessibility ${bundleId} and tccutil reset ScreenCapture ${bundleId}`,
    );
  }
  return tips;
}

/** Waiting hint shown after clicking Open guide while macOS permission grant is pending. */
export function cuaWaitingHint(input: { readonly name: string; readonly isHelperApp: boolean }): string {
  const copyNote = input.isHelperApp
    ? `: GOAT, GOAT Nightly, and GOAT 2 (Dev) can each list their own ${input.name}, and only the copy for the app you are using counts.`
    : ".";
  return `Drag ${input.name} from the panel into the list, then turn on its switch. Already on but still waiting? The row that is on may be for another copy${copyNote} "Still not allowed?" below shows which copy GOAT 2 is checking.`;
}

/** Non-macOS platform guidance for Linux, Windows, and browser sessions. */
export function nonMacPlatformGuidance(platform: Exclude<ComputerUsePlatformKind, "macos">): {
  readonly title: string;
  readonly detail: string;
} {
  switch (platform) {
    case "linux":
      return {
        title: "Linux desktop session",
        detail:
          "Computer use on Linux needs a signed-in desktop session or a virtual display such as Xvfb. macOS Accessibility and Screen Recording permissions are not required.",
      };
    case "windows":
      return {
        title: "Windows desktop session",
        detail:
          "Computer use on Windows needs a signed-in desktop session. If Windows asks about Cua Driver, approve the prompt at this computer. macOS permissions are not required.",
      };
    default:
      return {
        title: "Desktop permissions",
        detail:
          "macOS Accessibility and Screen Recording controls appear when running the GOAT 2 desktop app on macOS.",
      };
  }
}

export function formatCheckedAt(checkedAt: number | null): string | null {
  if (checkedAt === null || !Number.isFinite(checkedAt) || checkedAt <= 0) return null;
  try {
    return new Date(checkedAt).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return null;
  }
}
