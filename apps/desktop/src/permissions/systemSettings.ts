// Allowlisted macOS System Settings deep links and IPC handlers for permission setup.
import type { MacPermissionTarget } from "./MacPermissionHelper.ts";

export const SYSTEM_SETTINGS_URLS = Object.freeze({
  "screen-recording": "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
  accessibility: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
  "input-monitoring": "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent",
  "full-disk-access": "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
  microphone: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
  notifications: "x-apple.systempreferences:com.apple.preference.notifications",
  automation: "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation",
});
// macOS 27.0–27.2 renamed Accessibility to "Device Control and Data Access"; macOS 27.3+ split
// app-control grants into "System & App Protection Override" (added by hand with +) while
// Privacy_Accessibility lands on the assistive-only list. Open Privacy & Security root on 27.3+.
const PRIVACY_AND_SECURITY_URL = "x-apple.systempreferences:com.apple.preference.security";

export type MacosControlPaneKind =
  | "accessibility"
  | "device-control-and-data-access"
  | "system-and-app-protection";

export interface MacosControlPaneInfo {
  readonly kind: MacosControlPaneKind;
  readonly settingsPaneName: string;
  readonly url: string;
  readonly requiresManualAdd: boolean;
}

function parseMacosVersion(macosVersion: string | null | undefined): readonly [number, number] | null {
  const trimmed = (macosVersion ?? "").trim();
  if (!trimmed) return null;
  const parts = trimmed.split(".");
  const major = Number(parts[0]);
  const minor = parts[1] === undefined ? 0 : Number(parts[1]);
  if (!Number.isInteger(major) || !Number.isInteger(minor) || major < 0 || minor < 0) return null;
  return [major, minor];
}

export function macosControlPaneKind(macosVersion?: string | null): MacosControlPaneKind {
  const parsed = parseMacosVersion(macosVersion);
  if (!parsed) return "accessibility";
  const [major, minor] = parsed;
  if (major > 27 || (major === 27 && minor >= 3)) return "system-and-app-protection";
  if (major === 27) return "device-control-and-data-access";
  return "accessibility";
}

export function macosControlPaneInfo(macosVersion?: string | null): MacosControlPaneInfo {
  const kind = macosControlPaneKind(macosVersion);
  if (kind === "system-and-app-protection") {
    return {
      kind,
      settingsPaneName: "System & App Protection Override",
      url: PRIVACY_AND_SECURITY_URL,
      requiresManualAdd: true,
    };
  }
  if (kind === "device-control-and-data-access") {
    return {
      kind,
      settingsPaneName: "Device Control and Data Access",
      url: SYSTEM_SETTINGS_URLS.accessibility,
      requiresManualAdd: false,
    };
  }
  return {
    kind,
    settingsPaneName: "Accessibility",
    url: SYSTEM_SETTINGS_URLS.accessibility,
    requiresManualAdd: false,
  };
}

export function systemSettingsUrl(pane: unknown, macosVersion?: string | null): string | null {
  if (pane === "accessibility") return macosControlPaneInfo(macosVersion).url;
  return typeof pane === "string" && Object.hasOwn(SYSTEM_SETTINGS_URLS, pane)
    ? SYSTEM_SETTINGS_URLS[pane as keyof typeof SYSTEM_SETTINGS_URLS] : null;
}

export interface OpenSystemSettingsDeps<E> {
  trustedInvoke(event: E): boolean;
  platform: string;
  /** The running macOS product version (e.g. "27.3"); absent keeps the classic panes. */
  macosVersion?: string | null;
  openExternal(url: string): Promise<void>;
  showGuide?(pane: "accessibility" | "screen-recording", target?: MacPermissionTarget): Promise<void>;
  resolveTarget?(
    target: unknown,
  ): { readonly ok: true; readonly target?: MacPermissionTarget } | { readonly ok: false };
}

export async function openSystemSettings<E>(
  event: E,
  pane: unknown,
  deps: OpenSystemSettingsDeps<E>,
  rawTarget?: unknown,
): Promise<boolean> {
  if (!deps.trustedInvoke(event)) return false;
  const url = systemSettingsUrl(pane, deps.macosVersion);
  if (deps.platform !== "darwin" || url === null) return false;
  const isGuidePane = pane === "accessibility" || pane === "screen-recording";
  let resolvedTarget: MacPermissionTarget | undefined;
  if (isGuidePane) {
    if (deps.resolveTarget) {
      const resolved = deps.resolveTarget(rawTarget);
      if (!resolved.ok) return false;
      resolvedTarget = resolved.target;
    } else if (rawTarget !== undefined) {
      return false;
    }
  } else if (rawTarget !== undefined) {
    return false;
  }
  await deps.openExternal(url);
  if (isGuidePane) await deps.showGuide?.(pane, resolvedTarget);
  return true;
}

// Opens the macOS System Settings pane and accompanying floating permission guide.
export function openPermissionGuide<E>(
  event: E,
  pane: unknown,
  deps: OpenSystemSettingsDeps<E>,
  rawTarget?: unknown,
): Promise<boolean> {
  if (pane !== "accessibility" && pane !== "screen-recording") return Promise.resolve(false);
  return openSystemSettings(event, pane, deps, rawTarget);
}

export function closePermissionGuideIpc<E>(
  event: E,
  deps: { trustedInvoke(event: E): boolean; platform: string; closeGuide(): void },
): boolean {
  if (!deps.trustedInvoke(event) || deps.platform !== "darwin") return false;
  deps.closeGuide();
  return true;
}
