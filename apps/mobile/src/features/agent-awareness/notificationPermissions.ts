import * as Notifications from "expo-notifications";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { Platform } from "react-native";

import { NEEDS_YOU_CHANNEL_ID } from "./pushChannels";
import { SETTINGS_TEST_NOTIFICATION_ID, SETTINGS_TEST_NOTIFICATION_KIND } from "./settingsTestNotification";

export type NotificationPermissionResult =
  | { readonly type: "unsupported" }
  | { readonly type: "granted" }
  | { readonly type: "denied"; readonly canAskAgain: boolean };

export class NotificationPermissionReadError extends Schema.TaggedError<NotificationPermissionReadError>()(
  "NotificationPermissionReadError",
  {
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return "Failed to read notification permissions.";
  }
}

export class NotificationPermissionRequestError extends Schema.TaggedError<NotificationPermissionRequestError>()(
  "NotificationPermissionRequestError",
  {
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return "Failed to request notification permissions.";
  }
}

export const requestAgentNotificationPermission: Effect.Effect<
  NotificationPermissionResult,
  NotificationPermissionReadError | NotificationPermissionRequestError
> = Effect.gen(function* () {
  if (Platform.OS !== "ios" && Platform.OS !== "android") {
    return { type: "unsupported" };
  }

  if (Platform.OS === "android") {
    yield* Effect.tryPromise({
      try: () =>
        Notifications.setNotificationChannelAsync("agent-alerts", {
          name: "Agent alerts",
          importance: Notifications.AndroidImportance.HIGH,
        }),
      catch: (cause) => new NotificationPermissionRequestError({ cause }),
    });
  }

  const existing = yield* Effect.tryPromise({
    try: () => Notifications.getPermissionsAsync(),
    catch: (cause) => new NotificationPermissionReadError({ cause }),
  });
  if (existing.granted) {
    return { type: "granted" };
  }

  if (!existing.canAskAgain) {
    return { type: "denied", canAskAgain: false };
  }

  const requested = yield* Effect.tryPromise({
    try: () =>
      Notifications.requestPermissionsAsync({
        ios: {
          allowAlert: true,
          allowBadge: true,
          allowSound: true,
        },
      }),
    catch: (cause) => new NotificationPermissionRequestError({ cause }),
  });
  return requested.granted
    ? { type: "granted" }
    : { type: "denied", canAskAgain: requested.canAskAgain };
});

/**
 * Settings › Notifications › Send test notification: one local alert through the same path real alerts take (the
 * needs-you channel on Android, the foreground handler on both), so the person sees what GOAT's alerts look like. The
 * foreground handler shows it even though Settings is in front (settingsTestNotification.ts).
 */
export async function sendTestNotification(copy: { readonly title: string; readonly body: string }): Promise<void> {
  await Notifications.scheduleNotificationAsync({
    identifier: SETTINGS_TEST_NOTIFICATION_ID,
    content: { title: copy.title, body: copy.body, data: { kind: SETTINGS_TEST_NOTIFICATION_KIND } },
    trigger: Platform.OS === "android" ? { channelId: NEEDS_YOU_CHANNEL_ID } : null,
  });
}
