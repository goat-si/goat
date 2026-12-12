import type { Notification, NotificationBehavior } from "expo-notifications";

import {
  decodeDoorbell,
  decodeSilentDismissPush,
  notificationDataCandidates,
  silentDismissFromNotification,
} from "./doorbell";
import type { FatigueDecision, NotificationFatiguePolicy } from "./notificationFatiguePolicy";
import { isSettingsTestNotification } from "./settingsTestNotification";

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

const QUIET: NotificationBehavior = {
  shouldShowBanner: true,
  shouldShowList: true,
  shouldPlaySound: false,
  shouldSetBadge: false,
};

const LIST_ONLY: NotificationBehavior = {
  shouldShowBanner: false,
  shouldShowList: true,
  shouldPlaySound: false,
  shouldSetBadge: false,
};

/** A repeat is dropped; a coalesced or held alert stays in the list without a banner or sound. */
function behaviorForFatigue(decision: FatigueDecision): NotificationBehavior {
  if (decision.reason === "duplicate_event") return SUPPRESS;
  switch (decision.verdict) {
    case "deliver":
      return SHOW;
    case "deliver_quiet":
      return QUIET;
    default:
      return LIST_ONLY;
  }
}

function isSilentDismissPayload(data: unknown): boolean {
  if (decodeSilentDismissPush(data) !== null) return true;
  if (typeof data === "object" && data !== null && (data as Record<string, unknown>).kind === "dismiss") {
    return true;
  }
  return false;
}

/**
 * Whether an alert stays silent (no banner, list entry or sound):
 * - A silent `dismiss` push always does, whatever the app state.
 * - The Settings test notification never does: the person asked for it from Settings, inside the app.
 * - Every alert does while the person is in the app (owner 2026-12-12): bot replies, finished or failed turns,
 *   asks and GOAT Bot alerts alike. The app shows them live (thread list, Inbox, chat, badges), and its presence
 *   keeps the computer from pushing the thread in front.
 * - Out of the app, alerts show.
 */
export function shouldSuppressForegroundAlert(input: {
  readonly appActive: boolean;
  readonly data: unknown;
}): boolean {
  return isSilentDismissPayload(input.data) || input.appActive;
}

export function foregroundNotificationBehavior(
  notification: Notification,
  appActive = true,
  fatigue?: Pick<NotificationFatiguePolicy, "evaluate">,
): NotificationBehavior {
  if (silentDismissFromNotification(notification) !== null) return SUPPRESS;
  if (isSettingsTestNotification(notification)) return SHOW;
  if (appActive) return SUPPRESS;
  const candidates = notificationDataCandidates(notification);
  if (candidates.length === 0) return SHOW;
  for (const data of candidates) {
    if (shouldSuppressForegroundAlert({ appActive, data })) return SUPPRESS;
  }
  // Only an alert that would show counts toward its thread's budget (Part 9 P9-3 fatigue policy).
  if (fatigue !== undefined) {
    for (const data of candidates) {
      const doorbell = decodeDoorbell(data);
      if (doorbell === null) continue;
      return behaviorForFatigue(
        fatigue.evaluate({
          eventId: doorbell.eventId,
          kind: doorbell.kind,
          ...(doorbell.environmentId !== undefined ? { environmentId: doorbell.environmentId } : {}),
          ...(doorbell.threadId !== undefined ? { threadId: doorbell.threadId } : {}),
        }),
      );
    }
  }
  return SHOW;
}
