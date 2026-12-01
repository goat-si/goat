// Typed view models and additive upgrade parsers for Settings > Computer use.
// Strictly consumes `@goat2/contracts-rs` `ComputerUsePermissions` today (zero unknown outgoing wire fields)
// and gracefully upgrades when additive helper-status fields arrive from Lane B.
// Troubleshooting and platform guidance lifted/adapted from GOAT 1:
//   - apps/web/src/components/settings/CuaSetupDialog.logic.ts:144-194 @ 916b5ccc1b2
//   - apps/web/src/components/settings/CuaGrantSteps.tsx:249-299 @ 916b5ccc1b2
import type { ComputerUsePermissions } from "@goat2/contracts-rs";

export type ComputerUsePlatformKind = "macos" | "linux" | "windows" | "unknown";

export type ComputerUseHelperSource =
  | "shared_nightly"
  | "shared_goat"
  | "installed"
  | "bundled"
  | "app"
  | "unknown";

export type ComputerUseHealthTone = "ready" | "warn" | "danger" | "muted";

export interface ComputerUseHelperStatusView {
  readonly source: ComputerUseHelperSource;
  readonly sourceBadge: string;
  readonly name: string | null;
  readonly bundleId: string | null;
  readonly bundlePath: string | null;
  readonly version: string | null;
  readonly healthLabel: string;
  readonly healthTone: ComputerUseHealthTone;
  readonly leaseSummary: string | null;
  readonly checkedAt: number | null;
  readonly isHelperApp: boolean;
}

export interface ComputerUseToggleCapability {
  readonly supported: boolean;
  readonly enabled: boolean;
  readonly reason: string | null;
}

export const DEFAULT_COMPUTER_USE_TOGGLE: ComputerUseToggleCapability = {
  supported: false,
  enabled: true,
  reason: "Enabled by default on this host. Turning computer use off requires host toggle support not yet advertised by this build.",
};

