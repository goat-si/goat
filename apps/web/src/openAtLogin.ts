import type { WebTranslationKey } from "./i18n/index.ts";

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

const SYSTEM_STATES = new Set<string>(["enabled", "disabled", "disabled_by_os", "requires_approval"]);
const UNSUPPORTED_REASONS = new Set<string>(["unsupported_platform", "unpackaged"]);
const ERROR_CODES = new Set<string>([
  "untrusted",
  "invalid_input",
  "unsupported_platform",
  "unpackaged",
  "read_failed",
  "write_failed",
  "os_refused",
]);

export function parseDesktopLoginItemState(raw: unknown): DesktopLoginItemState | null {
  if (typeof raw !== "object" || raw === null) return null;
  const record = raw as Record<string, unknown>;
  if (typeof record.supported !== "boolean") return null;
  if (typeof record.enabled !== "boolean") return null;
  if (typeof record.ok !== "boolean") return null;
  if (
    record.systemState !== null &&
    (typeof record.systemState !== "string" || !SYSTEM_STATES.has(record.systemState))
  ) {
    return null;
  }
  if (
    record.unsupportedReason !== null &&
    (typeof record.unsupportedReason !== "string" || !UNSUPPORTED_REASONS.has(record.unsupportedReason))
  ) {
    return null;
  }
  if (
    record.errorCode !== null &&
    (typeof record.errorCode !== "string" || !ERROR_CODES.has(record.errorCode))
  ) {
    return null;
  }
  return {
    supported: record.supported,
    enabled: record.enabled,
    systemState: record.systemState as DesktopLoginItemSystemState | null,
    unsupportedReason: record.unsupportedReason as DesktopLoginItemUnsupportedReason | null,
    ok: record.ok,
    errorCode: record.errorCode as DesktopLoginItemErrorCode | null,
  };
}

export function loginItemStatusKey(state: DesktopLoginItemState): WebTranslationKey | null {
  if (!state.ok) {
    if (state.errorCode === "read_failed") return "settings.general.openAtLogin.readFailed";
    return "settings.general.openAtLogin.writeFailed";
  }
  if (state.systemState === "disabled_by_os") {
    return "settings.general.openAtLogin.disabledByOs";
  }
  if (state.systemState === "requires_approval") {
    return "settings.general.openAtLogin.requiresApproval";
  }
  return null;
}
