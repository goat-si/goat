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
export function systemSettingsUrl(pane: unknown): string | null {
  return typeof pane === "string" && Object.hasOwn(SYSTEM_SETTINGS_URLS, pane)
    ? SYSTEM_SETTINGS_URLS[pane as keyof typeof SYSTEM_SETTINGS_URLS] : null;
}

export interface OpenSystemSettingsDeps<E> {
  trustedInvoke(event: E): boolean;
  platform: string;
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
  const url = systemSettingsUrl(pane);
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