const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/u;

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function readTrimmedString(value: unknown): string | null {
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

function classifySourceFromAdditive(
  rawSource: string | null,
  sharedWith: string | null,
): { source: ComputerUseHelperSource; badge: string } | null {
  if (sharedWith) {
    const lowerShared = sharedWith.toLowerCase();
    const source: ComputerUseHelperSource = lowerShared.includes("nightly")
      ? "shared_nightly"
      : "shared_goat";
    return { source, badge: `Shared with ${sharedWith}` };
  }
  if (!rawSource) return null;
  const normalized = rawSource.toLowerCase().replace(/[\s-]+/g, "_");
  if (normalized === "shared_nightly" || normalized === "shared_goat_nightly" || normalized === "nightly_shared") {
    return { source: "shared_nightly", badge: "Shared with GOAT (Nightly)" };
  }
  if (normalized === "shared" || normalized === "shared_goat" || normalized === "shared_v1") {
    return { source: "shared_goat", badge: "Shared with GOAT" };
  }
  if (normalized === "installed" || normalized === "installed_helper") {
    return { source: "installed", badge: "Installed helper" };
  }
  if (normalized === "bundled" || normalized === "bundled_helper" || normalized === "embedded") {
    return { source: "bundled", badge: "Bundled helper" };
  }
  if (normalized === "app" || normalized === "host_app" || normalized === "direct") {
    return { source: "app", badge: "Host app" };
  }
  return null;
}

function classifySourceFromGrantee(
  name: string | null,
  bundleId: string | null,
): { source: ComputerUseHelperSource; badge: string; isHelperApp: boolean } {
  const lowerId = bundleId?.toLowerCase() ?? "";
  const lowerName = name?.toLowerCase() ?? "";
  const isHelperApp =
    lowerId.includes("computer-use") ||
    lowerId.includes("helper") ||
    lowerName.includes("computer use") ||
    lowerName.includes("helper");

  if (!bundleId && !name) {
    return { source: "unknown", badge: "Helper not detected", isHelperApp: false };
  }
  if (isHelperApp && (lowerId.includes("nightly") || lowerName.includes("nightly"))) {
    return { source: "shared_nightly", badge: "Shared with GOAT (Nightly)", isHelperApp: true };
  }
  if (isHelperApp && lowerId.startsWith("si.goat.desktop")) {
    return { source: "shared_goat", badge: "Shared with GOAT", isHelperApp: true };
  }
  if (isHelperApp && lowerId.includes(".dev.")) {
    return { source: "bundled", badge: "Bundled helper", isHelperApp: true };
  }
  if (isHelperApp) {
    return { source: "installed", badge: "Installed helper", isHelperApp: true };
  }
  return { source: "app", badge: "Host app", isHelperApp: false };
}

function parseLeaseSummary(rawLease: unknown): string | null {
  if (!isRecord(rawLease)) return null;
  if (rawLease.active === false) return "No active control lease";
  if (rawLease.active === true) {
    const app = readTrimmedString(rawLease.app) ?? readTrimmedString(rawLease.targetApp);
    const holder = readTrimmedString(rawLease.holder) ?? readTrimmedString(rawLease.threadTitle);
    const parts = ["Active lease"];
    if (app) parts.push(`app: ${app}`);
    if (holder) parts.push(holder);
    return parts.join(" · ");
  }
  return readTrimmedString(rawLease.summary);
}

function deriveHealth(
  permissions: ComputerUsePermissions | null,
  capability: boolean | null | undefined,
  additiveHealth: string | null,
): { label: string; tone: ComputerUseHealthTone } {
  if (additiveHealth) {
    const lower = additiveHealth.toLowerCase();
    if (lower === "healthy" || lower === "ready" || lower === "running") {
      return { label: lower === "running" ? "Running" : "Healthy", tone: "ready" };
    }
    if (lower === "idle") {
      return { label: "Ready (idle)", tone: "ready" };
    }
    if (lower === "degraded" || lower === "permission_missing") {
      return { label: "Needs permissions", tone: "warn" };
    }
    if (lower === "unusable" || lower === "unavailable" || lower === "error") {
      return { label: "Unavailable", tone: "danger" };
    }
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

/**
 * Builds the Helper App Status Card view model from `ComputerUsePermissions`.
 * Works with today's `@goat2/contracts-rs` fields and upgrades gracefully if Lane B adds
 * additive helper metadata (`helper`, `helperSource`, `sharedWith`, `bundlePath`, `version`, `health`, `lease`).
 */
export function deriveComputerUseHelperStatus(
  permissions: ComputerUsePermissions | null,
  options?: { readonly capability?: boolean | null },
): ComputerUseHelperStatusView {
  const raw: Record<string, unknown> | null = isRecord(permissions)
    ? (permissions as unknown as Record<string, unknown>)
    : null;
  const rawHelper = raw && isRecord(raw.helper) ? raw.helper : null;
  const rawGrantee = raw && isRecord(raw.grantee) ? raw.grantee : null;

  const name =
    readTrimmedString(rawHelper?.name) ??
    readTrimmedString(permissions?.grantee?.name) ??
    null;
  const bundleId =
    readTrimmedString(rawHelper?.bundleId) ??
    readTrimmedString(permissions?.grantee?.bundleId) ??
    null;
  const candidatePath =
    readTrimmedString(rawHelper?.bundlePath) ??
    readTrimmedString(rawHelper?.path) ??
    readTrimmedString(rawGrantee?.bundlePath) ??
    readTrimmedString(raw?.helperPath) ??
    readTrimmedString(raw?.bundlePath) ??
    null;
  const bundlePath = isSafeRevealPath(candidatePath) ? candidatePath : null;
  const version =
    readTrimmedString(rawHelper?.version) ??
    readTrimmedString(raw?.helperVersion) ??
    null;
  const additiveHealth =
    readTrimmedString(rawHelper?.health) ??
    readTrimmedString(rawHelper?.status) ??
    readTrimmedString(raw?.helperHealth) ??
    null;
  const additiveSource =
    readTrimmedString(rawHelper?.source) ??
    readTrimmedString(rawHelper?.origin) ??
    readTrimmedString(rawHelper?.kind) ??
    readTrimmedString(raw?.helperSource) ??
    null;
  const sharedWith =
    readTrimmedString(rawHelper?.sharedWith) ??
    readTrimmedString(raw?.sharedWith) ??
    null;
  const leaseSummary =
    parseLeaseSummary(rawHelper?.lease ?? raw?.activeLease ?? raw?.lease) ??
    (permissions?.state === "ready" ? "Permissions verified; ready for agent turns" : null);

  const fromGrantee = classifySourceFromGrantee(name, bundleId);
  const fromAdditive = classifySourceFromAdditive(additiveSource, sharedWith);
  const source = fromAdditive ? fromAdditive.source : fromGrantee.source;
  const sourceBadge = fromAdditive
    ? fromAdditive.badge
    : permissions === null && options?.capability !== false
      ? "Checking helper…"
      : fromGrantee.badge;
  const isHelperApp =
    source === "shared_nightly" ||
    source === "shared_goat" ||
    source === "installed" ||
    source === "bundled" ||
    fromGrantee.isHelperApp;

  const health = deriveHealth(permissions, options?.capability, additiveHealth);

  return {
    source,
    sourceBadge,
    name,
    bundleId,
    bundlePath,
    version,
    healthLabel: health.label,
    healthTone: health.tone,
    leaseSummary,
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
    source === "shared_nightly"
      ? ` GOAT 2 is sharing ${name} with GOAT (Nightly); make sure that exact copy is toggled on.`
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
