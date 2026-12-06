import type { Notification, NotificationBehavior } from "expo-notifications";

import { decodeDoorbell, notificationData, threadRoute } from "./doorbell";
import { extractAgentNotificationDeepLink } from "./notificationPayload";

const SHOW: NotificationBehavior = {
  shouldShowBanner: true,
  shouldShowList: true,
  shouldPlaySound: true,
  shouldSetBadge: false,
};

const SUPPRESS: NotificationBehavior = {
  shouldShowBanner: false,
  shouldShowList: false,
  shouldPlaySound: false,
  shouldSetBadge: false,
};

/**
 * Whether an alert that arrives while the app is open stays silent. Only a bot reply for the exact thread the person
 * is looking at (same machine and thread) is silenced: replies for other bots or threads, or that do not name their
 * machine, still show, and a needs_you (an approval or a question waiting on the person) always shows. Older agent
 * notifications keep their deep-link rule.
 */
export function shouldSuppressForegroundAlert(input: {
  readonly appActive: boolean;
  readonly threadOnScreen: string | null;
  readonly data: unknown;
}): boolean {
  if (!input.appActive || input.threadOnScreen === null) return false;
  const doorbell = decodeDoorbell(input.data);
  if (doorbell !== null) {
    if (doorbell.kind !== "bot_reply" || doorbell.threadId === undefined || doorbell.environmentId === undefined) {
      return false;
    }
    return threadRoute(doorbell.environmentId, doorbell.threadId) === input.threadOnScreen;
  }
  if (typeof input.data === "object" && input.data !== null) {
    const kind = (input.data as Record<string, unknown>).kind;
    if (kind === "needs_you") return false;
  }
  const target = extractAgentNotificationDeepLink({ notification: { request: { content: { data: input.data } } } });
  return target !== null && target === input.threadOnScreen;
}

export function foregroundNotificationBehavior(
  notification: Notification,
  threadOnScreen: string | null,
  appActive = true,
): NotificationBehavior {
  return shouldSuppressForegroundAlert({ appActive, threadOnScreen, data: notificationData(notification) })
    ? SUPPRESS
    : SHOW;
}
