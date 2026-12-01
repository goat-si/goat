// Typed view models for Settings > Computer use, wired 1:1 to `@goat2/contracts-rs`
// `ComputerUsePermissions` and `ComputerUseHelperSource` (562d6fb8fc6).
// Troubleshooting and platform guidance lifted/adapted from GOAT 1:
//   - apps/web/src/components/settings/CuaSetupDialog.logic.ts:144-194 @ 916b5ccc1b2
//   - apps/web/src/components/settings/CuaGrantSteps.tsx:249-299 @ 916b5ccc1b2
import type {
  ComputerUseHelperSource as ContractComputerUseHelperSource,
  ComputerUsePermissions,
} from "@goat2/contracts-rs";
import type { DesktopPermissionGuideTarget } from "../env.d.ts";

export type ComputerUsePlatformKind = "macos" | "linux" | "windows" | "unknown";

export type ComputerUseHelperSource =
  | "shared_goat1_nightly"
  | "shared_goat1"
  | "installed"
  | "bundled"
  | "app"
  | "unknown";

export type ComputerUseHealthTone = "ready" | "warn" | "danger" | "muted";

export interface ComputerUseHelperStatusView {
  readonly source: ComputerUseHelperSource;
  readonly sourceBadge: string;
  readonly isSharedGoat1: boolean;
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

function readTrimmedString(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed.length === 0 || CONTROL_CHAR_PATTERN.test(trimmed)) return null;
  return trimmed;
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
): { source: ComputerUseHelperSource; badge: string; isHelperApp: boolean; isSharedGoat1: boolean } | null {
  switch (rawSource) {
    case "shared_goat1_nightly":
      return {
        source: "shared_goat1_nightly",
        badge: "Shared with GOAT 1 (Nightly)",
        isHelperApp: true,
        isSharedGoat1: true,
      };
    case "shared_goat1":
      return {
        source: "shared_goat1",
        badge: "Shared with GOAT 1",
        isHelperApp: true,
        isSharedGoat1: true,
      };
    case "installed":
      return {
        source: "installed",
        badge: "Installed helper",
        isHelperApp: true,
        isSharedGoat1: false,
      };
    case "bundled":
      return {
        source: "bundled",
        badge: "Bundled helper",
        isHelperApp: true,
        isSharedGoat1: false,
      };
    default:
      return null;
  }
}

function classifySourceFromGrantee(
  name: string | null,
  bundleId: string | null,
): { source: ComputerUseHelperSource; badge: string; isHelperApp: boolean; isSharedGoat1: boolean } {
  const lowerId = bundleId?.toLowerCase() ?? "";
  const lowerName = name?.toLowerCase() ?? "";
  const isHelperApp =
    lowerId.includes("computer-use") ||
    lowerId.includes("helper") ||
    lowerName.includes("computer use") ||
    lowerName.includes("helper");

  if (!bundleId && !name) {
    return { source: "unknown", badge: "Helper not detected", isHelperApp: false, isSharedGoat1: false };
  }
  if (lowerId === "si.goat.desktop.nightly.computer-use") {
    return {
      source: "shared_goat1_nightly",
      badge: "Shared with GOAT 1 (Nightly)",
      isHelperApp: true,
      isSharedGoat1: true,
    };
  }
  if (lowerId === "si.goat.desktop.computer-use") {
    return {
      source: "shared_goat1",
      badge: "Shared with GOAT 1",
      isHelperApp: true,
      isSharedGoat1: true,
    };
  }
  if (isHelperApp && lowerId.includes(".dev.")) {
    return { source: "bundled", badge: "Bundled helper", isHelperApp: true, isSharedGoat1: false };
  }
  if (isHelperApp) {
    return { source: "installed", badge: "Installed helper", isHelperApp: true, isSharedGoat1: false };
  }
  return { source: "app", badge: "Host app", isHelperApp: false, isSharedGoat1: false };
}

