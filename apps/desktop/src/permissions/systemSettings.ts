// GOAT 1 apps/desktop/src/permissions/MacPermission.ts:1-10 @ 916b5ccc1b2.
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
