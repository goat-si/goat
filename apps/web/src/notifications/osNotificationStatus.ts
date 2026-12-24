// N-3: the desktop's answer about OS notifications (apps/desktop/src/notifications/desktopNotificationStatus.ts), read
// through window.goat2Desktop. The renderer's Notification.permission is Electron's own session answer in the desktop
// app, never the OS's, so Settings shows this answer instead.
import "../i18n/groups/settings.ts";
import type { WebTranslationKey } from "../i18n/index.ts";

export type OsNotificationState = "granted" | "denied" | "muted" | "unavailable" | "unknown";
export type OsNotificationReason = "system-off" | "app-off" | "do-not-disturb" | "no-server" | "unsupported" | "os-unreadable";
export interface OsNotificationStatus {
  readonly state: OsNotificationState;
  readonly reason: OsNotificationReason | null;
  readonly canOpenSettings: boolean;
}

const STATES: ReadonlySet<string> = new Set<OsNotificationState>(["granted", "denied", "muted", "unavailable", "unknown"]);
const REASONS: ReadonlySet<string> = new Set<OsNotificationReason>(["system-off", "app-off", "do-not-disturb", "no-server", "unsupported", "os-unreadable"]);

/** The desktop's payload, or null when it is missing or malformed (an older desktop answers nothing). */
export function parseOsNotificationStatus(raw: unknown): OsNotificationStatus | null {
  if (typeof raw !== "object" || raw === null) return null;
  const { state, reason, canOpenSettings } = raw as Record<string, unknown>;
  if (typeof state !== "string" || !STATES.has(state) || typeof canOpenSettings !== "boolean") return null;
  if (reason !== null && (typeof reason !== "string" || !REASONS.has(reason))) return null;
  return { state: state as OsNotificationState, reason: reason as OsNotificationReason | null, canOpenSettings };
}

export function osNotificationLabelKey(status: OsNotificationStatus): WebTranslationKey {
  switch (status.state) {
    case "granted":
      return "settings.notifications.os.label.granted";
    case "denied":
      return "settings.notifications.os.label.denied";
    case "muted":
      return "settings.notifications.os.label.muted";
    case "unavailable":
      return "settings.notifications.os.label.unavailable";
    case "unknown":
      return "settings.notifications.os.label.unknown";
  }
}

export function osNotificationDescriptionKey(status: OsNotificationStatus): WebTranslationKey {
  if (status.state === "granted") return "settings.notifications.os.granted";
  if (status.state === "muted") return "settings.notifications.os.muted";
  if (status.state === "unknown") return "settings.notifications.os.unknown";
  if (status.state === "denied") return status.reason === "app-off" ? "settings.notifications.os.appOff" : "settings.notifications.os.systemOff";
  return status.reason === "no-server" ? "settings.notifications.os.noServer" : "settings.notifications.os.unsupported";
}
