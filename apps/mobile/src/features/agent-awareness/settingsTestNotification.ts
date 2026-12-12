import type { Notification } from "expo-notifications";

/** Settings › Notifications › Send test notification schedules one local alert with this identity. */
export const SETTINGS_TEST_NOTIFICATION_ID = "goat-test-notification";
export const SETTINGS_TEST_NOTIFICATION_KIND = "goat-test";

/**
 * The person asked for this alert from Settings, so it shows even while GOAT is in front. Only the local request
 * Settings schedules counts: its identifier and payload, and a trigger that is not a push (iOS reports none for an
 * immediate local alert, Android `{ channelId }`). An FCM or APNs delivery carries `type: "push"` whatever its
 * payload says, so a push cannot borrow this exception.
 */
export function isSettingsTestNotification(notification: Notification): boolean {
  const request = notification?.request;
  if (request?.identifier !== SETTINGS_TEST_NOTIFICATION_ID) return false;
  const data: unknown = request.content?.data;
  if (typeof data !== "object" || data === null) return false;
  if ((data as Record<string, unknown>).kind !== SETTINGS_TEST_NOTIFICATION_KIND) return false;
  const trigger: unknown = request.trigger;
  if (trigger === null || trigger === undefined) return true;
  if (typeof trigger !== "object") return false;
  const fields = trigger as Record<string, unknown>;
  return fields.type !== "push" && !("remoteMessage" in fields) && !("payload" in fields);
}