function deriveHealth(
  permissions: ComputerUsePermissions | null,
  capability: boolean | null | undefined,
  effectiveEnabled: boolean | null,
): { label: string; tone: ComputerUseHealthTone } {
  if (effectiveEnabled === false) {
    return { label: "Disabled", tone: "muted" };
  }
  if (capability === false) {
    return { label: "Not reported by host", tone: "muted" };
  }
  if (permissions === null) {
    return { label: capability === true ? "Checking…" : "Not checked yet", tone: "muted" };
  }
  switch (permissions.state) {
    case "ready":
      return { label: "Ready", tone: "ready" };
    case "permission_missing":
      return { label: "Permissions needed", tone: "warn" };
    case "identity_unverified":
      return { label: "Identity unverified", tone: "warn" };
    case "driver_unavailable":
      return { label: "Driver unavailable", tone: "danger" };
    default:
      return { label: "Status unknown", tone: "muted" };
  }
}

function deriveStatusSummary(input: {
  readonly permissions: ComputerUsePermissions | null;
  readonly effectiveEnabled: boolean | null;
  readonly isSharedGoat1: boolean;
  readonly needsRestart: boolean;
}): string {
  if (input.effectiveEnabled === false) {
    return "Computer use is turned off on this host";
  }
  if (input.needsRestart) {
    return "Restart required after granting Screen Recording";
  }
  if (input.permissions?.state === "ready") {
    return input.isSharedGoat1
      ? "Permissions verified via shared GOAT 1 helper (no re-grant needed)"
      : "Permissions verified; ready for agent turns";
  }
  if (input.permissions?.state === "permission_missing") {
    return "Waiting for macOS permission grants";
  }
  if (input.permissions?.state === "identity_unverified") {
    return "App identity could not be verified";
  }
  if (input.permissions?.state === "driver_unavailable") {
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
  const isSharedGoat1 = fromContract ? fromContract.isSharedGoat1 : fromGrantee.isSharedGoat1;
  const isHelperApp = fromContract ? fromContract.isHelperApp : helperPath !== null || fromGrantee.isHelperApp;

  const health = deriveHealth(permissions, options?.capability, effectiveEnabled);
  const statusSummary = deriveStatusSummary({
    permissions,
    effectiveEnabled,
    isSharedGoat1,
    needsRestart,
  });

  return {
    source,
    sourceBadge,
    isSharedGoat1,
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
 * GOAT 1 "Still not allowed?" remedies (CuaSetupDialog.logic.ts:144-164 @ 916b5ccc1b2).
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
      ? ` GOAT 2 is sharing ${name} with GOAT 1 (Nightly); make sure that exact copy is toggled on.`
      : source === "shared_goat1"
        ? ` GOAT 2 is sharing ${name} with GOAT 1; make sure that exact copy is toggled on.`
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
    `After an update or a new development build, macOS can treat ${name} as a new app and list it twice. You can remove a stale row with the − button, but removing another GOAT app's row revokes that app's permission until allowed again.`,
  );
  if (bundleId) {
    tips.push(
      `To clear only the entries for the copy GOAT 2 is checking, run these in Terminal, then allow it again: tccutil reset Accessibility ${bundleId} and tccutil reset ScreenCapture ${bundleId}`,
    );
  }
  return tips;
}

/** GOAT 1 waiting hint shown after clicking Open guide (CuaGrantSteps.tsx:289-299 @ 916b5ccc1b2). */
export function cuaWaitingHint(input: { readonly name: string; readonly isHelperApp: boolean }): string {
  const copyNote = input.isHelperApp
    ? `: GOAT, GOAT Nightly, and GOAT 2 (Dev) can each list their own ${input.name}, and only the copy for the app you are using counts.`
    : ".";
  return `Drag ${input.name} from the panel into the list, then turn on its switch. Already on but still waiting? The row that is on may be for another copy${copyNote} "Still not allowed?" below shows which copy GOAT 2 is checking.`;
}

/** GOAT 1 non-macOS platform guidance (CuaSetupDialog.logic.ts:183-194 @ 916b5ccc1b2). */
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
